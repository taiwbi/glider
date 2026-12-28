mod add_to_folder_dialog;
mod contacts_window;
mod content;
mod preferences_window;
mod profile_preferences_page;
mod row;
mod sidebar;
mod switcher;

use std::cell::Cell;
use std::cell::RefCell;
use std::sync::OnceLock;
use std::time::Duration;

use adw::subclass::prelude::*;
use glib::clone;
use gtk::gdk;
use gtk::glib;
use gtk::prelude::*;
use gtk::CompositeTemplate;

pub(crate) use self::add_to_folder_dialog::AddToFolderDialog;
pub(crate) use self::add_to_folder_dialog::Row as AddToFolderRow;
pub(crate) use self::contacts_window::ContactsWindow;
pub(crate) use self::contacts_window::Row as ContactRow;
pub(crate) use self::content::AlbumCell;
pub(crate) use self::content::AlbumFileRow;
pub(crate) use self::content::AlbumMosaic;
pub(crate) use self::content::AudioPlayer;
pub(crate) use self::content::Background;
pub(crate) use self::content::ChatActionBar;
pub(crate) use self::content::ChatHistory;
pub(crate) use self::content::ChatHistoryRow;
pub(crate) use self::content::ChatInfoWindow;
pub(crate) use self::content::Content;
pub(crate) use self::content::DirectMessagesInboxWindow;
pub(crate) use self::content::EventRow;
pub(crate) use self::content::ForwardWindow;
pub(crate) use self::content::InlineKeyboard;
pub(crate) use self::content::MediaPicture;
pub(crate) use self::content::MessageAllReactionsMenu;
pub(crate) use self::content::MessageAudio;
pub(crate) use self::content::MessageBase;
pub(crate) use self::content::MessageBaseExt;
pub(crate) use self::content::MessageBaseImpl;
pub(crate) use self::content::MessageBubble;
pub(crate) use self::content::MessageComments;
pub(crate) use self::content::MessageDocument;
pub(crate) use self::content::MessageIndicators;
pub(crate) use self::content::MessageLabel;
pub(crate) use self::content::MessageLocation;
pub(crate) use self::content::MessageMediaGroup;
pub(crate) use self::content::MessagePhoto;
pub(crate) use self::content::MessagePoll;
pub(crate) use self::content::MessageReactionPill;
pub(crate) use self::content::MessageReactions;
pub(crate) use self::content::MessageReactionsMenu;
pub(crate) use self::content::MessageReply;
pub(crate) use self::content::MessageRow;
pub(crate) use self::content::MessageSticker;
pub(crate) use self::content::MessageText;
pub(crate) use self::content::MessageVenue;
pub(crate) use self::content::MessageVideo;
pub(crate) use self::content::MessageVoiceNote;
pub(crate) use self::content::PinnedMessagesWindow;
pub(crate) use self::content::PollResultsDialog;
pub(crate) use self::content::SendMediaWindow;
pub(crate) use self::content::VoiceNoteWaveform;
pub(crate) use self::preferences_window::PreferencesWindow;
pub(crate) use self::profile_preferences_page::ProfilePhotoViewer;
pub(crate) use self::profile_preferences_page::ProfilePreferencesPage;
pub(crate) use self::row::Row;
pub(crate) use self::sidebar::Avatar as SidebarAvatar;
pub(crate) use self::sidebar::ChatFolderBar as SidebarChatFolderBar;
pub(crate) use self::sidebar::ChatFolderIcon as SidebarChatFolderIcon;
pub(crate) use self::sidebar::ChatFolderRow as SidebarChatFolderRow;
pub(crate) use self::sidebar::ChatFolderSelection as SidebarChatFolderSelection;
pub(crate) use self::sidebar::ChatList as SidebarChatList;
pub(crate) use self::sidebar::ForumTopicRow;
pub(crate) use self::sidebar::ForumTopics;
pub(crate) use self::sidebar::MiniThumbnail as SidebarMiniThumbnail;
pub(crate) use self::sidebar::Row as SidebarRow;
pub(crate) use self::sidebar::Search as SidebarSearch;
pub(crate) use self::sidebar::SearchItemRow as SidebarSearchItemRow;
pub(crate) use self::sidebar::SearchRow as SidebarSearchRow;
pub(crate) use self::sidebar::SearchSection as SidebarSearchSection;
pub(crate) use self::sidebar::SearchSectionRow as SidebarSearchSectionRow;
pub(crate) use self::sidebar::SearchSectionType as SidebarSearchSectionType;
pub(crate) use self::sidebar::Selection as SidebarSelection;
pub(crate) use self::sidebar::Sidebar;
pub(crate) use self::switcher::Switcher;
use crate::model;
use crate::types::ChatId;
use crate::ui;
use crate::utils;

