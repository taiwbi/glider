use std::cell::OnceCell;
use std::cell::RefCell;
use std::collections::hash_map::Entry;
use std::collections::HashMap;
use std::collections::HashSet;
use std::time::Duration;

use glib::clone;
use glib::prelude::*;
use glib::subclass::prelude::*;
use glib::Properties;
use gtk::glib;

use crate::model;
use crate::types::ChatId;
use crate::types::SecretChatId;
use crate::types::UserId;
use crate::utils;

mod imp {
    use super::*;

    #[derive(Debug, Properties, Default)]
    #[properties(wrapper_type = super::ClientStateSession)]
    pub(crate) struct ClientStateSession {
        pub(super) chats: RefCell<HashMap<i64, model::Chat>>,
        pub(super) message_threads: RefCell<HashMap<(i64, i64), model::MessageThread>>,
        pub(super) users: RefCell<HashMap<i64, model::User>>,
        pub(super) basic_groups: RefCell<HashMap<i64, model::BasicGroup>>,
        pub(super) supergroups: RefCell<HashMap<i64, model::Supergroup>>,
        pub(super) secret_chats: RefCell<HashMap<i32, model::SecretChat>>,
        pub(super) file_transfers: RefCell<HashMap<i32, glib::WeakRef<model::FileTransfer>>>,
        pub(super) active_file_transfers: RefCell<HashMap<i32, model::FileTransfer>>,
        pub(super) automatic_downloads: RefCell<HashSet<i32>>,
        pub(super) notification_group_chats: RefCell<HashMap<i32, ChatId>>,

        #[property(get, set, construct_only)]
        pub(super) client: glib::WeakRef<model::Client>,
        #[property(get)]
        pub(super) me: glib::WeakRef<model::User>,
        #[property(get = Self::main_chat_list)]
        pub(super) main_chat_list: OnceCell<model::ChatList>,
        #[property(get = Self::archive_chat_list)]
        pub(super) archive_chat_list: OnceCell<model::ChatList>,
        #[property(get = Self::chat_folder_list)]
        pub(super) chat_folder_list: OnceCell<model::ChatFolderList>,
        #[property(get)]
        pub(super) private_chats_notification_settings:
            RefCell<model::BoxedScopeNotificationSettings>,
        #[property(get)]
        pub(super) group_chats_notification_settings:
            RefCell<model::BoxedScopeNotificationSettings>,
        #[property(get)]
        pub(super) channel_chats_notification_settings:
            RefCell<model::BoxedScopeNotificationSettings>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for ClientStateSession {
        const NAME: &'static str = "ClientStateSession";
        type Type = super::ClientStateSession;
    }

    impl ObjectImpl for ClientStateSession {
        fn properties() -> &'static [glib::ParamSpec] {
            Self::derived_properties()
        }

        fn set_property(&self, id: usize, value: &glib::Value, pspec: &glib::ParamSpec) {
            self.derived_set_property(id, value, pspec)
        }

        fn property(&self, id: usize, pspec: &glib::ParamSpec) -> glib::Value {
            self.derived_property(id, pspec)
        }

        fn constructed(&self) {
            self.parent_constructed();

            self.obj().fetch_chats();
        }
    }

    impl ClientStateSession {
        /// Returns the main chat list.
        pub(crate) fn main_chat_list(&self) -> model::ChatList {
            self.main_chat_list
                .get_or_init(|| model::ChatList::new(&self.obj(), tdlib::enums::ChatList::Main))
                .to_owned()
        }

        /// Returns the list of archived chats.
        pub(crate) fn archive_chat_list(&self) -> model::ChatList {
            self.archive_chat_list
                .get_or_init(|| model::ChatList::new(&self.obj(), tdlib::enums::ChatList::Archive))
                .to_owned()
        }

        pub(crate) fn chat_folder_list(&self) -> model::ChatFolderList {
            self.chat_folder_list
                .get_or_init(|| model::ChatFolderList::from(&*self.obj()))
                .to_owned()
        }
    }
}

glib::wrapper! {
    pub(crate) struct ClientStateSession(ObjectSubclass<imp::ClientStateSession>);
}

impl ClientStateSession {
    pub(crate) fn new(client: &model::Client, me: tdlib::types::User) -> Self {
        let obj: Self = glib::Object::builder().property("client", client).build();
        obj.imp().me.set(Some(&obj.upsert_user(me)));
        obj
    }

    pub(crate) fn client_(&self) -> model::Client {
        self.client().unwrap()
    }

    pub(crate) fn me_(&self) -> model::User {
        self.me().unwrap()
    }

