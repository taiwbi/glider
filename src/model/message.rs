use std::cell::Cell;
use std::cell::OnceCell;
use std::cell::RefCell;

use glib::clone;
use glib::Properties;
use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;

use crate::expressions;
use crate::model;
use crate::types::MessageSenderId;
use crate::utils;

#[derive(Clone, Debug, glib::Boxed)]
#[boxed_type(name = "MessageSender")]
pub(crate) enum MessageSender {
    User(model::User),
    Chat(model::Chat),
}

impl MessageSender {
    pub(crate) fn new(
        session: &model::ClientStateSession,
        sender: &tdlib::enums::MessageSender,
    ) -> Self {
        use tdlib::enums::MessageSender::*;

        match sender {
            User(data) => Self::User(session.user(data.user_id)),
            Chat(data) => Self::Chat(session.chat(data.chat_id)),
        }
    }

    pub(crate) fn as_user(&self) -> Option<&model::User> {
        match self {
            Self::User(user) => Some(user),
            _ => None,
        }
    }

    pub(crate) fn id(&self) -> MessageSenderId {
        match self {
            Self::User(user) => user.id(),
            Self::Chat(chat) => chat.id(),
        }
    }
}

mod imp {
    use super::*;

    #[derive(Debug, Properties, Default)]
    #[properties(wrapper_type = super::Message)]
    pub(crate) struct Message {
        #[property(get, set, construct_only)]
        pub(super) chat: glib::WeakRef<model::Chat>,
        #[property(get, set, construct_only)]
        pub(super) id: OnceCell<i64>,
        #[property(get, set, construct_only)]
        pub(super) sender: OnceCell<MessageSender>,
        #[property(get, set, construct_only)]
        pub(super) is_outgoing: OnceCell<bool>,
        #[property(get, set, construct_only)]
        pub(super) is_channel_post: OnceCell<bool>,
        #[property(get)]
        pub(super) can_get_message_thread: Cell<bool>,
        #[property(get)]
        pub(super) can_be_forwarded: Cell<bool>,
        #[property(get)]
        pub(super) can_be_edited: Cell<bool>,
        #[property(get)]
        pub(super) can_be_deleted_only_for_self: Cell<bool>,
        #[property(get)]
        pub(super) can_be_deleted_for_all_users: Cell<bool>,
        #[property(get, set, construct_only)]
        pub(super) sending_state: OnceCell<Option<model::BoxedMessageSendingState>>,
        #[property(get, set, construct_only)]
        pub(super) date: OnceCell<i32>,
        #[property(get, set, construct_only)]
        pub(super) media_album_id: OnceCell<i64>,
        #[property(get, set, construct_only)]
        pub(super) topic_id: OnceCell<Option<model::BoxedMessageTopic>>,
        #[property(get, set, construct_only)]
        pub(super) interaction_info: OnceCell<model::MessageInteractionInfo>,
        #[property(get, set, construct_only)]
        pub(super) forward_info: OnceCell<Option<model::MessageForwardInfo>>,
        #[property(get, set, construct_only)]
        pub(super) reply_to: OnceCell<Option<model::BoxedMessageReplyTo>>,
        #[property(get)]
        pub(super) content: RefCell<model::BoxedMessageContent>,
        #[property(get)]
        pub(super) reply_markup: RefCell<Option<model::BoxedReplyMarkup>>,
        #[property(get)]
        pub(super) is_edited: Cell<bool>,
        #[property(get, set, construct_only)]
        pub(super) can_be_pinned: OnceCell<bool>,
        #[property(get)]
        pub(super) is_pinned: Cell<bool>,
        #[property(get, set)]
        pub(super) spoiler_revealed: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Message {
        const NAME: &'static str = "Message";
        type Type = super::Message;
    }