mod imp {
    use super::*;

    #[derive(Debug, Default, CompositeTemplate)]
    #[template(resource = "/app/drey/paper-plane/ui/session/mod.ui")]
    pub(crate) struct Session {
        pub(super) model: glib::WeakRef<model::ClientStateSession>,
        pub(super) navigation_generation: Cell<u64>,
        pub(super) forum_list: RefCell<Option<model::ForumTopicList>>,
        pub(super) forum_list_handler: RefCell<Option<glib::SignalHandlerId>>,
        pub(super) forum_load_handler: RefCell<Option<glib::SignalHandlerId>>,
        pub(super) forum_first_pending: Cell<bool>,
        pub(super) forum_pending_push: Cell<bool>,
        pub(super) forum_pending_generation: Cell<u64>,
        #[template_child]
        pub(super) split_view: TemplateChild<adw::NavigationSplitView>,
        #[template_child]
        pub(super) sidebar: TemplateChild<ui::Sidebar>,
        #[template_child]
        pub(super) content: TemplateChild<ui::Content>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Session {
        const NAME: &'static str = "Session";
        type Type = super::Session;
        type ParentType = adw::Bin;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();

            klass.install_action("session.show-preferences", None, move |widget, _, _| {
                widget.show_preferences_page(None);
            });
            klass.install_action("session.show-proxy", None, move |widget, _, _| {
                if let Some(session) = widget.model() {
                    ui::ProxyDialog::show(widget, &session.client_());
                }
            });
            klass.install_action("session.show-contacts", None, move |widget, _, _| {
                let parent = widget.root().and_then(|r| r.downcast().ok());
                let contacts = ui::ContactsWindow::new(parent.as_ref(), widget.clone());

                contacts.connect_contact_activated(clone!(
                    #[weak]
                    widget,
                    move |_, user_id| {
                        widget.push_chat_by_id(user_id, None);
                    }
                ));

                contacts.present();
            });

            klass.add_binding_action(
                gdk::Key::F,
                gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::SHIFT_MASK,
                "session.begin-chats-search",
            );
            klass.install_action("session.begin-chats-search", None, |widget, _, _| {
                widget.begin_chats_search();
            });

            klass.add_binding_action(
                gdk::Key::v,
                gdk::ModifierType::CONTROL_MASK,
                "session.paste",
            );
            klass.install_action("session.paste", None, move |widget, _, _| {
                widget.handle_paste_action();
            });

            klass.install_action(
                "session.show-message",
                Some(glib::VariantTy::new("(xx)").unwrap()),
                move |widget, _, variant| {
                    let (chat_id, message_id) =
                        variant.and_then(|v| v.get::<(ChatId, i64)>()).unwrap();
                    widget.show_message(chat_id, message_id);
                },
            );
            // Rich text links resolve usernames/channels through TDLib, then
            // delegate the actual navigation to the existing Session path.
            klass.install_action(
                "session.show-chat",
                Some(glib::VariantTy::new("x").unwrap()),
                move |widget, _, variant| {
                    let chat_id = variant.and_then(|v| v.get::<ChatId>()).unwrap();
                    widget.push_chat_by_id(chat_id, None);
                },
            );

            klass.add_binding_action(
                gdk::Key::Escape,
                gdk::ModifierType::empty(),
                "session.go-back",
            );
            klass.install_action("session.go-back", None, move |widget, _, _| {
                widget.go_back();
            });
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for Session {
        fn constructed(&self) {
            self.parent_constructed();
        }

        fn dispose(&self) {
            if let Some(list) = self.forum_list.take() {
                if let Some(handler) = self.forum_list_handler.take() {
                    list.topics().disconnect(handler);
                }
                if let Some(handler) = self.forum_load_handler.take() {
                    list.disconnect(handler);
                }
            }
        }

        fn properties() -> &'static [glib::ParamSpec] {
            static PROPERTIES: OnceLock<Vec<glib::ParamSpec>> = OnceLock::new();
            PROPERTIES.get_or_init(|| {
                vec![
                    glib::ParamSpecObject::builder::<model::ClientStateSession>("model")
                        .construct_only()
                        .build(),
                ]
            })
        }

        fn set_property(&self, _id: usize, value: &glib::Value, pspec: &glib::ParamSpec) {
            match pspec.name() {
                "model" => self.model.set(value.get().unwrap()),
                _ => unimplemented!(),
            }
        }

        fn property(&self, _id: usize, pspec: &glib::ParamSpec) -> glib::Value {
            match pspec.name() {
                "model" => self.obj().model().to_value(),
                _ => unimplemented!(),
            }
        }
    }

