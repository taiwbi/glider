use std::cell::Cell;
use std::cell::OnceCell;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::OnceLock;

use glib::subclass::Signal;
use glib::Properties;
use gtk::gio;
use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;

use crate::model;
use crate::types::ChatId;
use crate::types::MessageId;

#[derive(Clone, Debug, glib::Boxed)]
#[boxed_type(name = "ChatType")]
pub(crate) enum ChatType {
    Private(model::User),
    BasicGroup(model::BasicGroup),
    Supergroup(model::Supergroup),
    Secret(model::SecretChat),
}

impl ChatType {
    pub(crate) fn from_td_object(
        _type: &tdlib::enums::ChatType,
        session: &model::ClientStateSession,
    ) -> Self {
        use tdlib::enums::ChatType::*;

        match _type {
            Private(data) => {
                let user = session.user(data.user_id);
                Self::Private(user)
            }
            BasicGroup(data) => {
                let basic_group = session.basic_group(data.basic_group_id);
                Self::BasicGroup(basic_group)
            }
            Supergroup(data) => {
                let supergroup = session.supergroup(data.supergroup_id);
                Self::Supergroup(supergroup)
            }
            Secret(data) => {
                let secret_chat = session.secret_chat(data.secret_chat_id);
                Self::Secret(secret_chat)
            }
        }
    }

    pub(crate) fn user(&self) -> Option<model::User> {
        Some(match self {
            ChatType::Private(user) => user.to_owned(),
            ChatType::Secret(secret_chat) => secret_chat.user_(),
            _ => return None,
        })
    }

    pub(crate) fn basic_group(&self) -> Option<&model::BasicGroup> {
        Some(match self {
            ChatType::BasicGroup(basic_group) => basic_group,
            _ => return None,
        })
    }

    pub(crate) fn supergroup(&self) -> Option<&model::Supergroup> {
        Some(match self {
            ChatType::Supergroup(supergroup) => supergroup,
            _ => return None,
        })
    }
}

mod imp {
    use super::*;

    #[derive(Debug, Properties, Default)]
    #[properties(wrapper_type = super::Chat)]
    pub(crate) struct Chat {
        pub(super) messages: RefCell<HashMap<i64, model::Message>>,
        pub(super) retired_message_ids: RefCell<HashMap<i64, model::Message>>,
        pub(super) last_message_handler: RefCell<Option<glib::SignalHandlerId>>,
        pub(super) direct_messages_topics: OnceCell<gio::ListStore>,
        pub(super) forum_topics: OnceCell<model::ForumTopicList>,
        #[property(get, set, construct_only)]
        pub(super) session: glib::WeakRef<model::ClientStateSession>,
        #[property(get, set, construct_only)]
        pub(super) id: Cell<ChatId>,
        #[property(get, set, construct_only)]
        pub(super) chat_type: OnceCell<ChatType>,
        #[property(get)]
        pub(super) block_list: RefCell<Option<model::BoxedBlockList>>,
        #[property(get)]
        pub(super) title: RefCell<String>,
        #[property(get)]
        pub(super) avatar: RefCell<Option<model::Avatar>>,
        #[property(get)]
        pub(super) last_read_inbox_message_id: Cell<MessageId>,
        #[property(get)]
        pub(super) last_read_outbox_message_id: Cell<MessageId>,
        #[property(get)]
        pub(super) is_marked_as_unread: Cell<bool>,
        #[property(get)]
        pub(super) last_message: RefCell<Option<model::Message>>,
        #[property(get)]
        pub(super) unread_mention_count: Cell<i32>,
        #[property(get)]
        pub(super) unread_count: Cell<i32>,
        #[property(get)]
        pub(super) draft_message: RefCell<Option<model::BoxedDraftMessage>>,
        #[property(get)]
        pub(super) notification_settings: RefCell<model::BoxedChatNotificationSettings>,
        #[property(get = Self::actions)]
        pub(super) actions: OnceCell<model::ChatActionList>,
        #[property(get)]
        pub(super) permissions: RefCell<model::BoxedChatPermissions>,
        #[property(get)]
        pub(super) pinned_message_id: Cell<MessageId>,
        pub(super) pinned_message_dirty: Cell<bool>,
        pub(super) pinned_message_watchers: Cell<u32>,
        pub(super) pinned_message_refresh_in_flight: Cell<bool>,
        pub(super) pinned_message_refresh_pending: Cell<bool>,
        #[property(get)]
        pub(super) reply_markup_message_id: Cell<MessageId>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Chat {
        const NAME: &'static str = "Chat";
        type Type = super::Chat;
    }

