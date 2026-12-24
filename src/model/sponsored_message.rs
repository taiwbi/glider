use std::cell::Cell;
use std::cell::OnceCell;
use std::cell::RefCell;

use glib::Properties;
use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;

use crate::model;
use crate::types::MessageId;

mod imp {
    use super::*;

    #[derive(Debug, Properties, Default)]
    #[properties(wrapper_type = super::SponsoredMessage)]
    pub(crate) struct SponsoredMessage {
        #[property(get, set, construct_only)]
        pub(super) chat: OnceCell<model::Chat>,
        #[property(get, set, construct_only)]
        pub(super) message_id: OnceCell<MessageId>,
        #[property(get, set, construct_only)]
        pub(super) content: OnceCell<model::BoxedMessageContent>,
        #[property(get, set, construct_only)]
        pub(super) is_recommended: Cell<bool>,
        #[property(get, set, construct_only)]
        pub(super) can_be_reported: Cell<bool>,
        #[property(get, set, construct_only)]
        pub(super) sponsor_label: OnceCell<String>,
        #[property(get, set, construct_only)]
        pub(super) button_text: OnceCell<String>,
        #[property(get, set, construct_only)]
        pub(super) sponsor_url: OnceCell<String>,
        #[property(get, set, construct_only)]
        pub(super) sponsor_info: OnceCell<String>,
        #[property(get, set, construct_only, nullable)]
        pub(super) sponsor_photo: RefCell<Option<model::BoxedPhoto>>,
        #[property(get, set, construct_only)]
        pub(super) accent_color_id: Cell<i32>,
        #[property(get, set, construct_only)]
        pub(super) additional_info: OnceCell<String>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for SponsoredMessage {
        const NAME: &'static str = "SponsoredMessage";
        type Type = super::SponsoredMessage;
    }

    impl ObjectImpl for SponsoredMessage {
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
    pub(crate) struct SponsoredMessage(ObjectSubclass<imp::SponsoredMessage>);
}

impl SponsoredMessage {
    fn new(chat: &model::Chat, sponsored_message: tdlib::types::SponsoredMessage) -> Self {
        glib::Object::builder()
            .property("chat", chat)
            .property("message-id", sponsored_message.message_id)
            .property(
                "content",
                model::BoxedMessageContent(sponsored_message.content),
            )
            .property("is-recommended", sponsored_message.is_recommended)
            .property("can-be-reported", sponsored_message.can_be_reported)
            .property("sponsor-label", sponsored_message.title)
            .property("button-text", sponsored_message.button_text)
            .property("sponsor-url", sponsored_message.sponsor.url)
            .property("sponsor-info", sponsored_message.sponsor.info)
            .property(
                "sponsor-photo",
                sponsored_message.sponsor.photo.map(model::BoxedPhoto),
            )
            .property("accent-color-id", sponsored_message.accent_color_id)
            .property("additional-info", sponsored_message.additional_info)
            .build()
    }

    pub(crate) async fn click(
        &self,
        is_media_click: bool,
        from_fullscreen: bool,
    ) -> Result<(), tdlib::types::Error> {
        let chat = self.chat();
        tdlib::functions::click_chat_sponsored_message(
            chat.id(),
            self.message_id(),
            is_media_click,
            from_fullscreen,
            chat.session_().client_().id(),
        )
        .await
    }

    pub(crate) async fn report(
        &self,
        option_id: String,
    ) -> Result<tdlib::enums::ReportSponsoredResult, tdlib::types::Error> {
        let chat = self.chat();
        tdlib::functions::report_chat_sponsored_message(
            chat.id(),
            self.message_id(),
            option_id,
            chat.session_().client_().id(),
        )
        .await
    }

    pub(crate) async fn request(chat: &model::Chat) -> Result<Option<Self>, tdlib::types::Error> {
        tdlib::functions::get_chat_sponsored_messages(chat.id(), chat.session_().client_().id())
            .await
            .map(
                |tdlib::enums::SponsoredMessages::SponsoredMessages(mut sponsored_messages)| {
                    sponsored_messages
                        .messages
                        .pop()
                        .map(|sponsored_message| Self::new(chat, sponsored_message))
                },
            )
    }
}
