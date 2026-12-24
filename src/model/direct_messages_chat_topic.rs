use std::cell::Cell;
use std::cell::OnceCell;
use std::cell::RefCell;

use glib::Properties;
use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;

use crate::model;

mod imp {
    use super::*;

    #[derive(Debug, Properties, Default)]
    #[properties(wrapper_type = super::DirectMessagesChatTopic)]
    pub(crate) struct DirectMessagesChatTopic {
        #[property(get, set, construct_only)]
        pub(super) chat: glib::WeakRef<model::Chat>,
        #[property(get, set, construct_only)]
        pub(super) id: OnceCell<i64>,
        pub(super) sender: OnceCell<model::MessageSender>,
        #[property(get)]
        pub(super) order: Cell<i64>,
        #[property(get)]
        pub(super) unread_count: Cell<i64>,
        #[property(get)]
        pub(super) last_read_inbox_message_id: Cell<i64>,
        #[property(get)]
        pub(super) is_marked_as_unread: Cell<bool>,
        #[property(get)]
        pub(super) last_message: RefCell<Option<model::Message>>,
        pub(super) last_message_handler: RefCell<Option<glib::SignalHandlerId>>,
        #[property(get)]
        pub(super) draft_message: RefCell<Option<model::BoxedDraftMessage>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for DirectMessagesChatTopic {
        const NAME: &'static str = "DirectMessagesChatTopic";
        type Type = super::DirectMessagesChatTopic;
    }

    impl ObjectImpl for DirectMessagesChatTopic {
        fn dispose(&self) {
            if let Some(message) = self.last_message.take() {
                if let Some(handler) = self.last_message_handler.take() {
                    message.disconnect(handler);
                }
            }
        }

        fn properties() -> &'static [glib::ParamSpec] {
            Self::derived_properties()
        }

        fn set_property(&self, id: usize, value: &glib::Value, pspec: &glib::ParamSpec) {
            self.derived_set_property(id, value, pspec)
        }

        fn property(&self, id: usize, pspec: &glib::ParamSpec) -> glib::Value {
            self.derived_property(id, pspec)
        }
    }
}

glib::wrapper! {
    pub(crate) struct DirectMessagesChatTopic(ObjectSubclass<imp::DirectMessagesChatTopic>);
}

impl DirectMessagesChatTopic {
    pub(crate) fn new(chat: &model::Chat, topic: tdlib::types::DirectMessagesChatTopic) -> Self {
        let obj: Self = glib::Object::builder()
            .property("chat", chat)
            .property("id", topic.id)
            .build();

        obj.update(topic);
        obj
    }

    pub(crate) fn update(&self, topic: tdlib::types::DirectMessagesChatTopic) {
        let chat = self.chat().unwrap();
        let imp = self.imp();

        let sender = model::MessageSender::new(&chat.session_(), &topic.sender_id);
        imp.sender.get_or_init(|| sender);

        if self.order() != topic.order {
            imp.order.set(topic.order);
            self.notify_order();
        }

        if self.unread_count() != topic.unread_count {
            imp.unread_count.set(topic.unread_count);
            self.notify_unread_count();
        }

        if self.last_read_inbox_message_id() != topic.last_read_inbox_message_id {
            imp.last_read_inbox_message_id
                .set(topic.last_read_inbox_message_id);
            self.notify_last_read_inbox_message_id();
        }

        if self.is_marked_as_unread() != topic.is_marked_as_unread {
            imp.is_marked_as_unread.set(topic.is_marked_as_unread);
            self.notify_is_marked_as_unread();
        }

        let last_message = topic
            .last_message
            .map(|message| chat.cache_message(message));
        if imp.last_message.borrow().as_ref() != last_message.as_ref() {
            self.set_last_message(last_message);
        }

        let draft_message = topic.draft_message.map(model::BoxedDraftMessage);
        if imp.draft_message.borrow().as_ref() != draft_message.as_ref() {
            imp.draft_message.replace(draft_message);
            self.notify_draft_message();
        }
    }

    fn set_last_message(&self, message: Option<model::Message>) {
        if let Some(old) = self.imp().last_message.take() {
            if let Some(handler) = self.imp().last_message_handler.take() {
                old.disconnect(handler);
            }
        }
        if let Some(message) = &message {
            let handler = message.connect_notify_local(
                None,
                glib::clone!(
                    #[weak(rename_to = topic)]
                    self,
                    move |_, _| topic.notify_last_message()
                ),
            );
            self.imp().last_message_handler.replace(Some(handler));
        }
        self.imp().last_message.replace(message);
        self.notify_last_message();
    }

    pub(crate) fn reconcile_message(&self, message: &model::Message, old_id: i64) {
        if self
            .last_message()
            .is_some_and(|last| last.id() == old_id || last.id() == message.id())
        {
            self.set_last_message(Some(message.clone()));
        }
    }

    pub(crate) fn sender(&self) -> model::MessageSender {
        self.imp().sender.get().unwrap().clone()
    }
}