    impl ObjectImpl for Chat {
        fn signals() -> &'static [Signal] {
            static SIGNALS: OnceLock<Vec<Signal>> = OnceLock::new();
            SIGNALS.get_or_init(|| {
                vec![
                    Signal::builder("new-message")
                        .param_types([model::Message::static_type()])
                        .build(),
                    Signal::builder("message-send-updated")
                        .param_types([model::Message::static_type(), i64::static_type()])
                        .build(),
                    Signal::builder("deleted-message")
                        .param_types([model::Message::static_type()])
                        .build(),
                ]
            })
        }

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

    impl Chat {
        pub(crate) fn actions(&self) -> model::ChatActionList {
            self.actions
                .get_or_init(|| model::ChatActionList::from(&*self.obj()))
                .to_owned()
        }
    }
}

glib::wrapper! {
    pub(crate) struct Chat(ObjectSubclass<imp::Chat>);
}

impl Chat {
    pub(crate) fn is_forum(&self) -> bool {
        self.chat_type()
            .supergroup()
            .is_some_and(|group| group.is_forum())
    }

    pub(crate) fn forum_topics(&self) -> model::ForumTopicList {
        self.imp()
            .forum_topics
            .get_or_init(|| model::ForumTopicList::new(self))
            .clone()
    }

    pub(crate) fn loaded_forum_topics(&self) -> Option<model::ForumTopicList> {
        self.imp().forum_topics.get().cloned()
    }

