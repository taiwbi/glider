use std::cell::Cell;
use std::cell::OnceCell;
use std::cell::RefCell;

use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;

use crate::model;

mod imp {
    use super::*;

    #[derive(Debug, Default)]
    pub(crate) struct MessageThread {
        pub(super) source: OnceCell<model::Message>,
        pub(super) chat: OnceCell<model::Chat>,
        pub(super) id: Cell<i64>,
        pub(super) roots: RefCell<Vec<model::Message>>,
        pub(super) reply_info: RefCell<Option<tdlib::types::MessageReplyInfo>>,
        pub(super) draft: RefCell<Option<model::BoxedDraftMessage>>,
        pub(super) draft_generation: Cell<u64>,
        pub(super) draft_dirty: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for MessageThread {
        const NAME: &'static str = "MessageThread";
        type Type = super::MessageThread;
    }

    impl ObjectImpl for MessageThread {}
}

glib::wrapper! {
    pub(crate) struct MessageThread(ObjectSubclass<imp::MessageThread>);
}

impl MessageThread {
    pub(crate) async fn load(source: &model::Message) -> Result<Self, tdlib::types::Error> {
        let session = source.chat_().session_();
        let client_id = session.client_().id();
        let tdlib::enums::MessageThreadInfo::MessageThreadInfo(info) =
            tdlib::functions::get_message_thread(source.chat_().id(), source.id(), client_id)
                .await?;

        let chat = session.resolve_chat(info.chat_id).await?;
        session.resolve_message_senders(&info.messages).await?;
        let obj = session
            .message_thread(source)
            .filter(|thread| thread.id() == info.message_thread_id && thread.chat() == chat)
            .unwrap_or_else(|| {
                let obj: Self = glib::Object::new();
                obj.imp().source.set(source.clone()).unwrap();
                obj.imp().chat.set(chat.clone()).unwrap();
                obj.imp().id.set(info.message_thread_id);
                obj
            });
        let imp = obj.imp();
        imp.roots.replace(
            info.messages
                .into_iter()
                .map(|m| chat.cache_message(m))
                .collect(),
        );
        imp.reply_info.replace(info.reply_info);
        if !imp.draft_dirty.get() {
            imp.draft
                .replace(info.draft_message.map(model::BoxedDraftMessage));
        }
        session.cache_message_thread(&obj);
        Ok(obj)
    }

    pub(crate) fn source(&self) -> model::Message {
        self.imp().source.get().unwrap().clone()
    }

    pub(crate) fn chat(&self) -> model::Chat {
        self.imp().chat.get().unwrap().clone()
    }

    pub(crate) fn id(&self) -> i64 {
        self.imp().id.get()
    }

    pub(crate) fn roots(&self) -> Vec<model::Message> {
        self.imp().roots.borrow().clone()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.imp()
            .reply_info
            .borrow()
            .as_ref()
            .is_some_and(|info| info.reply_count == 0)
    }

    pub(crate) fn is_root(&self, id: i64) -> bool {
        id == self.id()
            || self
                .imp()
                .roots
                .borrow()
                .iter()
                .any(|message| message.id() == id)
    }

    pub(crate) fn last_message_id(&self) -> i64 {
        let source_id = self
            .source()
            .interaction_info()
            .reply_info()
            .map(|info| info.0.last_message_id)
            .unwrap_or(0);
        let thread_id = self
            .imp()
            .reply_info
            .borrow()
            .as_ref()
            .map(|info| info.last_message_id)
            .unwrap_or(0);
        source_id.max(thread_id)
    }

    pub(crate) fn last_read_message_id(&self) -> i64 {
        self.imp()
            .reply_info
            .borrow()
            .as_ref()
            .map(|info| info.last_read_inbox_message_id)
            .unwrap_or(0)
    }

    pub(crate) fn draft(&self) -> Option<model::BoxedDraftMessage> {
        self.imp().draft.borrow().clone()
    }

    pub(crate) fn set_draft(&self, draft: Option<model::BoxedDraftMessage>) {
        let imp = self.imp();
        imp.draft.replace(draft);
        imp.draft_dirty.set(true);
        imp.draft_generation
            .set(imp.draft_generation.get().wrapping_add(1));
    }

    pub(crate) fn draft_generation(&self) -> u64 {
        self.imp().draft_generation.get()
    }

    pub(crate) fn draft_saved(&self, generation: u64) {
        if self.draft_generation() == generation {
            self.imp().draft_dirty.set(false);
        }
    }

    pub(crate) async fn history(
        &self,
        from_id: i64,
        offset: i32,
        limit: i32,
    ) -> Result<Vec<model::Message>, tdlib::types::Error> {
        let tdlib::enums::Messages::Messages(data) = tdlib::functions::get_message_thread_history(
            self.chat().id(),
            self.id(),
            from_id,
            offset,
            limit,
            self.chat().session_().client_().id(),
        )
        .await?;
        let chat = self.chat();
        let messages = data.messages.into_iter().flatten().collect::<Vec<_>>();
        chat.session_().resolve_message_senders(&messages).await?;
        Ok(messages
            .into_iter()
            .map(|message| chat.cache_message(message))
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sending_uses_the_discussion_thread_topic() {
        let thread: MessageThread = glib::Object::new();
        thread.imp().id.set(456);
        let scope = model::ChatHistoryScope::Thread(thread.clone());
        assert_eq!(
            scope.topic(),
            Some(tdlib::enums::MessageTopic::Thread(
                tdlib::types::MessageTopicThread {
                    message_thread_id: 456
                },
            ))
        );
        assert!(thread.is_root(456));
        assert!(!thread.is_root(789));
    }

    #[test]
    fn older_draft_save_cannot_clear_a_newer_revision() {
        let thread: MessageThread = glib::Object::new();
        thread.set_draft(None);
        let first = thread.draft_generation();
        thread.set_draft(None);
        thread.draft_saved(first);
        assert!(thread.imp().draft_dirty.get());
        thread.draft_saved(thread.draft_generation());
        assert!(!thread.imp().draft_dirty.get());
    }
}