    pub(crate) async fn resolve_chat(&self, id: i64) -> Result<model::Chat, tdlib::types::Error> {
        if let Some(chat) = self.try_chat(id) {
            return Ok(chat);
        }
        tdlib::functions::get_chat(id, self.client_().id()).await?;
        // Function responses can overtake NewChat on the main context.
        for _ in 0..20 {
            if let Some(chat) = self.try_chat(id) {
                return Ok(chat);
            }
            glib::timeout_future(Duration::from_millis(25)).await;
        }
        Err(tdlib::types::Error {
            code: 404,
            message: "Chat is unavailable".into(),
        })
    }

    pub(crate) async fn resolve_message_senders(
        &self,
        messages: &[tdlib::types::Message],
    ) -> Result<(), tdlib::types::Error> {
        for message in messages {
            if let tdlib::enums::MessageSender::Chat(sender) = &message.sender_id {
                self.resolve_chat(sender.chat_id).await?;
            }
        }
        Ok(())
    }

    pub(crate) fn message_thread(&self, source: &model::Message) -> Option<model::MessageThread> {
        self.imp()
            .message_threads
            .borrow()
            .get(&(source.chat_().id(), source.id()))
            .cloned()
    }

    pub(crate) fn cache_message_thread(&self, thread: &model::MessageThread) {
        let source = thread.source();
        self.imp()
            .message_threads
            .borrow_mut()
            .insert((source.chat_().id(), source.id()), thread.clone());
    }

    /// Returns the `model::Chat` of the specified id, if present.
    pub(crate) fn try_chat(&self, id: ChatId) -> Option<model::Chat> {
        self.imp().chats.borrow().get(&id).cloned()
    }

    /// Returns the `model::Chat` of the specified id. Panics if the chat is not present.
    ///
    /// Note that TDLib guarantees that types are always returned before their ids,
    /// so if you use an id returned by TDLib, it should be expected that the
    /// relative `model::Chat` exists in the list.
    pub(crate) fn chat(&self, id: ChatId) -> model::Chat {
        self.try_chat(id)
            .expect("Failed to get expected model::Chat")
    }

    pub(crate) fn upsert_chat(&self, td_chat: tdlib::types::Chat) -> model::Chat {
        if let Some(chat) = self.try_chat(td_chat.id) {
            return chat;
        }

        let chat = model::Chat::new(self, td_chat);
        self.imp()
            .chats
            .borrow_mut()
            .insert(chat.id(), chat.clone());
        chat
    }

    pub(crate) fn upsert_user(&self, td_user: tdlib::types::User) -> model::User {
        let mut users = self.imp().users.borrow_mut();

        match users.entry(td_user.id) {
            Entry::Occupied(entry) => {
                let user = entry.get();
                user.update(td_user);
                user.to_owned()
            }
            Entry::Vacant(entry) => {
                let user = model::User::new(self, td_user);
                entry.insert(user.clone());
                user
            }
        }
    }

    /// Returns the `model::User` of the specified id.
    /// Returns a placeholder if the user data hasn't arrived yet and fetches it asynchronously.
    pub(crate) fn user(&self, user_id: UserId) -> model::User {
        if let Some(user) = self.imp().users.borrow().get(&user_id) {
            return user.clone();
        }

        let user = model::User::placeholder(self, user_id);
        self.imp().users.borrow_mut().insert(user_id, user.clone());

        let client_id = self.client_().id();
        utils::spawn(clone!(
            #[weak(rename_to = obj)]
            self,
            async move {
                match tdlib::functions::get_user(user_id, client_id).await {
                    Ok(tdlib::enums::User::User(td_user)) => {
                        obj.upsert_user(td_user);
                    }
                    Err(e) => log::warn!("Failed to fetch user {user_id}: {e:?}"),
                }
            }
        ));

        user
    }

    /// Returns the `model::BasicGroup` of the specified id. Panics if the basic group is not present.
    ///
    /// Note that TDLib guarantees that types are always returned before their ids,
    /// so if you use an id returned by TDLib, it should be expected that the
    /// relative `model::BasicGroup` exists in the list.
    pub(crate) fn basic_group(&self, basic_group_id: i64) -> model::BasicGroup {
        self.imp()
            .basic_groups
            .borrow()
            .get(&basic_group_id)
            .expect("Failed to get expected model::BasicGroup")
            .clone()
    }