    impl ObjectImpl for Message {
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
    pub(crate) struct Message(ObjectSubclass<imp::Message>);
}

impl Message {
    pub(crate) fn editable_text(&self) -> Option<tdlib::types::FormattedText> {
        use tdlib::enums::MessageContent::*;

        match self.content().0 {
            MessageText(data) => Some(data.text),
            MessagePhoto(data) => Some(data.caption),
            MessageVideo(data) => Some(data.caption),
            _ => None,
        }
    }

    pub(crate) fn photo_spoiler_hidden(&self) -> bool {
        matches!(self.content().0, tdlib::enums::MessageContent::MessagePhoto(data) if data.has_spoiler)
            && !self.spoiler_revealed()
    }

    pub(crate) fn new(chat: &model::Chat, td_message: tdlib::types::Message) -> Self {
        let can_be_pinned = match chat.chat_type() {
            model::ChatType::Private(_) | model::ChatType::Secret(_) => true,
            model::ChatType::BasicGroup(basic_group) => {
                let status = &basic_group.status().0;
                match status {
                    tdlib::enums::ChatMemberStatus::Creator(_) => true,
                    tdlib::enums::ChatMemberStatus::Administrator(admin) => {
                        admin.rights.can_pin_messages
                    }
                    _ => chat.permissions().0.can_pin_messages,
                }
            }
            model::ChatType::Supergroup(supergroup) => {
                let status = &supergroup.status().0;
                let is_channel = supergroup.is_channel();
                match status {
                    tdlib::enums::ChatMemberStatus::Creator(_) => true,
                    tdlib::enums::ChatMemberStatus::Administrator(admin) => {
                        if is_channel {
                            admin.rights.can_edit_messages
                        } else {
                            admin.rights.can_pin_messages
                        }
                    }
                    _ => {
                        if is_channel {
                            false
                        } else {
                            chat.permissions().0.can_pin_messages
                        }
                    }
                }
            }
        };

        let obj: Self = glib::Object::builder()
            .property("chat", chat)
            .property("id", td_message.id)
            .property(
                "sender",
                match &td_message.sender_id {
                    tdlib::enums::MessageSender::Chat(sender) if sender.chat_id == chat.id() => {
                        model::MessageSender::Chat(chat.clone())
                    }
                    sender => model::MessageSender::new(&chat.session_(), sender),
                },
            )
            .property("is-outgoing", td_message.is_outgoing)
            .property("is-channel-post", td_message.is_channel_post)
            .property(
                "sending-state",
                td_message
                    .sending_state
                    .map(model::BoxedMessageSendingState),
            )
            .property("date", td_message.date)
            .property("media-album-id", td_message.media_album_id)
            .property("topic-id", td_message.topic_id.map(model::BoxedMessageTopic))
            .property(
                "interaction-info",
                model::MessageInteractionInfo::from(td_message.interaction_info),
            )
            .property(
                "forward-info",
                td_message
                    .forward_info
                    .map(|forward_info| model::MessageForwardInfo::new(chat, forward_info)),
            )
            .property(
                "reply-to",
                td_message.reply_to.map(model::BoxedMessageReplyTo),
            )
            .property("can-be-pinned", can_be_pinned)
            .build();

        let imp = obj.imp();

        imp.content
            .replace(model::BoxedMessageContent(td_message.content));
        imp.is_edited.set(td_message.edit_date > 0);
        imp.reply_markup
            .replace(td_message.reply_markup.map(model::BoxedReplyMarkup));
        imp.is_pinned.set(td_message.is_pinned);

        // TDLib no longer sends these along with the message itself; assume the message is
        // fully actionable until `fetch_message_properties` below tells us otherwise.
        imp.can_be_forwarded.set(true);
        imp.can_be_edited.set(true);
        imp.can_be_deleted_only_for_self.set(true);
        imp.can_be_deleted_for_all_users.set(true);

        utils::spawn(clone!(#[weak] obj, async move {
            obj.fetch_message_properties().await;
        }));

        obj
    }

    pub(crate) fn chat_(&self) -> model::Chat {
        self.chat().unwrap()
    }

