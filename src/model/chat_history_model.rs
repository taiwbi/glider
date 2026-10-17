use std::cell::Cell;
use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::VecDeque;
use std::sync::OnceLock;

use gio::prelude::*;
use gio::subclass::prelude::*;
use glib::clone;
use gtk::gio;
use gtk::glib;
use thiserror::Error;

use crate::model;

#[derive(Error, Debug)]
pub(crate) enum ChatHistoryError {
    #[error("The chat history is already loading messages")]
    AlreadyLoading,
    #[error("TDLib error: {0:?}")]
    Tdlib(tdlib::types::Error),
}

mod imp {
    use super::*;

    #[derive(Debug, Default)]
    pub(crate) struct ChatHistoryModel {
        pub(super) chat: glib::WeakRef<model::Chat>,
        pub(super) scope: RefCell<model::ChatHistoryScope>,
        pub(super) is_loading: Cell<bool>,
        pub(super) is_at_end: Cell<bool>,
        pub(super) is_at_start: Cell<bool>,
        pub(super) list: RefCell<VecDeque<model::ChatHistoryItem>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for ChatHistoryModel {
        const NAME: &'static str = "ChatHistoryModel";
        type Type = super::ChatHistoryModel;
        type Interfaces = (gio::ListModel,);
    }

    impl ObjectImpl for ChatHistoryModel {
        fn properties() -> &'static [glib::ParamSpec] {
            static PROPERTIES: OnceLock<Vec<glib::ParamSpec>> = OnceLock::new();
            PROPERTIES.get_or_init(|| {
                vec![glib::ParamSpecObject::builder::<model::Chat>("chat")
                    .read_only()
                    .build()]
            })
        }

        fn property(&self, _id: usize, pspec: &glib::ParamSpec) -> glib::Value {
            let obj = self.obj();

            match pspec.name() {
                "chat" => obj.chat().to_value(),
                _ => unimplemented!(),
            }
        }
    }

    impl ListModelImpl for ChatHistoryModel {
        fn item_type(&self) -> glib::Type {
            model::ChatHistoryItem::static_type()
        }

        fn n_items(&self) -> u32 {
            self.list.borrow().len() as u32
        }

        fn item(&self, position: u32) -> Option<glib::Object> {
            self.list
                .borrow()
                .get(position as usize)
                .map(glib::object::Cast::upcast_ref::<glib::Object>)
                .cloned()
        }
    }
}

glib::wrapper! {
    pub(crate) struct ChatHistoryModel(ObjectSubclass<imp::ChatHistoryModel>)
        @implements gio::ListModel;
}

impl ChatHistoryModel {
    pub(crate) fn new(chat: &model::Chat, scope: model::ChatHistoryScope) -> Self {
        let obj: ChatHistoryModel = glib::Object::new();

        obj.imp().chat.set(Some(chat));
        obj.imp().is_at_start.set(matches!(
            &scope,
            model::ChatHistoryScope::Thread(thread) if thread.is_empty()
        ));
        obj.imp().scope.replace(scope);
        obj.imp().is_at_end.set(true);

        chat.connect_new_message(clone!(
            #[weak]
            obj,
            move |_, message| {
                // Avoid appending over a gap in the loaded history.
                if obj.is_at_end() && obj.contains(&message) {
                    obj.push_front(message);
                }
            }
        ));
        chat.connect_deleted_message(clone!(#[weak] obj, move |_, message| {
            obj.remove(message);
        }));

