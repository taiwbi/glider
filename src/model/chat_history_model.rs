use std::cell::Cell;
use std::cell::RefCell;
use std::collections::HashSet;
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
        pub(super) chat_handlers: RefCell<Vec<glib::SignalHandlerId>>,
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
        fn dispose(&self) {
            if let Some(chat) = self.chat.upgrade() {
                for handler in self.chat_handlers.take() {
                    chat.disconnect(handler);
                }
            }
        }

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

        let handler = chat.connect_new_message(clone!(
            #[weak]
            obj,
            move |_, message| {
                // Avoid appending over a gap in the loaded history.
                if obj.is_at_end() && obj.contains(&message) {
                    obj.push_front(message);
                }
            }
        ));
        obj.imp().chat_handlers.borrow_mut().push(handler);
        let handler = chat.connect_deleted_message(clone!(
            #[weak]
            obj,
            move |_, message| {
                obj.remove(message);
            }
        ));
        obj.imp().chat_handlers.borrow_mut().push(handler);

        let handler = chat.connect_message_send_updated(clone!(
            #[weak]
            obj,
            move |_, message, _| {
                obj.reconcile_sent_message(&message);
            }
        ));
        obj.imp().chat_handlers.borrow_mut().push(handler);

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

    /// Loads unread messages starting right after `last_read_id`, plus a small
    /// window of older messages for context above the first unread message.
    ///
    /// Returns the ID of the oldest unread message (`id > last_read_id`), or
    /// `None` if no newer messages exist in this scope.
    pub(crate) async fn load_from_last_read(
        &self,
        last_read_id: i64,
    ) -> Result<Option<i64>, ChatHistoryError> {
        const NEWER_LIMIT: i32 = 40;
        const OLDER_LIMIT: i32 = 10;

        let imp = self.imp();

        if imp.is_loading.get() {
            return Err(ChatHistoryError::AlreadyLoading);
        }

        imp.is_loading.set(true);

        let mut newer: Vec<model::Message> = Vec::new();
        let mut seen = HashSet::new();
        let mut cursor = last_read_id;
        let mut empty_retries = 0u8;
        let mut reached_end = false;

        for _ in 0..5 {
            let remaining = NEWER_LIMIT - newer.len() as i32;
            if remaining <= 0 {
                break;
            }
            let result = self.history(cursor, -remaining, remaining + 1).await;
            let batch = match result {
                Ok(messages) => messages,
                Err(e) => {
                    imp.is_loading.set(false);
                    return Err(ChatHistoryError::Tdlib(e));
                }
            };

            let mut batch_newer: Vec<_> = batch
                .into_iter()
                .filter(|m| m.id() > cursor && self.contains(m) && seen.insert(m.id()))
                .collect();

            if batch_newer.is_empty() {
                empty_retries += 1;
                if empty_retries >= 3 {
                    reached_end = true;
                    break;
                }
                continue;
            }

            empty_retries = 0;
            batch_newer.sort_by_key(|m| std::cmp::Reverse(m.id()));
            let newest_in_batch = batch_newer.first().unwrap().id();
            batch_newer.append(&mut newer);
            newer = batch_newer;
            cursor = newest_in_batch;

            if self.last_message_id().is_some_and(|last| cursor >= last) {
                reached_end = true;
                break;
            }
        }

        if newer.is_empty() {
            imp.is_loading.set(false);
            return Ok(None);
        }

        let first_unread_id = newer.last().unwrap().id();
        let newest_loaded_id = newer.first().unwrap().id();

        let mut older = Vec::new();
        for _ in 0..2 {
            match self.history(first_unread_id, 0, OLDER_LIMIT + 1).await {
                Ok(messages) => {
                    older = messages
                        .into_iter()
                        .filter(|m| {
                            m.id() < first_unread_id && self.contains(m) && seen.insert(m.id())
                        })
                        .collect();
                    if !older.is_empty() {
                        older.sort_by_key(|m| std::cmp::Reverse(m.id()));
                        break;
                    }
                }
                Err(e) => {
                    log::warn!("Couldn't load older context before unread messages: {e:?}");
                    break;
                }
            }
        }

        imp.is_loading.set(false);

        let mut messages = newer;
        messages.extend(older);

        self.clear();
        self.append(messages);

        let at_end = reached_end
            || self
                .last_message_id()
                .is_some_and(|id| newest_loaded_id >= id);
        imp.is_at_end.set(at_end);

        Ok(Some(first_unread_id))
    }

    /// Loads recent history when no `last_read_inbox_message_id` exists yet and
    /// returns the oldest unread message ID within the loaded window.
    pub(crate) async fn load_from_oldest_unread(
        &self,
        unread_count: i64,
    ) -> Result<Option<i64>, ChatHistoryError> {
        let imp = self.imp();

        if imp.is_loading.get() {
            return Err(ChatHistoryError::AlreadyLoading);
        }

        imp.is_loading.set(true);

        let target_unread = unread_count.clamp(1, 100) as usize;
        let mut messages = Vec::new();
        let mut seen = HashSet::new();
        let mut cursor = 0i64;
        let mut incoming_count = 0usize;
        let mut reached_start = false;

        for _ in 0..4 {
            let batch = match self.history(cursor, 0, 50).await {
                Ok(messages) => messages,
                Err(e) => {
                    imp.is_loading.set(false);
                    return Err(ChatHistoryError::Tdlib(e));
                }
            };

            let mut filtered: Vec<_> = batch
                .into_iter()
                .filter(|m| {
                    (cursor == 0 || m.id() < cursor) && self.contains(m) && seen.insert(m.id())
                })
                .collect();

            if filtered.is_empty() {
                reached_start = true;
                break;
            }

            filtered.sort_by_key(|m| std::cmp::Reverse(m.id()));
            for message in &filtered {
                if !message.is_outgoing() {
                    incoming_count += 1;
                }
            }
            cursor = filtered.last().unwrap().id();
            messages.extend(filtered);

            if incoming_count >= target_unread || messages.len() >= 120 {
                break;
            }
        }

        imp.is_loading.set(false);

        let Some(first_unread_id) = first_unread_in_descending(&messages, target_unread) else {
            return Ok(None);
        };

        self.clear();
        self.append(messages);
        imp.is_at_start.set(reached_start);
        imp.is_at_end.set(true);

        Ok(Some(first_unread_id))
    }

    /// Replaces the history with the given message plus ~5 older and ~10 newer ones.
    pub(crate) async fn load_around_message(
        &self,
        message_id: i64,
    ) -> Result<(), ChatHistoryError> {
        let message_id = self.chat().resolve_message_id(message_id);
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
        let found = self
            .imp()
            .list
            .borrow()
            .iter()
            .position(|item| item.contains_message(message.id()));
        let Some(index) = found else {
            return;
        };
        let group = self.imp().list.borrow()[index].media_group().cloned();
        if let Some(group) = group {
            if !group.remove_message(message.id()) || !group.is_empty() {
                return;
            }
        }
        self.imp().list.borrow_mut().remove(index);
        self.items_changed(index as u32, 1, 0);
    }

    fn reconcile_sent_message(&self, message: &model::Message) {
        let old: Vec<_> = self.imp().list.borrow().iter().cloned().collect();
        let loaded = old.iter().any(|item| item.contains_message(message.id()));
        if !loaded {
            if self.is_at_end() && self.contains(message) {
                self.push_front(message.clone());
            }
            return;
        }
        let mut seen = HashSet::new();
        let mut messages = Vec::new();
        for item in &old {
            let members = if let Some(group) = item.media_group() {
                group.messages().into_iter().rev().collect()
            } else {
                item.message().cloned().into_iter().collect::<Vec<_>>()
            };
            for member in members {
                let member = self.chat().message(member.id()).unwrap_or(member);
                if self.contains(&member) && seen.insert(member.id()) {
                    messages.push(member);
                }
            }
        }
        messages.sort_by_key(|message| std::cmp::Reverse(message.date()));
        let mut items = Vec::new();
        let mut albums = HashSet::new();
        let mut used_groups: Vec<model::ChatHistoryItem> = Vec::new();
        for member in &messages {
            let album_id = member.media_album_id();
            if album_id == 0 {
                let item = old
                    .iter()
                    .find(|item| item.message() == Some(member))
                    .cloned()
                    .unwrap_or_else(|| model::ChatHistoryItem::for_message(member.clone()));
                items.push(item);
            } else if albums.insert(album_id) {
                let members: Vec<_> = messages
                    .iter()
                    .rev()
                    .filter(|m| m.media_album_id() == album_id)
                    .cloned()
                    .collect();
                let existing = old.iter().find(|item| {
                    !used_groups.contains(item)
                        && item.media_group().is_some_and(|group| {
                            group.album_id() == album_id
                                || group.messages().iter().any(|m| members.contains(m))
                        })
                });
                let item = if let Some(item) = existing {
                    item.media_group()
                        .unwrap()
                        .reconcile_messages(album_id, members);
                    item.clone()
                } else {
                    let group = model::MediaGroup::new(members[0].clone());
                    group.reconcile_messages(album_id, members);
                    model::ChatHistoryItem::for_media_group(group)
                };
                used_groups.push(item.clone());
                items.push(item);
            }
        }
        let mut desired = Vec::new();
        for (index, item) in items.iter().enumerate() {
            desired.push(item.clone());
            let date = item.message_timestamp().unwrap();
            if items
                .get(index + 1)
                .and_then(|item| item.message_timestamp())
                .is_none_or(|next| next.ymd() != date.ymd())
            {
                let divider = old.iter().find(|item| matches!(item.type_(), model::ChatHistoryItemType::DayDivider(day) if day.ymd() == date.ymd()))
                    .cloned().unwrap_or_else(|| model::ChatHistoryItem::for_day_divider(date));
                desired.push(divider);
            }
        }
        let prefix = old.iter().zip(&desired).take_while(|(a, b)| a == b).count();
        let suffix = old[prefix..]
            .iter()
            .rev()
            .zip(desired[prefix..].iter().rev())
            .take_while(|(a, b)| a == b)
            .count();
        let removed = old.len() - prefix - suffix;
        let added = desired.len() - prefix - suffix;
        if removed == 0 && added == 0 {
            return;
        }
        {
            let mut list = self.imp().list.borrow_mut();
            list.drain(prefix..old.len() - suffix);
            for (offset, item) in desired[prefix..desired.len() - suffix].iter().enumerate() {
                list.insert(prefix + offset, item.clone());
            }
        }
        self.upcast_ref::<gio::ListModel>().items_changed(
            prefix as u32,
            removed as u32,
            added as u32,
        );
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
            model::ChatHistoryScope::Forum(topic) => topic.history(from_id, offset, limit).await,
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
            model::ChatHistoryScope::Forum(topic) => {
                topic.last_message().map(|message| message.id())
            }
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

fn first_unread_in_descending(messages: &[model::Message], unread_count: usize) -> Option<i64> {
    let mut seen_incoming = 0usize;
    let mut last_incoming = None;
    for message in messages {
        if !message.is_outgoing() {
            seen_incoming += 1;
            last_incoming = Some(message.id());
            if seen_incoming >= unread_count {
                return last_incoming;
            }
        }
    }
    last_incoming.or_else(|| messages.last().map(|message| message.id()))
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
    fn confirming_first_message_preserves_its_item_and_divider() {
        let chat = model::chat::tests::chat();
        let model = ChatHistoryModel::new(&chat, model::ChatHistoryScope::Chat);
        let changes = observe_changes(&model);
        let pending = chat.cache_message(model::chat::tests::pending(100));
        model.push_front(pending.clone());
        let item = model.item(0).unwrap();
        let divider = model.item(1).unwrap();
        changes.borrow_mut().clear();

        chat.handle_update(tdlib::enums::Update::MessageSendSucceeded(
            tdlib::types::UpdateMessageSendSucceeded {
                old_message_id: 100,
                message: model::chat::tests::td_message(2),
            },
        ));
        assert_eq!(model.n_items(), 2);
        assert_eq!(model.item(0), Some(item));
        assert_eq!(model.item(1), Some(divider));
        assert!(changes.borrow().is_empty());
        assert_eq!(model.imp().list.borrow()[0].message(), Some(&pending));
        model.remove(pending);
        assert_eq!(model.n_items(), 0);
    }

    #[test]
    fn confirming_multiple_pending_album_members_does_not_rebuild_the_group() {
        let chat = model::chat::tests::chat();
        let model = ChatHistoryModel::new(&chat, model::ChatHistoryScope::Chat);
        let changes = observe_changes(&model);
        let mut first = model::chat::tests::pending(100);
        first.media_album_id = 9;
        let first = chat.cache_message(first);
        model.push_front(first.clone());
        let mut second = model::chat::tests::pending(101);
        second.media_album_id = 9;
        let second = chat.cache_message(second);
        model.push_front(second.clone());
        let item = model.item(0).unwrap();
        let group = model.imp().list.borrow()[0].media_group().unwrap().clone();
        let group_changes = Rc::new(Cell::new(0));
        group.connect_messages_changed(clone!(
            #[strong]
            group_changes,
            move |_| group_changes.set(group_changes.get() + 1)
        ));
        changes.borrow_mut().clear();
        for (old_id, new_id) in [(101, 3), (100, 2)] {
            let mut snapshot = model::chat::tests::td_message(new_id);
            snapshot.media_album_id = 9;
            chat.handle_update(tdlib::enums::Update::MessageSendSucceeded(
                tdlib::types::UpdateMessageSendSucceeded {
                    old_message_id: old_id,
                    message: snapshot,
                },
            ));
        }
        assert_eq!(model.item(0), Some(item));
        assert_eq!(group.messages(), [first.clone(), second.clone()]);
        assert_eq!(group_changes.get(), 0);
        assert!(changes.borrow().is_empty());
        model.remove(first);
        assert_eq!(group.messages(), [second.clone()]);
        model.remove(second);
        assert_eq!(model.n_items(), 0);
    }

    #[test]
    fn completion_replaces_duplicate_final_reference_with_the_original() {
        let chat = model::chat::tests::chat();
        let model = ChatHistoryModel::new(&chat, model::ChatHistoryScope::Chat);
        let pending = chat.cache_message(model::chat::tests::pending(100));
        model.push_front(pending.clone());
        let fetched = chat.cache_message(model::chat::tests::td_message(2));
        model.push_front(fetched);
        chat.handle_update(tdlib::enums::Update::MessageSendSucceeded(
            tdlib::types::UpdateMessageSendSucceeded {
                old_message_id: 100,
                message: model::chat::tests::td_message(2),
            },
        ));
        assert_eq!(model.n_items(), 2);
        assert_eq!(model.imp().list.borrow()[0].message(), Some(&pending));
    }

    #[test]
    fn completion_repairs_a_changed_day_without_replacing_the_message_item() {
        let chat = model::chat::tests::chat();
        let model = ChatHistoryModel::new(&chat, model::ChatHistoryScope::Chat);
        let changes = observe_changes(&model);
        let pending = chat.cache_message(model::chat::tests::pending(100));
        model.push_front(pending);
        let item = model.item(0).unwrap();
        let mut snapshot = model::chat::tests::td_message(2);
        snapshot.date += 86_400;
        chat.handle_update(tdlib::enums::Update::MessageSendSucceeded(
            tdlib::types::UpdateMessageSendSucceeded {
                old_message_id: 100,
                message: snapshot.clone(),
            },
        ));
        assert_eq!(model.item(0), Some(item));
        let divider = model.imp().list.borrow()[1].type_().clone();
        assert!(
            matches!(divider, model::ChatHistoryItemType::DayDivider(day) if day.to_unix() == snapshot.date as i64)
        );
        assert_eq!(changes.borrow().last(), Some(&(1, 1, 1)));
    }

    #[test]
    fn completion_moves_between_topic_scopes_without_a_new_message_signal() {
        let chat = model::chat::tests::chat();
        let old = ChatHistoryModel::new(&chat, model::ChatHistoryScope::DirectMessages(12));
        let new = ChatHistoryModel::new(&chat, model::ChatHistoryScope::DirectMessages(13));
        let mut pending = model::chat::tests::pending(100);
        pending.topic_id = Some(model::direct_messages_message_topic(12));
        let pending = chat.cache_message(pending);
        old.push_front(pending.clone());
        let mut snapshot = model::chat::tests::td_message(2);
        snapshot.topic_id = Some(model::direct_messages_message_topic(13));
        chat.handle_update(tdlib::enums::Update::MessageSendSucceeded(
            tdlib::types::UpdateMessageSendSucceeded {
                old_message_id: 100,
                message: snapshot,
            },
        ));
        assert_eq!(old.n_items(), 0);
        assert_eq!(new.n_items(), 2);
        assert_eq!(new.imp().list.borrow()[0].message(), Some(&pending));
    }

    #[test]
    fn forum_send_completion_preserves_identity_and_moves_to_the_confirmed_topic() {
        let chat = model::chat::tests::chat();
        let general = model::forum_topic::tests::topic(&chat, 1);
        let other = model::forum_topic::tests::topic(&chat, 12);
        let old = ChatHistoryModel::new(&chat, model::ChatHistoryScope::Forum(general.clone()));
        let new = ChatHistoryModel::new(&chat, model::ChatHistoryScope::Forum(other.clone()));
        let mut pending = model::chat::tests::pending(100);
        pending.topic_id = Some(general.topic());
        let pending = chat.cache_message(pending);
        old.push_front(pending.clone());
        let mut snapshot = model::chat::tests::td_message(2);
        snapshot.topic_id = Some(other.topic());
        chat.handle_update(tdlib::enums::Update::MessageSendSucceeded(
            tdlib::types::UpdateMessageSendSucceeded {
                old_message_id: 100,
                message: snapshot,
            },
        ));
        assert_eq!(old.n_items(), 0);
        assert_eq!(new.n_items(), 2);
        assert_eq!(new.imp().list.borrow()[0].message(), Some(&pending));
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

    #[test]
    fn first_unread_in_descending_skips_outgoing_and_falls_back_to_oldest() {
        let chat = model::chat::tests::chat();
        let make = |id: i64, outgoing: bool| {
            let mut snapshot = model::chat::tests::td_message(id);
            snapshot.is_outgoing = outgoing;
            chat.cache_message(snapshot)
        };
        let messages = vec![
            make(5, false),
            make(4, true),
            make(3, false),
            make(2, false),
            make(1, true),
        ];
        assert_eq!(first_unread_in_descending(&messages, 1), Some(5));
        assert_eq!(first_unread_in_descending(&messages, 2), Some(3));
        assert_eq!(first_unread_in_descending(&messages, 5), Some(2));
        assert_eq!(first_unread_in_descending(&[make(1, true)], 1), Some(1));
        assert_eq!(first_unread_in_descending(&[], 1), None);
    }
}