    pub(crate) fn belongs_to_direct_messages_topic(&self, topic_id: i64) -> bool {
        self.topic_id()
            .and_then(|topic| topic.direct_messages_topic_id())
            == Some(topic_id)
    }

    pub(crate) fn update_from_td(&self, message: tdlib::types::Message) {
        self.set_reply_markup(message.reply_markup.map(model::BoxedReplyMarkup));
        self.set_content(model::BoxedMessageContent(message.content));
        self.set_is_edited(message.edit_date > 0);
        self.set_is_pinned(message.is_pinned);
        self.interaction_info().update(message.interaction_info);
    }

    pub(crate) fn handle_update(&self, update: tdlib::enums::Update) {
        use tdlib::enums::Update::*;

        match update {
            MessageContent(data) => {
                let new_content = model::BoxedMessageContent(data.new_content);
                self.set_content(new_content);
            }
            MessageEdited(data) => {
                self.set_is_edited(data.edit_date > 0);
                self.set_reply_markup(data.reply_markup.map(model::BoxedReplyMarkup));
            }
            MessageInteractionInfo(data) => self.interaction_info().update(data.interaction_info),
            _ => {}
        }
    }

    pub(crate) async fn delete(&self, revoke: bool) -> Result<(), tdlib::types::Error> {
        let chat = self.chat_();
        tdlib::functions::delete_messages(
            chat.id(),
            vec![self.id()],
            revoke,
            chat.session_().client_().id(),
        )
        .await
    }

    async fn fetch_message_properties(&self) {
        let chat = self.chat_();
        let client_id = chat.session_().client_().id();
        let result =
            tdlib::functions::get_message_properties(chat.id(), self.id(), client_id).await;

        if let Ok(tdlib::enums::MessageProperties::MessageProperties(properties)) = result {
            if self
                .imp()
                .can_get_message_thread
                .replace(properties.can_get_message_thread)
                != properties.can_get_message_thread
            {
                self.notify_can_get_message_thread();
            }
            self.set_can_be_forwarded(properties.can_be_forwarded);
            self.set_can_be_edited(properties.can_be_edited);
            self.set_can_be_deleted_only_for_self(properties.can_be_deleted_only_for_self);
            self.set_can_be_deleted_for_all_users(properties.can_be_deleted_for_all_users);
        }
    }

    fn set_reply_markup(&self, markup: Option<model::BoxedReplyMarkup>) {
        if self.reply_markup() == markup {
            return;
        }
        self.imp().reply_markup.replace(markup);
        self.notify_reply_markup();
    }

    fn set_content(&self, content: model::BoxedMessageContent) {
        let old_content = self.content();
        if old_content == content {
            return;
        }
        let same_photo = match (&old_content.0, &content.0) {
            (
                tdlib::enums::MessageContent::MessagePhoto(old),
                tdlib::enums::MessageContent::MessagePhoto(new),
            ) => {
                old.has_spoiler == new.has_spoiler
                    && old.photo.sizes.last().map(|size| size.photo.id)
                        == new.photo.sizes.last().map(|size| size.photo.id)
            }
            _ => false,
        };
        self.imp().content.replace(content);
        if !same_photo {
            self.set_spoiler_revealed(false);
        }
        self.notify_content();
    }

    fn set_is_edited(&self, is_edited: bool) {
        if self.is_edited() == is_edited {
            return;
        }
        self.imp().is_edited.set(is_edited);
        self.notify_is_edited();
    }

    fn set_can_be_forwarded(&self, can_be_forwarded: bool) {
        if self.can_be_forwarded() == can_be_forwarded {
            return;
        }
        self.imp().can_be_forwarded.set(can_be_forwarded);
        self.notify_can_be_forwarded();
    }

    fn set_can_be_edited(&self, can_be_edited: bool) {
        if self.can_be_edited() == can_be_edited {
            return;
        }
        self.imp().can_be_edited.set(can_be_edited);
        self.notify_can_be_edited();
    }