        obj
    }

    /// Whether the loaded history reaches the chat's last message.
    pub(crate) fn is_at_end(&self) -> bool {
        self.imp().is_at_end.get()
    }

    /// Loads older messages from this chat history.
    ///
    /// Returns `true` when more messages can be loaded.
    pub(crate) async fn load_older_messages(&self, limit: i32) -> Result<bool, ChatHistoryError> {
        let imp = self.imp();

        if imp.is_at_start.get() {
            return Ok(false);
        }

        if imp.is_loading.get() {
            return Err(ChatHistoryError::AlreadyLoading);
        }

        let oldest_message_id = imp
            .list
            .borrow()
            .iter()
            .rev()
            .find_map(|item| item.oldest_message())
            .map(|m| m.id())
            .unwrap_or_default();

        imp.is_loading.set(true);

        let result = self.history(oldest_message_id, 0, limit).await;

        imp.is_loading.set(false);

        let messages = result
            .map_err(ChatHistoryError::Tdlib)?
            .into_iter()
            .filter(|message| {
                self.contains(message)
                    && (oldest_message_id == 0 || message.id() < oldest_message_id)
            })
            .collect::<Vec<_>>();

        if messages.is_empty() {
            imp.is_at_start.set(true);
            return Ok(false);
        }

        self.append(messages);
        Ok(true)
    }

    /// Loads newer messages, useful after `load_around_message` left a gap at the front.
    /// Returns `true` when more newer messages can be loaded.
    pub(crate) async fn load_newer_messages(&self, limit: i32) -> Result<bool, ChatHistoryError> {
        let imp = self.imp();

        if imp.is_at_end.get() {
            return Ok(false);
        }

        if imp.is_loading.get() {
            return Err(ChatHistoryError::AlreadyLoading);
        }

        let newest_message_id = imp
            .list
            .borrow()
            .iter()
            .find_map(|item| item.newest_message())
            .map(|m| m.id());

        let Some(newest_message_id) = newest_message_id else {
            imp.is_at_end.set(true);
            return Ok(false);
        };

        imp.is_loading.set(true);

        // Negative offset asks TDLib for newer messages; retry since it may return none.
        let mut newer = vec![];
        for _ in 0..3 {
            let result = self.history(newest_message_id, -limit, limit + 1).await;
            match result {
                Ok(messages) => {
                    newer = messages
                        .into_iter()
                        .filter(|m| m.id() > newest_message_id && self.contains(m))
                        .collect::<Vec<_>>();

                    if !newer.is_empty() {
                        break;
                    }
                }
                Err(e) => {
                    imp.is_loading.set(false);
                    return Err(ChatHistoryError::Tdlib(e));
                }
            }
        }

        imp.is_loading.set(false);

        if newer.is_empty() {
            imp.is_at_end.set(true);
            return Ok(false);
        }

        let newest_loaded_id = newer.first().map(|m| m.id()).unwrap();

        // Reverse: they come newest-first, but we prepend oldest-first.
        for message in newer.into_iter().rev() {
            self.push_front(message);
        }

        let at_end = self
            .last_message_id()
            .map(|id| newest_loaded_id >= id)
            .unwrap_or(false);
        imp.is_at_end.set(at_end);

        Ok(!at_end)
    }

    /// Replaces the history with the given message plus ~5 older and ~10 newer ones.
    pub(crate) async fn load_around_message(
        &self,
        message_id: i64,
    ) -> Result<(), ChatHistoryError> {
        let imp = self.imp();

        if imp.is_loading.get() {
            return Err(ChatHistoryError::AlreadyLoading);
        }

        imp.is_loading.set(true);

        let chat = self.chat();

        // Anchor the history request on the target message; make sure it's fetched first.
        if let Err(e) = chat.fetch_message(message_id).await {
            imp.is_loading.set(false);
            return Err(ChatHistoryError::Tdlib(e));
        }

        // Retry until we get the target message along with some surrounding context.
        let mut messages = vec![];
        for _ in 0..4 {
            let result = self.history(message_id, -10, 16).await;
            match result {
                Ok(msgs) => {
                    let has_target = msgs.iter().any(|m| m.id() == message_id);
                    let len = msgs.len();
                    messages = msgs;

                    if has_target && len >= 5 {
                        break;
                    }
                }
                Err(e) => {
                    imp.is_loading.set(false);
                    return Err(ChatHistoryError::Tdlib(e));
                }
            }
        }

        if !messages.iter().any(|m| m.id() == message_id) {
            // At the very least show the target message itself.
            match chat.fetch_message(message_id).await {
                Ok(message) => messages = vec![message],
                Err(e) => {
                    imp.is_loading.set(false);
                    return Err(ChatHistoryError::Tdlib(e));
                }
            }
        }

        messages.retain(|message| self.contains(message));

        if messages.is_empty() {
            imp.is_loading.set(false);
            return Ok(());
        }

        imp.is_loading.set(false);

        self.clear();

        let newest_loaded_id = messages.first().map(|m| m.id()).unwrap();
        self.append(messages);

        let at_end = self
            .last_message_id()
            .map(|id| newest_loaded_id >= id)
            .unwrap_or(true);
        imp.is_at_end.set(at_end);

        Ok(())
    }

    /// Clears the model so the history reloads from the chat's last message.
    pub(crate) fn reset_to_latest(&self) {
        self.clear();
        self.imp().is_at_end.set(true);
    }

    fn clear(&self) {
        self.imp().is_at_start.set(false);
        let removed = {
            let mut list = self.imp().list.borrow_mut();
            let removed = list.len();
            list.clear();
            removed
        };

        if removed > 0 {
            self.upcast_ref::<gio::ListModel>()
                .items_changed(0, removed as u32, 0);
        }
    }

    fn items_changed(&self, position: u32, removed: u32, added: u32) {
        let imp = self.imp();

        // Insert day dividers where needed
        let added = {
            let position = position as usize;
            let added = added as usize;

            let mut list = imp.list.borrow_mut();
            let mut previous_timestamp = if position + 1 < list.len() {
                list.get(position + 1)
                    .and_then(|item| item.message_timestamp())
            } else {
                None
            };
            let mut dividers: Vec<(usize, model::ChatHistoryItem)> = vec![];

            for (index, current) in list.range(position..position + added).enumerate().rev() {
                if let Some(current_timestamp) = current.message_timestamp() {
                    if Some(current_timestamp.ymd()) != previous_timestamp.as_ref().map(|t| t.ymd())
                    {
                        let divider_pos = position + index + 1;
                        dividers.push((
                            divider_pos,
                            model::ChatHistoryItem::for_day_divider(current_timestamp.clone()),
                        ));
                        previous_timestamp = Some(current_timestamp);
                    }
                }
            }

            let dividers_len = dividers.len();
            for (position, item) in dividers {
                list.insert(position, item);
            }

            (added + dividers_len) as u32
        };

        // Check and remove no more needed day divider after removing messages
        let removed = {
            let mut removed = removed as usize;

            if removed > 0 {
                let mut list = imp.list.borrow_mut();
                let position = position as usize;
                let item_before_removed = list.get(position);

                if let Some(model::ChatHistoryItemType::DayDivider(_)) =
                    item_before_removed.map(|i| i.type_())
                {
                    let item_after_removed = if position > 0 {
                        list.get(position - 1)
                    } else {
                        None
                    };

                    match item_after_removed.map(|item| item.type_()) {
                        None | Some(model::ChatHistoryItemType::DayDivider(_)) => {
                            list.remove(position);

                            removed += 1;
                        }
                        _ => {}
                    }
                }
            }

            removed as u32
        };

        // Check and remove no more needed day divider after adding messages
        let (position, removed) = {
            let mut removed = removed;
            let mut position = position as usize;

            if added > 0 && position > 0 {
                let mut list = imp.list.borrow_mut();
                let last_added_timestamp = list.get(position).unwrap().message_timestamp().unwrap();
                let next_item = list.get(position - 1);

                if let Some(model::ChatHistoryItemType::DayDivider(date)) =
                    next_item.map(|item| item.type_())
                {
                    if date.ymd() == last_added_timestamp.ymd() {
                        list.remove(position - 1);

                        removed += 1;
                        position -= 1;
                    }
                }
            }

            (position as u32, removed)
        };

        self.upcast_ref::<gio::ListModel>()
            .items_changed(position, removed, added);
    }

    /// Finds the already-loaded media group for the given album, if any.
    /// Prevents Album messages from being split across load batches and separated by day dividers.
    fn media_group_for(&self, album_id: i64) -> Option<model::MediaGroup> {
        self.imp().list.borrow().iter().find_map(|item| {
            item.media_group()
                .filter(|group| group.album_id() == album_id)
                .cloned()
        })
    }

    fn push_front(&self, message: model::Message) {
        let imp = self.imp();
        if imp
            .list
            .borrow()
            .iter()
            .any(|item| item.contains_message(message.id()))
        {
            return;
        }

        // Messages of the same album melt into their existing media group.
        if message.media_album_id() != 0 {
            if let Some(media_group) = self.media_group_for(message.media_album_id()) {
                media_group.push_message(message);
                return;
            }
        }

        imp.list.borrow_mut().push_front(new_item(message));

        self.items_changed(0, 0, 1);
    }

    fn append(&self, messages: Vec<model::Message>) {
        let imp = self.imp();
        let mut added = 0;

        imp.list.borrow_mut().reserve(messages.len());

        // Album messages merge into their existing media group wherever it is,
        // otherwise they start a new one.
        for message in messages {
            if imp
                .list
                .borrow()
                .iter()
                .any(|item| item.contains_message(message.id()))
            {
                continue;
            }
            if message.media_album_id() != 0 {
                if let Some(media_group) = self.media_group_for(message.media_album_id()) {
                    media_group.push_message(message);
                    continue;
                }
            }

            imp.list.borrow_mut().push_back(new_item(message));
            added += 1;
        }

        if added > 0 {
            let index = imp.list.borrow().len() - added;
            self.items_changed(index as u32, 0, added as u32);
        }
    }

    fn remove(&self, message: model::Message) {
        let imp = self.imp();

        // Put this in a block, so that we only need to borrow the list once and the runtime
        // borrow checker does not panic in Self::items_changed when it borrows the list again.
        let (index, media_group) = {
            let list = imp.list.borrow();

            // The elements in this list are ordered. While the day dividers are ordered
            // only by their date time, the messages are additionally sorted by their id. We
            // can exploit this by applying a binary search.
            let index = match list.binary_search_by(|m| match m.type_() {
                model::ChatHistoryItemType::Message(other_message) => {
                    message.id().cmp(&other_message.id())
                }
                model::ChatHistoryItemType::MediaGroup(media_group) => {
                    if message.id() < media_group.oldest_message().id() {
                        Ordering::Less
                    } else if message.id() > media_group.newest_message().id() {
                        Ordering::Greater
                    } else {
                        Ordering::Equal
                    }
                }
                model::ChatHistoryItemType::DayDivider(date_time) => {
                    let ordering = glib::DateTime::from_unix_utc(message.date() as i64)
                        .unwrap()
                        .cmp(date_time);
                    if let Ordering::Equal = ordering {
                        // We found the day divider of the message. Therefore, the message
                        // must be among the following elements.
                        Ordering::Greater
                    } else {
                        ordering
                    }
                }
            }) {
                Ok(index) => index,
                // The message may not be part of the loaded history, e.g. when the model
                // was centered around an old message.
                Err(_) => return,
            };

            (
                index,
                list.get(index).and_then(|item| item.media_group().cloned()),
            )
        };

        if let Some(media_group) = media_group {
            // The group's widget updates itself; the item only goes away when
            // its last message is deleted.
            if !media_group.remove_message(message.id()) || !media_group.is_empty() {
                return;
            }
        }

        imp.list.borrow_mut().remove(index);

        self.items_changed(index as u32, 1, 0);
    }

    pub(crate) fn chat(&self) -> model::Chat {
        self.imp().chat.upgrade().unwrap()
    }

    pub(crate) fn contains(&self, message: &model::Message) -> bool {
        self.imp().scope.borrow().contains(message)
    }

    async fn history(
        &self,
        from_id: i64,
        offset: i32,
        limit: i32,
    ) -> Result<Vec<model::Message>, tdlib::types::Error> {
        let scope = self.imp().scope.borrow().clone();
        match scope {
            model::ChatHistoryScope::Chat => {
                self.chat().get_chat_history(from_id, offset, limit).await
            }
            model::ChatHistoryScope::DirectMessages(id) => {
                self.chat()
                    .get_direct_messages_topic_history(id, from_id, offset, limit)
                    .await
            }
            model::ChatHistoryScope::Thread(thread) => thread.history(from_id, offset, limit).await,
        }
    }

    fn last_message_id(&self) -> Option<i64> {
        match &*self.imp().scope.borrow() {
            model::ChatHistoryScope::Thread(thread) => Some(thread.last_message_id()),
            model::ChatHistoryScope::DirectMessages(id) => self
                .chat()
                .direct_messages_topic(*id)
                .and_then(|topic| topic.last_message())
                .map(|message| message.id()),
            model::ChatHistoryScope::Chat => self.chat().last_message().map(|message| message.id()),
        }
    }
}