    impl WidgetImpl for Session {}
    impl BinImpl for Session {}
}

glib::wrapper! {
    pub(crate) struct Session(ObjectSubclass<imp::Session>)
        @extends gtk::Widget, adw::Bin,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl From<&model::ClientStateSession> for Session {
    fn from(model: &model::ClientStateSession) -> Self {
        glib::Object::builder().property("model", model).build()
    }
}

impl Session {
    pub(crate) fn activate_chat(&self, chat: &model::Chat) {
        self.cancel_pending_forum();
        self.imp().sidebar.close_search_page();
        self.imp().content.set_chat(Some(chat));
        self.imp().content.show_selected_chat();
        self.imp().sidebar.set_selected_chat(Some(chat));
        if chat.is_forum() {
            self.open_forum(chat, None, false);
        } else {
            self.imp().sidebar.close_forum();
            self.imp().split_view.set_show_content(true);
            if let Some(history) = self.imp().content.top_chat_history() {
                history.focus_entry();
            }
        }
    }

    pub(crate) fn open_forum(&self, chat: &model::Chat, message_id: Option<i64>, push: bool) {
        let imp = self.imp();
        imp.sidebar.show_forum(chat);
        imp.navigation_generation
            .set(imp.navigation_generation.get().wrapping_add(1));
        let generation = imp.navigation_generation.get();
        imp.forum_first_pending.set(message_id.is_none());
        imp.forum_pending_push.set(push);
        imp.forum_pending_generation.set(generation);
        let list = chat.forum_topics();
        self.watch_forum_list(&list);
        let chat = chat.clone();
        utils::spawn(clone!(
            #[weak(rename_to = obj)]
            self,
            async move {
                let result = if let Some(message_id) = message_id {
                    match chat.fetch_message(message_id).await {
                        Ok(message) => {
                            match message.topic_id().and_then(|topic| topic.forum_topic_id()) {
                                Some(id) => list.fetch(id).await.map(Some),
                                None => Err(tdlib::types::Error {
                                    code: 404,
                                    message: gettextrs::gettext(
                                        "This message is not in a forum topic.",
                                    ),
                                }),
                            }
                        }
                        Err(error) => Err(error),
                    }
                } else {
                    list.load(true).await;
                    if list.error().is_empty() {
                        Ok(list.topics().item(0).and_downcast::<model::ForumTopic>())
                    } else {
                        Err(tdlib::types::Error {
                            code: 500,
                            message: list.error(),
                        })
                    }
                };
                if obj.imp().navigation_generation.get() != generation {
                    return;
                }
                match result {
                    Ok(Some(topic)) => {
                        obj.show_loaded_forum_topic(&topic, message_id, push);
                    }
                    Ok(None) => {
                        if !push {
                            obj.imp()
                                .content
                                .show_forum_status(&gettextrs::gettext("No Topics"), "");
                        }
                    }
                    Err(error) => {
                        if !push {
                            obj.imp().content.show_forum_status(
                                &gettextrs::gettext("Could not load topics"),
                                &error.message,
                            );
                        }
                        utils::show_toast(&obj, error.message);
                    }
                }
            }
        ));
    }

    fn watch_forum_list(&self, list: &model::ForumTopicList) {
        let imp = self.imp();
        if imp.forum_list.borrow().as_ref() == Some(list) {
            return;
        }
        if let Some(old) = imp.forum_list.replace(Some(list.clone())) {
            if let Some(handler) = imp.forum_list_handler.take() {
                old.topics().disconnect(handler);
            }
            if let Some(handler) = imp.forum_load_handler.take() {
                old.disconnect(handler);
            }
        }
        let handler = list.connect_loading_notify(clone!(
            #[weak(rename_to = obj)]
            self,
            move |list| {
                let imp = obj.imp();
                if !list.loading()
                    && list.error().is_empty()
                    && imp.forum_first_pending.get()
                    && imp.navigation_generation.get() == imp.forum_pending_generation.get()
                {
                    if let Some(topic) = list.topics().item(0).and_downcast::<model::ForumTopic>() {
                        obj.show_loaded_forum_topic(&topic, None, imp.forum_pending_push.get());
                    }
                }
            }
        ));
        imp.forum_load_handler.replace(Some(handler));
        let handler = list.topics().connect_items_changed(clone!(
            #[weak(rename_to = obj)]
            self,
            #[weak]
            list,
            move |_, _, _, _| {
                if let Some(topic) = obj
                    .imp()
                    .content
                    .top_chat_history()
                    .and_then(|history| history.forum_topic())
                {
                    if topic.chat().as_ref() == list.chat().as_ref()
                        && list.get(topic.id()).is_none()
                    {
                        if let Some(next) =
                            list.topics().item(0).and_downcast::<model::ForumTopic>()
                        {
                            obj.select_forum_topic(&next);
                        } else if let Some(history) = obj.imp().content.top_chat_history() {
                            history.set_forum_topic(None);
                            if history.root_page() {
                                obj.imp()
                                    .content
                                    .show_forum_status(&gettextrs::gettext("No Topics"), "");
                            } else {
                                obj.imp().content.pop_chat();
                                utils::show_toast(
                                    &obj,
                                    gettextrs::gettext("This topic is no longer available."),
                                );
                            }
                        }
                    }
                }
            }
        ));
        imp.forum_list_handler.replace(Some(handler));
    }

    pub(crate) fn sync_visible_conversation(&self) {
        let imp = self.imp();
        let visible_chat = imp.content.visible_chat();
        imp.sidebar.set_selected_chat(visible_chat.as_ref());

        if let Some(topic) = imp
            .content
            .top_chat_history()
            .and_then(|history| history.forum_topic())
        {
            imp.sidebar.show_forum(&topic.chat_());
            imp.sidebar.select_forum_topic(&topic);
            self.watch_forum_list(&topic.chat_().forum_topics());
        } else if !imp.forum_first_pending.get() {
            imp.sidebar.close_forum();
        }
    }

    pub(crate) fn close_chat(&self, chat: &model::Chat) {
        let imp = self.imp();
        if imp.content.visible_chat().as_ref() != Some(chat) {
            return;
        }

        self.cancel_pending_forum();
        while imp.content.visible_chat().as_ref() == Some(chat) {
            if !imp.content.pop_chat() {
                imp.content.set_chat(None);
                break;
            }
        }
        self.sync_visible_conversation();
    }

    pub(crate) fn select_forum_topic(&self, topic: &model::ForumTopic) {
        self.show_loaded_forum_topic(topic, None, false);
    }

    fn show_loaded_forum_topic(
        &self,
        topic: &model::ForumTopic,
        message_id: Option<i64>,
        push: bool,
    ) {
        self.imp().forum_first_pending.set(false);
        self.imp()
            .navigation_generation
            .set(self.imp().navigation_generation.get().wrapping_add(1));
        self.imp().sidebar.select_forum_topic(topic);
        if push {
            self.imp().content.push_forum_topic(topic, message_id);
        } else {
            self.imp().content.show_forum_topic(topic, message_id);
        }
        self.imp().sidebar.set_selected_chat(Some(&topic.chat_()));
        self.imp().split_view.set_show_content(true);
    }

    pub(crate) fn cancel_pending_forum(&self) {
        self.imp().forum_first_pending.set(false);
        self.imp()
            .navigation_generation
            .set(self.imp().navigation_generation.get().wrapping_add(1));
    }

    pub(crate) fn model(&self) -> Option<model::ClientStateSession> {
        self.imp().model.upgrade()
    }

    pub(crate) fn sidebar(&self) -> Sidebar {
        self.imp().sidebar.get()
    }

    pub(crate) fn show_preferences_page(&self, page: Option<&str>) {
        let parent_window = self.root().and_then(|r| r.downcast().ok());
        let preferences = ui::PreferencesWindow::new(parent_window.as_ref(), self);
        if let Some(page) = page {
            preferences.select_page(page);
        }
        preferences.present();
    }

    pub(crate) fn show_forum_topic(
        &self,
        chat_id: ChatId,
        forum_topic_id: i32,
        message_id: Option<i64>,
    ) {
        let Some(session) = self.model() else {
            return;
        };

        self.cancel_pending_forum();
        let generation = self.imp().navigation_generation.get();

        utils::spawn(clone!(
            #[weak(rename_to = obj)]
            self,
            async move {
                let chat = match session.try_chat(chat_id) {
                    Some(chat) => Some(chat),
                    None => match tdlib::functions::get_chat(chat_id, session.client_().id()).await
                    {
                        Ok(tdlib::enums::Chat::Chat(data)) => {
                            wait_for_chat(&session, data.id).await
                        }
                        Err(e) => {
                            log::warn!("Failed to get forum chat {chat_id}: {e:?}");
                            None
                        }
                    },
                };
                if obj.imp().navigation_generation.get() != generation {
                    return;
                }
                let Some(chat) = chat else {
                    utils::show_toast(&obj, gettextrs::gettext("Failed to open chat."));
                    return;
                };
                if !chat.is_forum() {
                    if let Some(message_id) = message_id {
                        obj.show_message_in_chat(&chat, message_id);
                    } else {
                        obj.push_chat_by_id(chat_id, None);
                    }
                    return;
                }

                obj.imp().sidebar.show_forum(&chat);
                let list = chat.forum_topics();
                obj.watch_forum_list(&list);
                match list.fetch(forum_topic_id).await {
                    Ok(topic) if obj.imp().navigation_generation.get() == generation => {
                        obj.show_loaded_forum_topic(&topic, message_id, true);
                    }
                    Err(error) if obj.imp().navigation_generation.get() == generation => {
                        utils::show_toast(&obj, error.message);
                    }
                    _ => {}
                }
            }
        ));
    }

    pub(crate) fn open_saved_messages(&self) {
        if let Some(me) = self.model().and_then(|session| session.me()) {
            self.select_chat(me.id());
        }
    }

    pub(crate) fn select_chat(&self, id: ChatId) {
        let Some(session) = self.model() else {
            return;
        };

        match session.try_chat(id) {
            Some(chat) => self.activate_chat(&chat),
            None => {
                self.cancel_pending_forum();
                let generation = self.imp().navigation_generation.get();
                utils::spawn(clone!(
                    #[weak(rename_to = obj)]
                    self,
                    async move {
                        let Some(session) = obj.model() else {
                            return;
                        };
                        match tdlib::functions::create_private_chat(
                            id,
                            true,
                            session.client_().id(),
                        )
                        .await
                        {
                            Ok(tdlib::enums::Chat::Chat(data)) => {
                                let chat = match wait_for_chat(&session, data.id).await {
                                    Some(chat) => chat,
                                    None => session.upsert_chat(data),
                                };
                                if obj.imp().navigation_generation.get() == generation {
                                    obj.activate_chat(&chat);
                                }
                            }
                            Err(e) => log::warn!("Failed to create private chat: {:?}", e),
                        }
                    }
                ));
            }
        }
    }

    /// Opens a chat at a message, e.g. the source of a reply/quote/forward in another chat.
    pub(crate) fn show_message(&self, chat_id: ChatId, message_id: i64) {
        let Some(session) = self.model() else {
            return;
        };

        match session.try_chat(chat_id) {
            Some(chat) => self.show_message_in_chat(&chat, message_id),
            None => utils::spawn(clone!(
                #[weak(rename_to = obj)]
                self,
                async move {
                    // Fetching the chat makes it known locally if we have access to it
                    match tdlib::functions::get_chat(chat_id, obj.model().unwrap().client_().id())
                        .await
                    {
                        Ok(tdlib::enums::Chat::Chat(data)) => {
                            match wait_for_chat(&obj.model().unwrap(), data.id).await {
                                Some(chat) => obj.show_message_in_chat(&chat, message_id),
                                None => log::warn!("Chat {} is not available", chat_id),
                            }
                        }
                        Err(e) => log::warn!("Failed to get chat {}: {:?}", chat_id, e),
                    }
                }
            )),
        }
    }

    fn show_message_in_chat(&self, chat: &model::Chat, message_id: i64) {
        if chat.is_forum() {
            self.cancel_pending_forum();
            if let Some(history) = self
                .imp()
                .content
                .top_chat_history()
                .filter(|history| history.chat().as_ref() == Some(chat))
            {
                let chat = chat.clone();
                let generation = self.imp().navigation_generation.get();
                utils::spawn(clone!(
                    #[weak(rename_to = obj)]
                    self,
                    async move {
                        match chat.fetch_message(message_id).await {
                            Ok(message) if obj.imp().navigation_generation.get() == generation => {
                                if history.scope().contains(&message) {
                                    history.scroll_to_message(message_id);
                                } else {
                                    obj.open_forum(&chat, Some(message_id), true);
                                }
                            }
                            Err(error) if obj.imp().navigation_generation.get() == generation => {
                                utils::show_toast(&obj, error.message)
                            }
                            _ => {}
                        }
                    }
                ));
            } else {
                self.open_forum(chat, Some(message_id), true);
            }
            self.imp().split_view.set_show_content(true);
            return;
        }
        let imp = self.imp();
        if let Some(history) = imp
            .content
            .top_chat_history()
            .filter(|history| history.chat().as_ref() == Some(chat))
        {
            if matches!(history.scope(), model::ChatHistoryScope::Chat) {
                history.scroll_to_message(message_id);
            } else {
                let chat = chat.clone();
                utils::spawn(clone!(
                    #[weak(rename_to = obj)]
                    self,
                    async move {
                        let result = chat.fetch_message(message_id).await;
                        if obj.imp().content.top_chat_history().as_ref() != Some(&history) {
                            return;
                        }
                        match result {
                            Ok(message) if history.scope().contains(&message) => {
                                history.scroll_to_message(message_id)
                            }
                            Ok(_) => {
                                if let model::ChatHistoryScope::Thread(thread) = history.scope() {
                                    if thread.is_root(message_id) {
                                        obj.go_back();
                                        let source = thread.source();
                                        obj.show_message_in_chat(&source.chat_(), source.id());
                                        return;
                                    }
                                }
                                obj.imp().content.push_chat(&chat, Some(message_id));
                            }
                            Err(e) => utils::show_toast(&history, e.message),
                        }
                    }
                ));
            }
        } else {
            imp.content.push_chat(chat, Some(message_id));
        }
        imp.split_view.set_show_content(true);
    }

    /// Pushes a chat on top of the navigation stack, resolving by id and creating a private chat if needed.
    pub(crate) fn push_chat_by_id(&self, id: ChatId, pending_message_id: Option<i64>) {
        let Some(session) = self.model() else {
            return;
        };

        match session.try_chat(id) {
            Some(chat) => self.imp().content.push_chat(&chat, pending_message_id),
            None => utils::spawn(clone!(
                #[weak(rename_to = obj)]
                self,
                async move {
                    match tdlib::functions::create_private_chat(
                        id,
                        true,
                        obj.model().unwrap().client_().id(),
                    )
                    .await
                    {
                        Ok(tdlib::enums::Chat::Chat(data)) => {
                            if let Some(chat) = wait_for_chat(&obj.model().unwrap(), data.id).await
                            {
                                obj.imp().content.push_chat(&chat, pending_message_id);
                            } else {
                                log::warn!("Created chat {} is not available", data.id);
                            }
                        }
                        Err(e) => log::warn!("Failed to create private chat: {:?}", e),
                    }
                }
            )),
        }

        self.imp().split_view.set_show_content(true);
    }

    pub(crate) fn open_comments(&self, message: &model::Message) {
        self.imp().content.push_comments(message);
        self.imp().split_view.set_show_content(true);
    }

    pub(crate) fn push_direct_messages_topic(&self, chat_id: ChatId, topic_id: i64) {
        let Some(session) = self.model() else {
            return;
        };

        if let Some(chat) = session.try_chat(chat_id) {
            self.imp()
                .content
                .push_direct_messages_topic(&chat, topic_id);
            self.imp().split_view.set_show_content(true);
        } else {
            log::warn!("Direct messages chat {chat_id} is not available");
        }
    }

    pub(crate) fn push_direct_messages_chat_by_id(&self, chat_id: ChatId) {
        let Some(session) = self.model() else {
            return;
        };

        if let Some(chat) = session.try_chat(chat_id) {
            self.imp().content.push_direct_messages_chat(&chat);
            self.imp().split_view.set_show_content(true);
        } else {
            log::warn!("Direct messages chat {chat_id} is not available");
        }
    }

    /// Pops the top-most pushed chat page, or, if already at the root chat,
    /// closes it and returns to the main page.
    pub(crate) fn go_back(&self) {
        let imp = self.imp();

        if imp.content.pop_chat() {
            self.sync_visible_conversation();
            return;
        }

        self.cancel_pending_forum();
        if imp.split_view.is_collapsed() {
            if let Some(topic) = imp
                .content
                .top_chat_history()
                .and_then(|history| history.forum_topic())
            {
                if imp.split_view.shows_content() {
                    imp.sidebar.show_forum(&topic.chat_());
                    imp.sidebar.select_forum_topic(&topic);
                    imp.split_view.set_show_content(false);
                    return;
                }
            }
        }

        imp.sidebar.close_forum();
        imp.content.set_chat(None);
        imp.sidebar.set_selected_chat(Option::<model::Chat>::None);
        imp.split_view.set_show_content(false);
    }

    pub(crate) fn handle_paste_action(&self) {
        self.imp().content.handle_paste_action();
    }

    pub(crate) fn begin_chats_search(&self) {
        let imp = self.imp();
        imp.split_view.set_show_content(false);
        imp.sidebar.begin_chats_search();
    }
}

async fn wait_for_chat(
    session: &model::ClientStateSession,
    chat_id: ChatId,
) -> Option<model::Chat> {
    // TDLib responses resolve on the receive thread and can overtake the
    // corresponding updateNewChat queued for the GLib main context.
    for _ in 0..20 {
        if let Some(chat) = session.try_chat(chat_id) {
            return Some(chat);
        }
        glib::timeout_future(Duration::from_millis(25)).await;
    }
    None
}