    fn set_can_be_deleted_only_for_self(&self, can_be_deleted_only_for_self: bool) {
        if self.can_be_deleted_only_for_self() == can_be_deleted_only_for_self {
            return;
        }
        self.imp()
            .can_be_deleted_only_for_self
            .set(can_be_deleted_only_for_self);
        self.notify_can_be_deleted_only_for_self();
    }

    fn set_can_be_deleted_for_all_users(&self, can_be_deleted_for_all_users: bool) {
        if self.can_be_deleted_for_all_users() == can_be_deleted_for_all_users {
            return;
        }
        self.imp()
            .can_be_deleted_for_all_users
            .set(can_be_deleted_for_all_users);
        self.notify_can_be_deleted_for_all_users();
    }

    pub(crate) fn sender_name_expression(&self) -> gtk::Expression {
        match self.sender() {
            MessageSender::User(user) => {
                let user_expression = gtk::ConstantExpression::new(user);
                expressions::user_display_name(&user_expression)
            }
            MessageSender::Chat(chat) => gtk::ConstantExpression::new(chat)
                .chain_property::<model::Chat>("title")
                .upcast(),
        }
    }

    pub(crate) fn sender_display_name_expression(&self) -> gtk::Expression {
        if self.chat_().is_own_chat() {
            self.forward_info()
                .map(|forward_info| forward_info.origin())
                .map(|forward_origin| match forward_origin {
                    model::MessageForwardOrigin::User(user) => {
                        let user_expression = gtk::ObjectExpression::new(&user);
                        expressions::user_display_name(&user_expression)
                    }
                    model::MessageForwardOrigin::Chat { chat, .. }
                    | model::MessageForwardOrigin::Channel { chat, .. } => {
                        gtk::ConstantExpression::new(chat)
                            .chain_property::<model::Chat>("title")
                            .upcast()
                    }
                    model::MessageForwardOrigin::HiddenUser { sender_name }
                    | model::MessageForwardOrigin::MessageImport { sender_name } => {
                        gtk::ConstantExpression::new(sender_name).upcast()
                    }
                })
                .unwrap_or_else(|| self.sender_name_expression())
        } else {
            self.sender_name_expression()
        }
    }

    pub(crate) fn set_is_pinned(&self, is_pinned: bool) {
        if self.is_pinned() == is_pinned {
            return;
        }
        self.imp().is_pinned.set(is_pinned);
        self.notify_is_pinned();
    }

    pub(crate) async fn pin(
        &self,
        disable_notification: bool,
        only_for_self: bool,
    ) -> Result<(), tdlib::types::Error> {
        let chat = self.chat_();
        tdlib::functions::pin_chat_message(
            chat.id(),
            self.id(),
            disable_notification,
            only_for_self,
            chat.session_().client_().id(),
        )
        .await
    }

    pub(crate) async fn unpin(&self) -> Result<(), tdlib::types::Error> {
        let chat = self.chat_();
        tdlib::functions::unpin_chat_message(
            chat.id(),
            self.id(),
            chat.session_().client_().id(),
        )
        .await
    }

    pub(crate) async fn add_reaction(
        &self,
        reaction_type: tdlib::enums::ReactionType,
        is_big: bool,
    ) -> Result<(), tdlib::types::Error> {
        let chat = self.chat_();
        tdlib::functions::add_message_reaction(
            chat.id(),
            self.id(),
            reaction_type,
            is_big,
            true, // update_recent_reactions
            chat.session_().client_().id(),
        )
        .await
    }

    pub(crate) async fn remove_reaction(
        &self,
        reaction_type: tdlib::enums::ReactionType,
    ) -> Result<(), tdlib::types::Error> {
        let chat = self.chat_();
        tdlib::functions::remove_message_reaction(
            chat.id(),
            self.id(),
            reaction_type,
            chat.session_().client_().id(),
        )
        .await
    }
}