    /// Returns the `model::Supergroup` of the specified id. Panics if the supergroup is not present.
    ///
    /// Note that TDLib guarantees that types are always returned before their ids,
    /// so if you use an id returned by TDLib, it should be expected that the
    /// relative `model::Supergroup` exists in the list.
    pub(crate) fn supergroup(&self, supergroup_id: i64) -> model::Supergroup {
        self.imp()
            .supergroups
            .borrow()
            .get(&supergroup_id)
            .expect("Failed to get expected model::Supergroup")
            .clone()
    }

    /// Returns the `model::SecretChat` of the specified id. Panics if the secret chat is not present.
    ///
    /// Note that TDLib guarantees that types are always returned before their ids,
    /// so if you use an id returned by TDLib, it should be expected that the
    /// relative `model::SecretChat` exists in the list.
    pub(crate) fn secret_chat(&self, id: SecretChatId) -> model::SecretChat {
        self.imp()
            .secret_chats
            .borrow()
            .get(&id)
            .expect("Failed to get expected model::SecretChat")
            .clone()
    }

    pub(crate) fn fetch_chats(&self) {
        utils::spawn(clone!(
            #[weak(rename_to = obj)]
            self,
            async move {
                // Load only the initial page of the main chat list so startup
                // doesn't fire an unbounded burst of loadChats requests.
                let _ = obj
                    .main_chat_list()
                    .load_more(model::ChatList::INITIAL_LOAD_LIMIT)
                    .await;

                // Probe the archive list with a single chat to decide whether
                // to show the Archive header button without eagerly loading
                // every archived chat.
                let archive = obj.archive_chat_list();
                if archive.len() == 0 && !archive.is_fully_loaded() {
                    let _ = archive.load_more(1).await;
                }
            }
        ));
    }

    /// Fetches the contacts of the user.
    pub(crate) async fn fetch_contacts(&self) -> Result<Vec<model::User>, tdlib::types::Error> {
        let result = tdlib::functions::get_contacts(self.client_().id()).await;

        result.map(|data| {
            let tdlib::enums::Users::Users(users) = data;
            users.user_ids.into_iter().map(|id| self.user(id)).collect()
        })
    }

    fn set_private_chats_notification_settings(
        &self,
        settings: model::BoxedScopeNotificationSettings,
    ) {
        if self.private_chats_notification_settings() == settings {
            return;
        }
        self.imp()
            .private_chats_notification_settings
            .replace(settings);
        self.notify_private_chats_notification_settings();
    }

    fn set_group_chats_notification_settings(
        &self,
        settings: model::BoxedScopeNotificationSettings,
    ) {
        if self.group_chats_notification_settings() == settings {
            return;
        }
        self.imp()
            .group_chats_notification_settings
            .replace(settings);
        self.notify_group_chats_notification_settings();
    }

    fn set_channel_chats_notification_settings(
        &self,
        settings: model::BoxedScopeNotificationSettings,
    ) {
        if self.channel_chats_notification_settings() == settings {
            return;
        }
        self.imp()
            .channel_chats_notification_settings
            .replace(settings);
        self.notify_channel_chats_notification_settings();
    }

    pub(crate) fn file_transfer(&self, file: &tdlib::types::File) -> model::FileTransfer {
        let existing = self
            .imp()
            .file_transfers
            .borrow()
            .get(&file.id)
            .and_then(|t| t.upgrade());
        if let Some(transfer) = existing {
            transfer.refresh();
            return transfer;
        }
        let transfer = model::FileTransfer::new(self, file);
        let mut transfers = self.imp().file_transfers.borrow_mut();
        transfers.retain(|_, transfer| transfer.upgrade().is_some());
        transfers.insert(file.id, transfer.downgrade());
        transfer
    }

    pub(crate) fn retain_file_transfer(&self, transfer: &model::FileTransfer, active: bool) {
        let mut transfers = self.imp().active_file_transfers.borrow_mut();
        if active {
            transfers.insert(transfer.file_id(), transfer.clone());
        } else {
            transfers.remove(&transfer.file_id());
            if transfer.state() == model::FileTransferState::Downloaded {
                self.imp()
                    .automatic_downloads
                    .borrow_mut()
                    .remove(&transfer.file_id());
            }
        }
    }

    // Keep attempts and cancellations across row recycling, including failed downloads.
    pub(crate) fn claim_automatic_download(&self, file_id: i32) -> bool {
        self.imp().automatic_downloads.borrow_mut().insert(file_id)
    }