    pub(crate) fn new(session: &model::ClientStateSession, td_chat: tdlib::types::Chat) -> Self {
        let obj: Self = glib::Object::builder()
            .property("session", session)
            .property("id", td_chat.id)
            .property(
                "chat-type",
                ChatType::from_td_object(&td_chat.r#type, session),
            )
            .build();

        let imp = obj.imp();

        imp.block_list
            .replace(td_chat.block_list.map(model::BoxedBlockList));
        imp.title.replace(td_chat.title);
        imp.avatar.replace(td_chat.photo.map(model::Avatar::from));
        imp.last_read_inbox_message_id
            .set(td_chat.last_read_inbox_message_id);
        imp.last_read_outbox_message_id
            .set(td_chat.last_read_outbox_message_id);
        imp.is_marked_as_unread.set(td_chat.is_marked_as_unread);
        obj.set_last_message(
            td_chat
                .last_message
                .map(|message| obj.cache_message(message)),
        );
        imp.unread_mention_count.set(td_chat.unread_mention_count);
        imp.unread_count.set(td_chat.unread_count);
        imp.draft_message
            .replace(td_chat.draft_message.map(model::BoxedDraftMessage));
        imp.notification_settings
            .replace(model::BoxedChatNotificationSettings(
                td_chat.notification_settings,
            ));
        imp.permissions
            .replace(model::BoxedChatPermissions(td_chat.permissions));
        imp.reply_markup_message_id
            .set(td_chat.reply_markup_message_id);
        imp.direct_messages_topics
            .set(gio::ListStore::new::<model::DirectMessagesChatTopic>())
            .unwrap();
        // Lazily fetched when the chat is opened in ChatHistory to avoid flooding
        // Telegram with getFullChannel requests during initial chat list load.
        imp.pinned_message_dirty.set(true);

        obj
    }

    pub(crate) fn handle_update(&self, update: tdlib::enums::Update) {
        use std::option::Option;

        use tdlib::enums::Update::*;

        let imp = self.imp();

        let forum_update = self
            .loaded_forum_topics()
            .map(|topics| (topics, update.clone()));

        match update {
            ChatAction(update) => {
                self.actions().handle_update(update);
                // TODO: Remove this at some point. Widgets should use the `items-changed` signal
                // for updating their state in the future.
                self.notify_actions();
            }
            ChatDraftMessage(update) => {
                self.set_draft_message(update.draft_message.map(model::BoxedDraftMessage));
            }
            ChatBlockList(update) => {
                self.set_block_list(update.block_list.map(model::BoxedBlockList))
            }
            ChatIsMarkedAsUnread(update) => self.set_marked_as_unread(update.is_marked_as_unread),
            ChatLastMessage(update) => {
                self.set_last_message(update.last_message.map(|m| self.cache_message(m)));
            }
            ChatNotificationSettings(update) => {
                self.set_notification_settings(model::BoxedChatNotificationSettings(
                    update.notification_settings,
                ));
            }
            ChatPermissions(update) => {
                self.set_permissions(model::BoxedChatPermissions(update.permissions))
            }
            MessageIsPinned(_) => {
                imp.pinned_message_dirty.set(true);
                if imp.pinned_message_watchers.get() > 0 {
                    self.refresh_pinned_message();
                }
            }
            ChatPhoto(update) => self.set_avatar(update.photo.map(Into::into)),
            ChatReadInbox(update) => {
                self.set_last_read_inbox_message_id(update.last_read_inbox_message_id);
                self.set_unread_count(update.unread_count);
            }
            ChatReadOutbox(update) => {
                self.set_last_read_outbox_message_id(update.last_read_outbox_message_id);
            }
            ChatTitle(update) => self.set_title(update.title),
            ChatReplyMarkup(update) => {
                let reply_markup_message_id = update
                    .reply_markup_message
                    .map(|message| message.id)
                    .unwrap_or(0);
                if imp
                    .reply_markup_message_id
                    .replace(reply_markup_message_id)
                    != reply_markup_message_id
                {
                    self.notify_reply_markup_message_id();
                }
            }
            ChatUnreadMentionCount(update) => {
                self.set_unread_mention_count(update.unread_mention_count)
            }
            DeleteMessages(data) => {
                // FIXME: This should be removed after we notify opened and closed chats to TDLib
                // See discussion here: https://t.me/tdlibchat/65304
                if !data.from_cache {
                    let mut messages = imp.messages.borrow_mut();
                    let deleted_messages: Vec<model::Message> = data
                        .message_ids
                        .into_iter()
                        .filter_map(|id| messages.remove(&id))
                        .collect();

                    drop(messages);
                    imp.retired_message_ids
                        .borrow_mut()
                        .retain(|_, cached| !deleted_messages.contains(cached));
                    for message in deleted_messages {
                        self.emit_by_name::<()>("deleted-message", &[&message]);
                    }
                }
            }
            MessageContent(ref data) => {
                if let Some(message) = self.message(data.message_id) {
                    message.handle_update(update);
                }
            }
            MessageEdited(ref data) => {
                if let Some(message) = self.message(data.message_id) {
                    message.handle_update(update);
                }
            }
            MessageInteractionInfo(ref data) => {
                if let Some(message) = self.message(data.message_id) {
                    message.handle_update(update);
                }
            }
            MessageSendSucceeded(data) => {
                self.update_sent_message(data.old_message_id, data.message);
            }
            MessageSendFailed(data) => {
                self.update_sent_message(data.old_message_id, data.message);
            }
            NewMessage(data) => {
                let message = self.cache_message(data.message);
                self.emit_by_name::<()>("new-message", &[&message]);
            }
            MessageMentionRead(update) => {
                self.set_unread_mention_count(update.unread_mention_count)
            }
            _ => {}
        }
        if let Some((topics, update)) = forum_update {
            topics.handle_update(&update);
        }
    }

    pub(crate) fn session_(&self) -> model::ClientStateSession {
        self.session().unwrap()
    }

    pub(crate) fn is_blocked(&self) -> bool {
        matches!(
            self.block_list(),
            Some(model::BoxedBlockList(tdlib::enums::BlockList::Main))
        )
    }

    fn set_block_list(&self, block_list: Option<model::BoxedBlockList>) {
        if self.block_list() == block_list {
            return;
        }
        self.imp().block_list.replace(block_list);
        self.notify_block_list();
    }

    fn set_title(&self, title: String) {
        if self.title() == title {
            return;
        }
        self.imp().title.replace(title);
        self.notify_title();
    }

    fn set_avatar(&self, avatar: Option<model::Avatar>) {
        if self.avatar() == avatar {
            return;
        }
        self.imp().avatar.replace(avatar);
        self.notify_avatar();
    }

    fn set_last_read_inbox_message_id(&self, id: MessageId) {
        if self.last_read_inbox_message_id() == id {
            return;
        }
        self.imp().last_read_inbox_message_id.set(id);
        self.notify_last_read_inbox_message_id();
    }

    fn set_last_read_outbox_message_id(&self, id: MessageId) {
        if self.last_read_outbox_message_id() == id {
            return;
        }
        self.imp().last_read_outbox_message_id.set(id);
        self.notify_last_read_outbox_message_id();
    }

    fn set_marked_as_unread(&self, is_marked_as_unread: bool) {
        if self.is_marked_as_unread() == is_marked_as_unread {
            return;
        }
        self.imp().is_marked_as_unread.set(is_marked_as_unread);
        self.notify_is_marked_as_unread();
    }

    fn set_last_message(&self, last_message: Option<model::Message>) {
        if self.last_message() == last_message {
            return;
        }
        if let Some(old) = self.imp().last_message.take() {
            if let Some(handler) = self.imp().last_message_handler.take() {
                old.disconnect(handler);
            }
        }
        if let Some(message) = &last_message {
            let handler = message.connect_notify_local(
                None,
                glib::clone!(
                    #[weak(rename_to = chat)]
                    self,
                    move |_, _| chat.notify_last_message()
                ),
            );
            self.imp().last_message_handler.replace(Some(handler));
        }
        self.imp().last_message.replace(last_message);
        self.notify_last_message();
    }

    fn set_unread_mention_count(&self, unread_mention_count: i32) {
        if self.unread_mention_count() == unread_mention_count {
            return;
        }
        self.imp().unread_mention_count.set(unread_mention_count);
        self.notify_unread_mention_count();
    }

    fn set_unread_count(&self, unread_count: i32) {
        if self.unread_count() == unread_count {
            return;
        }
        self.imp().unread_count.set(unread_count);
        self.notify_unread_count()
    }

    fn set_draft_message(&self, draft_message: Option<model::BoxedDraftMessage>) {
        if self.draft_message() == draft_message {
            return;
        }
        self.imp().draft_message.replace(draft_message);
        self.notify_draft_message();
    }

    fn set_notification_settings(
        &self,
        notification_settings: model::BoxedChatNotificationSettings,
    ) {
        if self.notification_settings() == notification_settings {
            return;
        }
        self.imp()
            .notification_settings
            .replace(notification_settings);
        self.notify_notification_settings();
    }

    pub(crate) fn is_own_chat(&self) -> bool {
        self.chat_type().user() == Some(self.session_().me_())
    }

    fn set_permissions(&self, permissions: model::BoxedChatPermissions) {
        if self.permissions() == permissions {
            return;
        }
        self.imp().permissions.replace(permissions);
        self.notify_permissions();
    }

    pub(crate) fn connect_new_message<F: Fn(&Self, model::Message) + 'static>(
        &self,
        f: F,
    ) -> glib::SignalHandlerId {
        self.connect_local("new-message", true, move |values| {
            let obj = values[0].get().unwrap();
            let message = values[1].get().unwrap();
            f(obj, message);
            None
        })
    }

