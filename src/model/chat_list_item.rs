use std::cell::Cell;
use std::cell::OnceCell;

use glib::Properties;
use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;

use crate::model;

mod imp {
    use super::*;

    #[derive(Debug, Properties, Default)]
    #[properties(wrapper_type = super::ChatListItem)]
    pub(crate) struct ChatListItem {
        #[property(get, set, construct_only)]
        pub(super) chat: glib::WeakRef<model::Chat>,
        #[property(get, set, construct_only)]
        pub(super) chat_list_type: OnceCell<model::BoxedChatListType>,
        #[property(get)]
        pub(super) is_pinned: Cell<bool>,
        #[property(get)]
        pub(super) is_sponsored: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for ChatListItem {
        const NAME: &'static str = "ChatListItem";
        type Type = super::ChatListItem;
    }

    impl ObjectImpl for ChatListItem {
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
    pub(crate) struct ChatListItem(ObjectSubclass<imp::ChatListItem>);
}

impl ChatListItem {
    pub(crate) fn new(chat: &model::Chat, position: &tdlib::types::ChatPosition) -> ChatListItem {
        let obj: Self = glib::Object::builder()
            .property("chat", chat)
            .property(
                "chat-list-type",
                model::BoxedChatListType(position.list.clone()),
            )
            .build();

        obj.imp().is_pinned.set(position.is_pinned);
        obj.imp().is_sponsored.set(is_proxy_sponsored(position));

        obj
    }

    pub(crate) fn chat_(&self) -> model::Chat {
        self.chat().unwrap()
    }

    fn set_is_pinned(&self, is_pinned: bool) {
        if self.is_pinned() == is_pinned {
            return;
        }
        self.imp().is_pinned.set(is_pinned);
        self.notify_is_pinned();
    }

    fn set_is_sponsored(&self, is_sponsored: bool) {
        if self.is_sponsored() == is_sponsored {
            return;
        }
        self.imp().is_sponsored.set(is_sponsored);
        self.notify_is_sponsored();
    }

    pub(crate) async fn toggle_is_pinned(&self) -> Result<(), tdlib::types::Error> {
        let chat = self.chat_();

        tdlib::functions::toggle_chat_is_pinned(
            self.chat_list_type().0.clone(),
            chat.id(),
            !self.is_pinned(),
            chat.session_().client_().id(),
        )
        .await
    }

    pub(crate) fn update(&self, position: &tdlib::types::ChatPosition) {
        self.set_is_pinned(position.is_pinned);
        self.set_is_sponsored(is_proxy_sponsored(position));
    }
}

fn is_proxy_sponsored(position: &tdlib::types::ChatPosition) -> bool {
    matches!(
        position.source,
        Some(tdlib::enums::ChatSource::MtprotoProxy)
    )
}