    /// Downloads a file of the specified id. This will only return when the file
    /// downloading has completed or has failed.
    pub(crate) async fn download_file(
        &self,
        file_id: i32,
    ) -> Result<tdlib::types::File, tdlib::types::Error> {
        let client_id = self.client_().id();
        let result = tdlib::functions::download_file(file_id, 5, 0, 0, true, client_id).await;

        match result {
            Ok(tdlib::enums::File::File(file)) => {
                self.handle_file_update(file.clone());
                Ok(file)
            }
            Err(error) => {
                let transfer = self
                    .imp()
                    .file_transfers
                    .borrow()
                    .get(&file_id)
                    .and_then(|t| t.upgrade());
                if let Some(transfer) = transfer {
                    if !matches!(
                        transfer.state(),
                        model::FileTransferState::Downloaded | model::FileTransferState::Cancelling
                    ) {
                        transfer.fail(&error.message);
                    }
                }
                Err(error)
            }
        }
    }

    fn handle_chat_position_update(
        &self,
        chat: &model::Chat,
        position: &tdlib::types::ChatPosition,
    ) {
        use tdlib::enums::ChatList::*;

        match &position.list {
            Main => {
                self.main_chat_list().update_chat_position(chat, position);
            }
            Archive => {
                self.archive_chat_list()
                    .update_chat_position(chat, position);
            }
            Folder(data) => {
                self.chat_folder_list()
                    .get_or_create(data.chat_folder_id)
                    .update_chat_position(chat, position);
            }
        }
    }

    fn handle_file_update(&self, file: tdlib::types::File) {
        let transfer = self
            .imp()
            .file_transfers
            .borrow()
            .get(&file.id)
            .and_then(|t| t.upgrade());
        if let Some(transfer) = transfer {
            transfer.update(&file);
        }
    }

