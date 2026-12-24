use std::cell::Cell;
use std::cell::OnceCell;
use std::cell::RefCell;
use std::collections::HashMap;
use std::collections::HashSet;
use std::time::Duration;

use glib::Properties;
use gtk::gio;
use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;

use crate::model;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Cursor(i32, i64, i32);

mod imp {
    use super::*;

    #[derive(Debug, Default, Properties)]
    #[properties(wrapper_type = super::ForumTopicList)]
    pub(crate) struct ForumTopicList {
        #[property(get, set, construct_only)]
        pub(super) chat: glib::WeakRef<model::Chat>,
        #[property(get = Self::topics)]
        pub(super) topics: OnceCell<gio::ListStore>,
        #[property(get)]
        pub(super) loading: Cell<bool>,
        #[property(get)]
        pub(super) error: RefCell<String>,
        #[property(get)]
        pub(super) has_more: Cell<bool>,
        pub(super) entries: RefCell<HashMap<i32, model::ForumTopic>>,
        pub(super) cursor: Cell<Cursor>,
        pub(super) revision: Cell<u64>,
        pub(super) revisions: RefCell<HashMap<i32, u64>>,
        pub(super) pending: RefCell<HashSet<i32>>,
        pub(super) refreshing: RefCell<HashSet<i32>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for ForumTopicList {
        const NAME: &'static str = "ForumTopicList";
        type Type = super::ForumTopicList;
    }

    #[glib::derived_properties]
    impl ObjectImpl for ForumTopicList {}

    impl ForumTopicList {
        pub(super) fn topics(&self) -> gio::ListStore {
            self.topics
                .get_or_init(gio::ListStore::new::<model::ForumTopic>)
                .clone()
        }
    }
}

glib::wrapper! {
    pub(crate) struct ForumTopicList(ObjectSubclass<imp::ForumTopicList>);
}

impl ForumTopicList {
    pub(crate) fn new(chat: &model::Chat) -> Self {
        let obj: Self = glib::Object::builder().property("chat", chat).build();
        obj.imp().has_more.set(true);
        obj
    }

    pub(crate) fn get(&self, id: i32) -> Option<model::ForumTopic> {
        self.imp().entries.borrow().get(&id).cloned()
    }

    pub(crate) fn upsert_info(&self, info: tdlib::types::ForumTopicInfo) -> model::ForumTopic {
        let id = info.forum_topic_id;
        let topic = if let Some(topic) = self.get(id) {
            topic.update_info(info);
            topic
        } else {
            let topic = model::ForumTopic::new(&self.chat().unwrap(), info);
            self.imp().entries.borrow_mut().insert(id, topic.clone());
            topic
        };
        self.reorder();
        topic
    }

    fn upsert(&self, data: tdlib::types::ForumTopic) -> model::ForumTopic {
        let topic = self
            .get(data.info.forum_topic_id)
            .unwrap_or_else(|| self.upsert_info(data.info.clone()));
        topic.update(data);
        self.reorder();
        topic
    }

    fn reorder(&self) {
        let mut ordered = self
            .imp()
            .entries
            .borrow()
            .values()
            .filter(|topic| !topic.is_hidden())
            .cloned()
            .collect::<Vec<_>>();
        ordered.sort_by_key(|topic| (std::cmp::Reverse(topic.order()), topic.id()));
        let store = self.topics();
        let old = store
            .iter::<model::ForumTopic>()
            .flatten()
            .collect::<Vec<_>>();
        if old != ordered {
            let prefix = old.iter().zip(&ordered).take_while(|(a, b)| a == b).count();
            let suffix = old[prefix..]
                .iter()
                .rev()
                .zip(ordered[prefix..].iter().rev())
                .take_while(|(a, b)| a == b)
                .count();
            store.splice(
                prefix as u32,
                (old.len() - prefix - suffix) as u32,
                &ordered[prefix..ordered.len() - suffix],
            );
        }
    }