fn new_item(message: model::Message) -> model::ChatHistoryItem {
    if message.media_album_id() != 0 {
        model::ChatHistoryItem::for_media_group(model::MediaGroup::new(message))
    } else {
        model::ChatHistoryItem::for_message(message)
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use super::*;

    fn message(id: i64, date: i32) -> model::Message {
        let user: model::User = glib::Object::new();
        glib::Object::builder()
            .property("id", id)
            .property("date", date)
            .property("sender", model::MessageSender::User(user))
            .property(
                "interaction-info",
                model::MessageInteractionInfo::from(None),
            )
            .build()
    }

    fn observe_changes(model: &ChatHistoryModel) -> Rc<RefCell<Vec<(u32, u32, u32)>>> {
        let changes = Rc::new(RefCell::new(Vec::new()));
        let previous_count = Cell::new(model.n_items());
        model.connect_items_changed(clone!(
            #[strong]
            changes,
            move |model, position, removed, added| {
                let count = previous_count.get();
                assert!(position <= count);
                assert!(removed <= count - position);
                assert_eq!(model.n_items(), count - removed + added);
                for index in 0..model.n_items() {
                    assert!(model.item(index).is_some());
                }
                previous_count.set(model.n_items());
                changes.borrow_mut().push((position, removed, added));
            }
        ));
        changes
    }

    #[test]
    fn confirming_first_message_removes_its_divider_before_reinsertion() {
        let model: ChatHistoryModel = glib::Object::new();
        let changes = observe_changes(&model);
        let pending = message(1, 1_700_000_000);
        model.push_front(pending.clone());
        assert_eq!(model.n_items(), 2);

        model.remove(pending);
        assert_eq!(model.n_items(), 0);

        let confirmed = message(2, 1_700_000_000);
        model.push_front(confirmed.clone());
        assert_eq!(model.n_items(), 2);
        assert_eq!(model.imp().list.borrow()[0].message(), Some(&confirmed));
        assert_eq!(*changes.borrow(), vec![(0, 0, 2), (0, 2, 0), (0, 0, 2)]);
    }

    #[test]
    fn removing_only_message_of_newest_day_preserves_older_messages() {
        let model: ChatHistoryModel = glib::Object::new();
        let changes = observe_changes(&model);
        let older = message(1, 1_700_000_000);
        let newer = message(2, 1_700_086_400);
        model.push_front(older.clone());
        model.push_front(newer.clone());

        model.remove(newer);
        assert_eq!(model.n_items(), 2);
        assert_eq!(model.imp().list.borrow()[0].message(), Some(&older));
        assert_eq!(changes.borrow().last(), Some(&(0, 2, 0)));
    }

    #[test]
    fn removing_only_message_of_oldest_day_removes_trailing_divider() {
        let model: ChatHistoryModel = glib::Object::new();
        let changes = observe_changes(&model);
        let older = message(1, 1_700_000_000);
        let newer = message(2, 1_700_086_400);
        model.push_front(older.clone());
        model.push_front(newer.clone());

        model.remove(older);
        assert_eq!(model.n_items(), 2);
        assert_eq!(model.imp().list.borrow()[0].message(), Some(&newer));
        assert_eq!(changes.borrow().last(), Some(&(2, 2, 0)));
    }
}