    pub(crate) fn handle_update(&self, update: tdlib::enums::Update) {
        use tdlib::enums::Update::*;

        match update {
            NewChat(data) => {
                // No need to update the chat positions here, tdlib sends
                // the correct chat positions in other updates later
                self.upsert_chat(data.chat);
            }
            ChatTitle(ref data) => self.chat(data.chat_id).handle_update(update),
            ChatPhoto(ref data) => self.chat(data.chat_id).handle_update(update),
            ChatPermissions(ref data) => self.chat(data.chat_id).handle_update(update),
            ChatReplyMarkup(ref data) => self.chat(data.chat_id).handle_update(update),
            ChatLastMessage(ref data) => {
                let chat = self.chat(data.chat_id);
                for position in &data.positions {
                    self.handle_chat_position_update(&chat, position);
                }
                chat.handle_update(update);
            }
            ChatPosition(ref data) => {
                self.handle_chat_position_update(&self.chat(data.chat_id), &data.position)
            }
            ChatReadInbox(ref data) => self.chat(data.chat_id).handle_update(update),
            ChatReadOutbox(ref data) => self.chat(data.chat_id).handle_update(update),
            ChatDraftMessage(ref data) => {
                let chat = self.chat(data.chat_id);
                for position in &data.positions {
                    self.handle_chat_position_update(&chat, position);
                }
                chat.handle_update(update);
            }
            ChatFolders(_) => self.chat_folder_list().handle_update(update),
            ChatNotificationSettings(ref data) => self.chat(data.chat_id).handle_update(update),
            ChatUnreadMentionCount(ref data) => self.chat(data.chat_id).handle_update(update),
            ChatBlockList(ref data) => self.chat(data.chat_id).handle_update(update),
            ChatIsMarkedAsUnread(ref data) => self.chat(data.chat_id).handle_update(update),
            MessageIsPinned(ref data) => self.chat(data.chat_id).handle_update(update),
            DeleteMessages(ref data) => self.chat(data.chat_id).handle_update(update),
            ChatAction(ref data) => self.chat(data.chat_id).handle_update(update),
            MessageContent(ref data) => self.chat(data.chat_id).handle_update(update),
            MessageInteractionInfo(ref data) => self.chat(data.chat_id).handle_update(update),
            MessageEdited(ref data) => self.chat(data.chat_id).handle_update(update),
            MessageMentionRead(ref data) => self.chat(data.chat_id).handle_update(update),
            MessageSendFailed(ref data) => self.chat(data.message.chat_id).handle_update(update),
            MessageSendSucceeded(ref data) => self.chat(data.message.chat_id).handle_update(update),
            NewMessage(ref data) => self.chat(data.message.chat_id).handle_update(update),
            ForumTopicInfo(ref data) => {
                let chat = self.chat(data.info.chat_id);
                chat.forum_topics().handle_update(&update);
            }
            ForumTopic(ref data) => {
                let chat = self.chat(data.chat_id);
                chat.forum_topics().handle_update(&update);
            }
            DirectMessagesChatTopic(ref data) => self
                .chat(data.topic.chat_id)
                .upsert_direct_messages_topic(data.topic.clone()),
            BasicGroup(data) => {
                let mut basic_groups = self.imp().basic_groups.borrow_mut();
                match basic_groups.entry(data.basic_group.id) {
                    Entry::Occupied(entry) => entry.get().update(data.basic_group),
                    Entry::Vacant(entry) => {
                        entry.insert(model::BasicGroup::from(data.basic_group));
                    }
                }
            }
            File(update) => {
                self.handle_file_update(update.file);
            }
            ActiveNotifications(update) => {
                let client_id = self.client_().id();
                for group in update.groups {
                    let Some(max_notification_id) = group.notifications.iter().map(|n| n.id).max()
                    else {
                        continue;
                    };
                    let group_id = group.id;
                    utils::spawn(async move {
                        if let Err(e) = tdlib::functions::remove_notification_group(
                            group_id,
                            max_notification_id,
                            client_id,
                        )
                        .await
                        {
                            log::warn!(
                                "Failed to remove stale notification group {group_id}: {e:?}"
                            );
                        }
                    });
                }
            }
            NotificationGroup(group) => {
                {
                    let mut group_chats = self.imp().notification_group_chats.borrow_mut();
                    if group.total_count == 0 {
                        group_chats.remove(&group.notification_group_id);
                    } else {
                        group_chats.insert(group.notification_group_id, group.chat_id);
                    }
                }
                self.client_()
                    .client_manager_()
                    .emit_update_notification_group(group, self);
            }
            Notification(update) => {
                let chat_id = self
                    .imp()
                    .notification_group_chats
                    .borrow()
                    .get(&update.notification_group_id)
                    .copied();
                if let Some(chat_id) = chat_id {
                    self.client_().client_manager_().emit_update_notification(
                        chat_id,
                        update.notification,
                        self,
                    );
                } else {
                    log::warn!(
                        "Skipping notification update {} for unknown group {}",
                        update.notification.id,
                        update.notification_group_id
                    );
                }
            }
            ScopeNotificationSettings(update) => {
                use tdlib::enums::NotificationSettingsScope::*;

                let settings = model::BoxedScopeNotificationSettings(update.notification_settings);
                match update.scope {
                    PrivateChats => {
                        self.set_private_chats_notification_settings(settings);
                    }
                    GroupChats => {
                        self.set_group_chats_notification_settings(settings);
                    }
                    ChannelChats => {
                        self.set_channel_chats_notification_settings(settings);
                    }
                }
            }
            SecretChat(data) => {
                let mut secret_chats = self.imp().secret_chats.borrow_mut();
                match secret_chats.entry(data.secret_chat.id) {
                    Entry::Occupied(entry) => entry.get().update(data.secret_chat),
                    Entry::Vacant(entry) => {
                        entry.insert(model::SecretChat::new(
                            self.user(data.secret_chat.user_id),
                            data.secret_chat,
                        ));
                    }
                }
            }
            Supergroup(data) => {
                let mut supergroups = self.imp().supergroups.borrow_mut();
                match supergroups.entry(data.supergroup.id) {
                    Entry::Occupied(entry) => entry.get().update(data.supergroup),
                    Entry::Vacant(entry) => {
                        entry.insert(model::Supergroup::from(data.supergroup));
                    }
                }
            }
            UnreadChatCount(data) => {
                use tdlib::enums::ChatList::*;

                match data.chat_list {
                    Main => {
                        self.main_chat_list()
                            .set_unread_chat_count(data.unread_count);
                    }
                    Archive => {
                        self.archive_chat_list()
                            .set_unread_chat_count(data.unread_count);
                    }
                    Folder(data_) => {
                        self.chat_folder_list()
                            .get_or_create(data_.chat_folder_id)
                            .set_unread_chat_count(data.unread_count);
                    }
                }
            }
            UnreadMessageCount(data) => {
                use tdlib::enums::ChatList::*;

                match data.chat_list {
                    Main => {
                        self.main_chat_list()
                            .set_unread_message_count(data.unread_count);
                    }
                    Archive => {
                        self.archive_chat_list()
                            .set_unread_message_count(data.unread_count);
                    }
                    Folder(data_) => {
                        self.chat_folder_list()
                            .get_or_create(data_.chat_folder_id)
                            .set_unread_message_count(data.unread_count);
                    }
                }
            }
            User(data) => {
                self.upsert_user(data.user);
            }
            UserStatus(data) => {
                self.user(data.user_id).update_status(data.status);
            }
            _ => {}
        }
    }
}