    pub(crate) async fn load(&self, reset: bool) {
        let imp = self.imp();
        if self.loading() {
            while self.loading() {
                glib::timeout_future(Duration::from_millis(25)).await;
            }
            return;
        }
        if imp.loading.replace(true) {
            return;
        }
        if !reset && !self.has_more() {
            imp.loading.set(false);
            return;
        }
        self.notify_loading();
        imp.error.replace(String::new());
        self.notify_error();
        let cursor = if reset {
            Cursor::default()
        } else {
            imp.cursor.get()
        };
        let revision = imp.revision.get();
        let chat = self.chat().unwrap();
        let result = tdlib::functions::get_forum_topics(
            chat.id(),
            String::new(),
            0,
            false,
            false,
            cursor.0,
            cursor.1,
            cursor.2,
            50,
            chat.session_().client_().id(),
        )
        .await;
        match result {
            Ok(tdlib::enums::ForumTopics::ForumTopics(data)) => {
                let next = Cursor(
                    data.next_offset_date,
                    data.next_offset_message_id,
                    data.next_offset_forum_topic_id,
                );
                let exhausted =
                    data.topics.is_empty() || next == Cursor::default() || next == cursor;
                let messages = data
                    .topics
                    .iter()
                    .filter_map(|topic| topic.last_message.clone())
                    .collect::<Vec<_>>();
                match chat.session_().resolve_message_senders(&messages).await {
                    Ok(()) => {
                        for topic in data.topics {
                            let id = topic.info.forum_topic_id;
                            if imp.revisions.borrow().get(&id).copied().unwrap_or(0) <= revision {
                                self.upsert(topic);
                            }
                        }
                        imp.cursor.set(next);
                        imp.has_more.set(!exhausted);
                        self.notify_has_more();
                    }
                    Err(error) => {
                        imp.error.replace(error.message);
                    }
                }
            }
            Err(error) => {
                imp.error.replace(error.message);
            }
        }
        imp.loading.set(false);
        self.notify_error();
        self.notify_loading();
    }

    pub(crate) async fn fetch(&self, id: i32) -> Result<model::ForumTopic, tdlib::types::Error> {
        let revision = self.imp().revision.get();
        let chat = self.chat().unwrap();
        let tdlib::enums::ForumTopic::ForumTopic(data) =
            tdlib::functions::get_forum_topic(chat.id(), id, chat.session_().client_().id())
                .await?;
        if let Some(message) = &data.last_message {
            chat.session_()
                .resolve_message_senders(std::slice::from_ref(message))
                .await?;
        }
        if self.imp().revisions.borrow().get(&id).copied().unwrap_or(0) > revision {
            if let Some(topic) = self.get(id) {
                return Ok(topic);
            }
        }
        Ok(self.upsert(data))
    }

    pub(crate) fn refresh(&self, id: i32) {
        let imp = self.imp();
        let revision = imp.revision.get().wrapping_add(1);
        imp.revision.set(revision);
        imp.revisions.borrow_mut().insert(id, revision);
        imp.pending.borrow_mut().insert(id);
        if !imp.refreshing.borrow_mut().insert(id) {
            return;
        }
        glib::spawn_future_local(glib::clone!(
            #[weak(rename_to = obj)]
            self,
            async move {
                glib::timeout_future(Duration::from_millis(150)).await;
                loop {
                    obj.imp().pending.borrow_mut().remove(&id);
                    let result = obj.fetch(id).await;
                    if obj.imp().pending.borrow().contains(&id) {
                        continue;
                    }
                    match result {
                        Ok(_) => {}
                        Err(error)
                            if error.message == "TOPIC_DELETED"
                                || error.message == "TOPIC_ID_INVALID" =>
                        {
                            obj.imp().entries.borrow_mut().remove(&id);
                            obj.reorder();
                        }
                        Err(error) => log::warn!("Failed to refresh forum topic {id}: {error:?}"),
                    }
                    obj.imp().refreshing.borrow_mut().remove(&id);
                    break;
                }
            }
        ));
    }