    pub(crate) fn connect_message_send_updated<F: Fn(&Self, model::Message, i64) + 'static>(
        &self,
        f: F,
    ) -> glib::SignalHandlerId {
        self.connect_local("message-send-updated", true, move |values| {
            f(
                values[0].get().unwrap(),
                values[1].get().unwrap(),
                values[2].get().unwrap(),
            );
            None
        })
    }

    fn update_sent_message(&self, old_id: i64, data: tdlib::types::Message) {
        let original = self.message(old_id).or_else(|| {
            self.imp()
                .retired_message_ids
                .borrow()
                .get(&old_id)
                .cloned()
        });
        let Some(message) = original else {
            let existing = self.message(data.id).is_some();
            let message = self.cache_message(data);
            if old_id != message.id() {
                self.imp()
                    .retired_message_ids
                    .borrow_mut()
                    .insert(old_id, message.clone());
            }
            self.reconcile_message_references(&message, old_id);
            if existing {
                message.refresh_properties();
            }
            if existing {
                self.emit_by_name::<()>("message-send-updated", &[&message, &old_id]);
            } else {
                self.emit_by_name::<()>("new-message", &[&message]);
            }
            return;
        };
        let guard = message.freeze_notify();
        let id = data.id;
        {
            let mut messages = self.imp().messages.borrow_mut();
            messages.remove(&old_id);
            messages.insert(id, message.clone());
        }
        if old_id != id {
            self.imp()
                .retired_message_ids
                .borrow_mut()
                .insert(old_id, message.clone());
        }
        message.update_from_td(data);
        message.refresh_properties();
        self.reconcile_message_references(&message, old_id);
        drop(guard);
        self.emit_by_name::<()>("message-send-updated", &[&message, &old_id]);
    }

    fn reconcile_message_references(&self, message: &model::Message, old_id: i64) {
        if self
            .last_message()
            .is_some_and(|last| last.id() == old_id || last.id() == message.id())
        {
            self.set_last_message(Some(message.clone()));
        }
        if let Some(topics) = self.imp().direct_messages_topics.get() {
            for topic in topics.iter::<model::DirectMessagesChatTopic>().flatten() {
                topic.reconcile_message(message, old_id);
            }
        }
    }

