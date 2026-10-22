use std::cell::Cell;
use std::cell::RefCell;
use std::sync::OnceLock;

use glib::prelude::*;
use glib::subclass::prelude::*;
use glib::subclass::Signal;
use gtk::glib;

use crate::model;

mod imp {
    use super::*;

    #[derive(Debug, Default)]
    pub(crate) struct MediaGroup {
        pub(super) album_id: Cell<i64>,
        pub(super) messages: RefCell<Vec<model::Message>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for MediaGroup {
        const NAME: &'static str = "MediaGroup";
        type Type = super::MediaGroup;
    }

    impl ObjectImpl for MediaGroup {
        fn signals() -> &'static [Signal] {
            static SIGNALS: OnceLock<Vec<Signal>> = OnceLock::new();
            SIGNALS.get_or_init(|| vec![Signal::builder("messages-changed").build()])
        }
    }
}

glib::wrapper! {
    pub(crate) struct MediaGroup(ObjectSubclass<imp::MediaGroup>);
}

impl MediaGroup {
    pub(crate) fn new(message: model::Message) -> Self {
        let obj: Self = glib::Object::new();

        obj.imp().album_id.set(message.media_album_id());
        obj.imp().messages.borrow_mut().push(message);

        obj
    }

    pub(crate) fn album_id(&self) -> i64 {
        self.imp().album_id.get()
    }

    /// The album's messages, ordered oldest first.
    pub(crate) fn messages(&self) -> Vec<model::Message> {
        self.imp().messages.borrow().clone()
    }

    pub(crate) fn oldest_message(&self) -> model::Message {
        self.imp().messages.borrow().first().unwrap().clone()
    }

    pub(crate) fn newest_message(&self) -> model::Message {
        self.imp().messages.borrow().last().unwrap().clone()
    }

    pub(crate) fn n_messages(&self) -> usize {
        self.imp().messages.borrow().len()
    }

    pub(crate) fn contains_message(&self, message_id: i64) -> bool {
        self.imp()
            .messages
            .borrow()
            .iter()
            .any(|message| message.id() == message_id)
    }

    /// Inserts a message into the album, keeping the messages ordered by id.
    pub(crate) fn push_message(&self, message: model::Message) {
        {
            let mut messages = self.imp().messages.borrow_mut();

            if messages
                .iter()
                .any(|m| m == &message || m.id() == message.id())
            {
                return;
            }
            let index = messages
                .iter()
                .position(|m| m.id() > message.id())
                .unwrap_or(messages.len());
            messages.insert(index, message);
        }

        self.emit_by_name::<()>("messages-changed", &[]);
    }

    /// Removes a message from the album. Returns `false` when the message was
    /// not part of the album.
    pub(crate) fn remove_message(&self, message_id: i64) -> bool {
        let removed = {
            let mut messages = self.imp().messages.borrow_mut();

            if let Some(index) = messages.iter().position(|m| m.id() == message_id) {
                messages.remove(index);
                true
            } else {
                false
            }
        };

        if removed {
            self.emit_by_name::<()>("messages-changed", &[]);
        }

        removed
    }

    pub(crate) fn reconcile_messages(&self, album_id: i64, messages: Vec<model::Message>) {
        self.imp().album_id.set(album_id);
        if *self.imp().messages.borrow() == messages {
            return;
        }
        self.imp().messages.replace(messages);
        self.emit_by_name::<()>("messages-changed", &[]);
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.imp().messages.borrow().is_empty()
    }

    /// Deletes all messages of the album.
    pub(crate) async fn delete(&self, revoke: bool) -> Result<(), tdlib::types::Error> {
        let chat = self.oldest_message().chat_();
        let message_ids = self
            .messages()
            .into_iter()
            .map(|message| message.id())
            .collect();

        tdlib::functions::delete_messages(
            chat.id(),
            message_ids,
            revoke,
            chat.session_().client_().id(),
        )
        .await
    }

    pub(crate) fn connect_messages_changed<F: Fn(&Self) + 'static>(
        &self,
        f: F,
    ) -> glib::SignalHandlerId {
        self.connect_local("messages-changed", true, move |values| {
            let obj = values[0].get().unwrap();
            f(obj);
            None
        })
    }
}