    pub(crate) fn handle_update(&self, update: &tdlib::enums::Update) {
        use tdlib::enums::Update::*;
        match update {
            ForumTopicInfo(data) => {
                let id = data.info.forum_topic_id;
                self.upsert_info(data.info.clone());
                self.refresh(id);
            }
            ForumTopic(data) => {
                if let Some(topic) = self.get(data.forum_topic_id) {
                    topic.update_state(
                        data.is_pinned,
                        data.last_read_inbox_message_id,
                        data.last_read_outbox_message_id,
                        data.unread_mention_count,
                        data.notification_settings.clone(),
                        data.draft_message.clone(),
                    );
                }
                self.refresh(data.forum_topic_id);
            }
            NewMessage(data) => self.refresh_message(&data.message),
            MessageSendSucceeded(data) => self.refresh_message(&data.message),
            MessageSendFailed(data) => self.refresh_message(&data.message),
            DeleteMessages(data) if !data.from_cache => {
                let ids = self
                    .imp()
                    .entries
                    .borrow()
                    .keys()
                    .copied()
                    .collect::<Vec<_>>();
                for id in ids {
                    self.refresh(id);
                }
            }
            _ => {}
        }
    }

    fn refresh_message(&self, message: &tdlib::types::Message) {
        if let Some(tdlib::enums::MessageTopic::Forum(topic)) = &message.topic_id {
            if let Some(model) = self.get(topic.forum_topic_id) {
                if let Some(cached) = self.chat().unwrap().message(message.id) {
                    let last = model.last_message();
                    if last
                        .as_ref()
                        .is_none_or(|last| last.date() <= cached.date() || *last == cached)
                    {
                        model.set_last_message(Some(cached));
                    }
                }
            }
            self.refresh(topic.forum_topic_id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot(id: i32, order: i64) -> tdlib::types::ForumTopic {
        tdlib::types::ForumTopic {
            info: model::forum_topic::tests::info(7, id),
            last_message: None,
            order,
            is_pinned: false,
            unread_count: 0,
            last_read_inbox_message_id: 0,
            last_read_outbox_message_id: 0,
            unread_mention_count: 0,
            unread_reaction_count: 0,
            notification_settings: model::BoxedChatNotificationSettings::default().0,
            draft_message: None,
        }
    }

    #[test]
    fn overlapping_pages_merge_without_replacing_topic_objects() {
        let chat = model::chat::tests::chat();
        let list = ForumTopicList::new(&chat);
        list.upsert(snapshot(1, 10));
        let selected = list.upsert(snapshot(12, 20));
        list.upsert(snapshot(12, 5));
        list.upsert(snapshot(13, 30));
        let topics = list
            .topics()
            .iter::<model::ForumTopic>()
            .flatten()
            .collect::<Vec<_>>();
        assert_eq!(
            topics.iter().map(|topic| topic.id()).collect::<Vec<_>>(),
            [13, 1, 12]
        );
        assert_eq!(list.get(12), Some(selected.clone()));
        assert_eq!(topics[2], selected);
    }

    #[test]
    fn hidden_general_is_cached_but_excluded_from_automatic_selection() {
        let chat = model::chat::tests::chat();
        let list = ForumTopicList::new(&chat);
        let mut general = snapshot(1, 100);
        general.info.is_hidden = true;
        list.upsert(general);
        list.upsert(snapshot(12, 20));
        assert_eq!(list.topics().n_items(), 1);
        assert_eq!(
            list.topics()
                .item(0)
                .and_downcast::<model::ForumTopic>()
                .unwrap()
                .id(),
            12
        );
        assert!(list.get(1).unwrap().is_general());
    }

    #[test]
    fn metadata_updates_keep_the_cached_message_preview() {
        let chat = model::chat::tests::chat();
        let list = ForumTopicList::new(&chat);
        let topic = list.upsert(snapshot(12, 20));
        let preview = chat.cache_message(model::chat::tests::td_message(2));
        topic.set_last_message(Some(preview.clone()));
        let mut info = model::forum_topic::tests::info(chat.id(), 12);
        info.name = "Renamed".into();
        list.upsert_info(info);
        assert_eq!(list.get(12), Some(topic.clone()));
        assert_eq!(topic.name(), "Renamed");
        assert_eq!(topic.last_message(), Some(preview));
    }
}