    pub(crate) fn connect_deleted_message<F: Fn(&Self, model::Message) + 'static>(
        &self,
        f: F,
    ) -> glib::SignalHandlerId {
        self.connect_local("deleted-message", true, move |values| {
            let obj = values[0].get().unwrap();
            let message = values[1].get().unwrap();
            f(obj, message);
            None
        })
    }

    /// Returns the `Message` of the specified id, if present in the cache.
    pub(crate) fn message(&self, id: MessageId) -> Option<model::Message> {
        self.imp().messages.borrow().get(&id).cloned()
    }

    pub(crate) fn resolve_message_id(&self, id: MessageId) -> MessageId {
        self.imp()
            .retired_message_ids
            .borrow()
            .get(&id)
            .map(model::Message::id)
            .unwrap_or(id)
    }

    /// Returns the `Message` of the specified id, if present in the cache. Otherwise it
    /// fetches it from the server and then it returns the result.
    pub(crate) async fn fetch_message(
        &self,
        id: MessageId,
    ) -> Result<model::Message, tdlib::types::Error> {
        let id = self.resolve_message_id(id);
        if let Some(message) = self.message(id) {
            return Ok(message);
        }

        let client_id = self.session_().client_().id();
        let result = tdlib::functions::get_message(self.id(), id, client_id).await;

        let tdlib::enums::Message::Message(message) = result?;
        self.session_()
            .resolve_message_senders(std::slice::from_ref(&message))
            .await?;
        Ok(self.cache_message(message))
    }

    pub(crate) fn cache_message(&self, message: tdlib::types::Message) -> model::Message {
        if let Some(retired) = self
            .imp()
            .retired_message_ids
            .borrow()
            .get(&message.id)
            .cloned()
        {
            return retired;
        }
        if let Some(existing) = self.message(message.id) {
            // A request made while sending can finish after the terminal update.
            if matches!(
                message.sending_state,
                Some(tdlib::enums::MessageSendingState::Pending(_))
            ) && !matches!(existing.sending_state(), Some(state) if matches!(state.0, tdlib::enums::MessageSendingState::Pending(_)))
            {
                return existing;
            }
            existing.update_from_td(message);
            return existing;
        }
        let message = model::Message::new(self, message);
        self.imp()
            .messages
            .borrow_mut()
            .insert(message.id(), message.clone());
        message
    }

    pub(crate) async fn get_chat_history(
        &self,
        from_id: MessageId,
        offset: i32,
        limit: i32,
    ) -> Result<Vec<model::Message>, tdlib::types::Error> {
        let client_id = self.session_().client_().id();
        let result =
            tdlib::functions::get_chat_history(self.id(), from_id, offset, limit, false, client_id)
                .await;

        let tdlib::enums::Messages::Messages(data) = result?;

        let loaded_messages: Vec<model::Message> = data
            .messages
            .into_iter()
            .flatten()
            .map(|message| self.cache_message(message))
            .collect();

        Ok(loaded_messages)
    }

    pub(crate) async fn get_direct_messages_topic_history(
        &self,
        topic_id: i64,
        from_id: MessageId,
        offset: i32,
        limit: i32,
    ) -> Result<Vec<model::Message>, tdlib::types::Error> {
        let client_id = self.session_().client_().id();
        let result = tdlib::functions::get_direct_messages_chat_topic_history(
            self.id(),
            topic_id,
            from_id,
            offset,
            limit,
            client_id,
        )
        .await;

        let tdlib::enums::Messages::Messages(data) = result?;
        let loaded_messages = data
            .messages
            .into_iter()
            .flatten()
            .map(|message| self.cache_message(message))
            .collect::<Vec<_>>();

        Ok(loaded_messages)
    }

    pub(crate) fn direct_messages_topics(&self) -> gio::ListStore {
        self.imp().direct_messages_topics.get().unwrap().clone()
    }

    pub(crate) fn direct_messages_topic(
        &self,
        topic_id: i64,
    ) -> Option<model::DirectMessagesChatTopic> {
        self.direct_messages_topics()
            .iter::<model::DirectMessagesChatTopic>()
            .flatten()
            .find(|topic| topic.id() == topic_id)
    }

    pub(crate) async fn load_direct_messages_chat_topics(
        &self,
        limit: i32,
    ) -> Result<(), tdlib::types::Error> {
        tdlib::functions::load_direct_messages_chat_topics(
            self.id(),
            limit,
            self.session_().client_().id(),
        )
        .await
    }

    pub(crate) fn upsert_direct_messages_topic(
        &self,
        topic: tdlib::types::DirectMessagesChatTopic,
    ) {
        let topics = self.direct_messages_topics();
        if let Some(existing) = self.direct_messages_topic(topic.id) {
            existing.update(topic);
        } else {
            topics.append(&model::DirectMessagesChatTopic::new(self, topic));
        }

        let mut ordered = topics
            .iter::<model::DirectMessagesChatTopic>()
            .flatten()
            .collect::<Vec<_>>();
        ordered.sort_by_key(|topic| std::cmp::Reverse(topic.order()));
        topics.splice(0, topics.n_items(), &ordered);
    }

    pub(crate) async fn mark_as_read(&self) -> Result<(), tdlib::types::Error> {
        if let Some(message) = self.last_message() {
            tdlib::functions::view_messages(
                self.id(),
                vec![message.id()],
                None,
                true,
                self.session_().client_().id(),
            )
            .await?;
        }

        tdlib::functions::toggle_chat_is_marked_as_unread(
            self.id(),
            false,
            self.session_().client_().id(),
        )
        .await
    }

    pub(crate) async fn mark_as_unread(&self) -> Result<(), tdlib::types::Error> {
        tdlib::functions::toggle_chat_is_marked_as_unread(
            self.id(),
            true,
            self.session_().client_().id(),
        )
        .await
    }

    pub(crate) fn watch_pinned_message(&self) {
        let imp = self.imp();
        imp.pinned_message_watchers
            .set(imp.pinned_message_watchers.get().saturating_add(1));
        if imp.pinned_message_dirty.get() {
            self.refresh_pinned_message();
        }
    }

    pub(crate) fn unwatch_pinned_message(&self) {
        let imp = self.imp();
        imp.pinned_message_watchers
            .set(imp.pinned_message_watchers.get().saturating_sub(1));
    }

    fn refresh_pinned_message(&self) {
        let imp = self.imp();
        if imp.pinned_message_refresh_in_flight.get() {
            imp.pinned_message_refresh_pending.set(true);
            return;
        }
        imp.pinned_message_refresh_in_flight.set(true);

        let client_id = self.session_().client_().id();
        glib::spawn_future_local(glib::clone!(
            #[weak(rename_to = obj)]
            self,
            async move {
                loop {
                    obj.imp().pinned_message_refresh_pending.set(false);
                    let chat_id = obj.id();
                    match tdlib::functions::get_chat_pinned_message(chat_id, client_id).await {
                        Ok(tdlib::enums::Message::Message(message)) => {
                            obj.imp().pinned_message_dirty.set(false);
                            obj.set_pinned_message_id(message.id);
                        }
                        Err(err) if err.code == 404 => {
                            obj.imp().pinned_message_dirty.set(false);
                            obj.set_pinned_message_id(0);
                        }
                        Err(err) => {
                            log::warn!("Failed to get pinned message for chat {chat_id}: {err:?}");
                        }
                    }

                    if !obj.imp().pinned_message_refresh_pending.get() {
                        break;
                    }
                    if obj.imp().pinned_message_watchers.get() == 0 {
                        obj.imp().pinned_message_dirty.set(true);
                        break;
                    }
                }
                obj.imp().pinned_message_refresh_in_flight.set(false);
            }
        ));
    }

    fn set_pinned_message_id(&self, id: MessageId) {
        if self.pinned_message_id() == id {
            return;
        }
        self.imp().pinned_message_id.set(id);
        self.notify_pinned_message_id();
    }

    /// Searches for messages of the given content type. Results come back from TDLib in
    /// reverse chronological order (newest first).
    async fn search_messages_filtered(
        &self,
        filter: tdlib::enums::SearchMessagesFilter,
    ) -> Result<Vec<model::Message>, tdlib::types::Error> {
        self.search_messages_filtered_from(filter, 0, 0, None).await
    }

    /// Like [`Self::search_messages_filtered`], but anchored around
    /// `from_message_id` with the given offset.
    async fn search_messages_filtered_from(
        &self,
        filter: tdlib::enums::SearchMessagesFilter,
        from_message_id: MessageId,
        offset: i32,
        topic: Option<tdlib::enums::MessageTopic>,
    ) -> Result<Vec<model::Message>, tdlib::types::Error> {
        let client_id = self.session_().client_().id();
        let result = tdlib::functions::search_chat_messages(
            self.id(),
            topic,
            "".to_owned(),
            None,
            from_message_id,
            offset,
            50,
            Some(filter),
            client_id,
        )
        .await;

        let tdlib::enums::FoundChatMessages::FoundChatMessages(data) = result?;

        Ok(data
            .messages
            .into_iter()
            .map(|message| self.cache_message(message))
            .collect())
    }

    pub(crate) async fn search_audio_messages(
        &self,
    ) -> Result<Vec<model::Message>, tdlib::types::Error> {
        self.search_messages_filtered(tdlib::enums::SearchMessagesFilter::Audio)
            .await
    }

    pub(crate) async fn search_voice_note_messages(
        &self,
    ) -> Result<Vec<model::Message>, tdlib::types::Error> {
        self.search_messages_filtered(tdlib::enums::SearchMessagesFilter::VoiceNote)
            .await
    }

    pub(crate) async fn search_audio_in_topic(
        &self,
        topic: Option<tdlib::enums::MessageTopic>,
    ) -> Result<Vec<model::Message>, tdlib::types::Error> {
        if topic.is_none() {
            return self.search_audio_messages().await;
        }
        self.search_messages_filtered_from(tdlib::enums::SearchMessagesFilter::Audio, 0, 0, topic)
            .await
    }

    pub(crate) async fn search_voice_notes_in_topic(
        &self,
        topic: Option<tdlib::enums::MessageTopic>,
    ) -> Result<Vec<model::Message>, tdlib::types::Error> {
        if topic.is_none() {
            return self.search_voice_note_messages().await;
        }
        self.search_messages_filtered_from(
            tdlib::enums::SearchMessagesFilter::VoiceNote,
            0,
            0,
            topic,
        )
        .await
    }

    /// Searches for neighboring media messages for viewer navigation.
    pub(crate) async fn search_media_messages_around(
        &self,
        filter: tdlib::enums::SearchMessagesFilter,
        from_message_id: MessageId,
        topic: Option<tdlib::enums::MessageTopic>,
    ) -> Result<Vec<model::Message>, tdlib::types::Error> {
        self.search_messages_filtered_from(filter, from_message_id, -25, topic)
            .await
    }

    pub(crate) async fn get_pinned_messages(
        &self,
    ) -> Result<Vec<model::Message>, tdlib::types::Error> {
        self.get_pinned_messages_in_topic(None).await
    }

    pub(crate) async fn get_pinned_messages_in_topic(
        &self,
        topic: Option<tdlib::enums::MessageTopic>,
    ) -> Result<Vec<model::Message>, tdlib::types::Error> {
        let client_id = self.session_().client_().id();
        let result = tdlib::functions::search_chat_messages(
            self.id(),
            topic,
            "".to_owned(),
            None,
            0,
            0,
            100,
            Some(tdlib::enums::SearchMessagesFilter::Pinned),
            client_id,
        )
        .await;

        let tdlib::enums::FoundChatMessages::FoundChatMessages(data) = result?;

        Ok(data
            .messages
            .into_iter()
            .map(|message| self.cache_message(message))
            .collect())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::rc::Rc;

    use super::*;

    pub(crate) fn chat() -> Chat {
        let user: model::User = glib::Object::new();
        glib::Object::builder()
            .property("id", 7i64)
            .property("chat-type", ChatType::Private(user))
            .build()
    }

    pub(crate) fn td_message(id: i64) -> tdlib::types::Message {
        tdlib::types::Message {
            id,
            sender_id: tdlib::enums::MessageSender::Chat(tdlib::types::MessageSenderChat {
                chat_id: 7,
            }),
            chat_id: 7,
            sending_state: None,
            scheduling_state: None,
            is_outgoing: true,
            is_pinned: false,
            is_from_offline: false,
            can_be_saved: false,
            has_timestamped_media: false,
            is_channel_post: false,
            is_paid_star_suggested_post: false,
            is_paid_ton_suggested_post: false,
            contains_unread_mention: false,
            date: 1_700_000_000,
            edit_date: 0,
            forward_info: None,
            import_info: None,
            interaction_info: None,
            unread_reactions: vec![],
            fact_check: None,
            suggested_post_info: None,
            reply_to: None,
            topic_id: None,
            self_destruct_type: None,
            self_destruct_in: 0.0,
            auto_delete_in: 0.0,
            via_bot_user_id: 0,
            sender_business_bot_user_id: 0,
            sender_boost_count: 0,
            paid_message_star_count: 0,
            author_signature: String::new(),
            media_album_id: 0,
            effect_id: 0,
            restriction_info: None,
            summary_language_code: String::new(),
            content: tdlib::enums::MessageContent::MessageText(tdlib::types::MessageText {
                text: tdlib::types::FormattedText {
                    text: "hello".into(),
                    entities: vec![],
                },
                link_preview: None,
                link_preview_options: None,
            }),
            reply_markup: None,
        }
    }

    pub(crate) fn pending(id: i64) -> tdlib::types::Message {
        let mut message = td_message(id);
        message.sending_state = Some(tdlib::enums::MessageSendingState::Pending(
            tdlib::types::MessageSendingStatePending { sending_id: 0 },
        ));
        message
    }

    #[test]
    fn sending_success_rekeys_the_original_without_delete_or_insert() {
        let chat = chat();
        let original = chat.cache_message(pending(100));
        assert!(!original.can_reply());
        assert!(original.is_sending());
        chat.set_last_message(Some(original.clone()));
        let interaction = original.interaction_info();
        let changes = Rc::new(RefCell::new(Vec::new()));
        chat.connect_new_message(glib::clone!(
            #[strong]
            changes,
            move |_, _| changes.borrow_mut().push("new")
        ));
        chat.connect_deleted_message(glib::clone!(
            #[strong]
            changes,
            move |_, _| changes.borrow_mut().push("deleted")
        ));
        chat.connect_message_send_updated(glib::clone!(
            #[strong]
            changes,
            move |_, _, _| changes.borrow_mut().push("updated")
        ));
        original.connect_id_notify(glib::clone!(
            #[weak]
            chat,
            move |message| {
                assert_eq!(chat.message(message.id()).as_ref(), Some(message));
                assert!(message.sending_state().is_none());
                assert!(chat.message(100).is_none());
            }
        ));

        chat.handle_update(tdlib::enums::Update::MessageSendSucceeded(
            tdlib::types::UpdateMessageSendSucceeded {
                old_message_id: 100,
                message: td_message(2),
            },
        ));
        assert_eq!(chat.message(2), Some(original.clone()));
        assert_eq!(chat.last_message(), Some(original.clone()));
        assert_eq!(original.interaction_info(), interaction);
        assert_eq!(*changes.borrow(), ["updated"]);
        assert_eq!(chat.cache_message(pending(100)), original);
        assert_eq!(original.id(), 2);
        assert_eq!(chat.resolve_message_id(100), 2);
        assert!(original.sending_state().is_none());
        assert!(original.can_reply());
        assert!(!original.is_sending());
        chat.update_sent_message(100, td_message(2));
        assert_eq!(*changes.borrow(), ["updated", "updated"]);
    }

    #[test]
    fn failure_updates_the_same_object_and_rejects_late_pending_snapshots() {
        let chat = chat();
        let original = chat.cache_message(pending(100));
        let mut failed = td_message(101);
        failed.sending_state = Some(tdlib::enums::MessageSendingState::Failed(
            tdlib::types::MessageSendingStateFailed {
                error: tdlib::types::Error {
                    code: 400,
                    message: "send failed".into(),
                },
                can_retry: true,
                need_another_sender: false,
                need_another_reply_quote: false,
                need_drop_reply: false,
                required_paid_message_star_count: 0,
                retry_after: 0.0,
            },
        ));
        chat.handle_update(tdlib::enums::Update::MessageSendFailed(
            tdlib::types::UpdateMessageSendFailed {
                old_message_id: 100,
                message: failed.clone(),
                error: tdlib::types::Error {
                    code: 400,
                    message: "send failed".into(),
                },
            },
        ));
        assert_eq!(chat.message(101), Some(original.clone()));
        assert!(chat.message(100).is_none());
        assert!(!original.can_reply());
        assert!(!original.is_sending());
        assert_eq!(
            original.sending_state().map(|state| state.0),
            failed.sending_state
        );
        chat.cache_message(pending(100));
        chat.cache_message(pending(101));
        assert_eq!(
            original.sending_state().map(|state| state.0),
            failed.sending_state
        );
    }

    #[test]
    fn unchanged_failure_id_and_real_deletion_keep_their_semantics() {
        let chat = chat();
        let original = chat.cache_message(pending(100));
        let mut failed = td_message(100);
        failed.sending_state = Some(tdlib::enums::MessageSendingState::Failed(
            tdlib::types::MessageSendingStateFailed {
                error: tdlib::types::Error {
                    code: 400,
                    message: "send failed".into(),
                },
                can_retry: false,
                need_another_sender: false,
                need_another_reply_quote: false,
                need_drop_reply: false,
                required_paid_message_star_count: 0,
                retry_after: 0.0,
            },
        ));
        chat.update_sent_message(100, failed);
        assert_eq!(chat.message(100), Some(original.clone()));
        chat.cache_message(pending(100));
        assert!(matches!(
            original.sending_state().unwrap().0,
            tdlib::enums::MessageSendingState::Failed(_)
        ));
        let deleted = Rc::new(Cell::new(0));
        chat.connect_deleted_message(glib::clone!(
            #[strong]
            deleted,
            move |_, _| deleted.set(deleted.get() + 1)
        ));
        chat.handle_update(tdlib::enums::Update::DeleteMessages(
            tdlib::types::UpdateDeleteMessages {
                chat_id: 7,
                message_ids: vec![100],
                is_permanent: true,
                from_cache: false,
            },
        ));
        assert!(chat.message(100).is_none());
        assert_eq!(deleted.get(), 1);
    }

    #[test]
    fn original_wins_when_final_id_was_fetched_first() {
        let chat = chat();
        let original = chat.cache_message(pending(100));
        let fetched = chat.cache_message(td_message(2));
        chat.set_last_message(Some(fetched.clone()));
        assert_ne!(original, fetched);
        chat.update_sent_message(100, td_message(2));
        assert_eq!(chat.message(2), Some(original.clone()));
        assert_eq!(chat.last_message(), Some(original));
    }

    #[test]
    fn read_inbox_update_tracks_last_read_id_and_unread_count() {
        let chat = chat();
        chat.handle_update(tdlib::enums::Update::ChatReadInbox(
            tdlib::types::UpdateChatReadInbox {
                chat_id: 7,
                last_read_inbox_message_id: 500,
                unread_count: 42,
            },
        ));
        assert_eq!(chat.last_read_inbox_message_id(), 500);
        assert_eq!(chat.unread_count(), 42);
    }

    #[test]
    fn missing_original_announces_only_a_newly_cached_message() {
        let chat = chat();
        let count = Rc::new(Cell::new(0));
        chat.connect_new_message(glib::clone!(
            #[strong]
            count,
            move |_, _| count.set(count.get() + 1)
        ));
        chat.update_sent_message(100, td_message(2));
        let message = chat.message(2).unwrap();
        chat.update_sent_message(100, td_message(2));
        assert_eq!(chat.message(2), Some(message));
        assert_eq!(count.get(), 1);
    }
}
