mod background;
mod bot_keyboard;
mod chat_action_bar;
mod chat_history;
mod chat_history_row;
mod chat_info_window;
mod direct_messages_inbox_window;
mod event_row;
mod forward_window;
mod message_row;
mod pinned_messages_window;
mod send_media_window;

use std::sync::OnceLock;

use adw::prelude::*;
use adw::subclass::prelude::*;
use glib::clone;
use gtk::glib;
use gtk::prelude::*;
use gtk::CompositeTemplate;

pub(crate) use self::background::Background;
pub(crate) use self::chat_action_bar::ChatActionBar;
pub(crate) use self::chat_history::ChatHistory;
pub(crate) use self::chat_history_row::ChatHistoryRow;
pub(crate) use self::chat_info_window::ChatInfoWindow;
pub(crate) use self::direct_messages_inbox_window::DirectMessagesInboxWindow;
pub(crate) use self::event_row::EventRow;
pub(crate) use self::forward_window::ForwardWindow;
pub(crate) use self::message_row::AlbumCell;
pub(crate) use self::message_row::AlbumFileRow;
pub(crate) use self::message_row::AlbumMosaic;
pub(crate) use self::message_row::AudioPlayer;
pub(crate) use self::message_row::InlineKeyboard;
pub(crate) use self::message_row::MediaPicture;
pub(crate) use self::message_row::MessageAllReactionsMenu;
pub(crate) use self::message_row::MessageAudio;
pub(crate) use self::message_row::MessageBase;
pub(crate) use self::message_row::MessageBaseExt;
pub(crate) use self::message_row::MessageBaseImpl;
pub(crate) use self::message_row::MessageBubble;
pub(crate) use self::message_row::MessageComments;
pub(crate) use self::message_row::MessageDocument;
pub(crate) use self::message_row::MessageIndicators;
pub(crate) use self::message_row::MessageLabel;
pub(crate) use self::message_row::MessageLocation;
pub(crate) use self::message_row::MessageMediaGroup;
pub(crate) use self::message_row::MessagePhoto;
pub(crate) use self::message_row::MessagePoll;
pub(crate) use self::message_row::MessageReactionPill;
pub(crate) use self::message_row::MessageReactions;
pub(crate) use self::message_row::MessageReactionsMenu;
pub(crate) use self::message_row::MessageReply;
pub(crate) use self::message_row::MessageSticker;
pub(crate) use self::message_row::MessageText;
pub(crate) use self::message_row::MessageVenue;
pub(crate) use self::message_row::MessageVideo;
pub(crate) use self::message_row::MessageVoiceNote;
pub(crate) use self::message_row::PollResultsDialog;
pub(crate) use self::message_row::Row as MessageRow;
pub(crate) use self::message_row::VoiceNoteWaveform;
pub(crate) use self::pinned_messages_window::PinnedMessagesWindow;
pub(crate) use self::send_media_window::SendMediaWindow;
use crate::expressions;
use crate::model;

mod imp {
    use super::*;

    #[derive(Debug, Default, CompositeTemplate)]
    #[template(resource = "/app/drey/paper-plane/ui/session/content/mod.ui")]
    pub(crate) struct Content {
        pub(super) chat: glib::WeakRef<model::Chat>,
        #[template_child]
        pub(super) nav_view: TemplateChild<adw::NavigationView>,
        #[template_child]
        pub(super) stack: TemplateChild<gtk::Stack>,
        #[template_child]
        pub(super) unselected_chat_view: TemplateChild<adw::ToolbarView>,
        #[template_child]
        pub(super) chat_history: TemplateChild<ChatHistory>,
        #[template_child]
        pub(super) forum_status: TemplateChild<adw::StatusPage>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Content {
        const NAME: &'static str = "Content";
        type Type = super::Content;
        type ParentType = adw::Bin;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for Content {
        fn properties() -> &'static [glib::ParamSpec] {
            static PROPERTIES: OnceLock<Vec<glib::ParamSpec>> = OnceLock::new();
            PROPERTIES.get_or_init(|| {
                vec![glib::ParamSpecObject::builder::<model::Chat>("chat")
                    .explicit_notify()
                    .build()]
            })
        }

        fn set_property(&self, _id: usize, value: &glib::Value, pspec: &glib::ParamSpec) {
            let obj = self.obj();

            match pspec.name() {
                "chat" => {
                    let chat = value.get().unwrap();
                    obj.set_chat(chat);
                }
                _ => unimplemented!(),
            }
        }

        fn property(&self, _id: usize, pspec: &glib::ParamSpec) -> glib::Value {
            let obj = self.obj();

            match pspec.name() {
                "chat" => obj.chat().to_value(),
                _ => unimplemented!(),
            }
        }

        fn constructed(&self) {
            self.parent_constructed();

            self.chat_history.set_root_page(true);
            let obj = self.obj();
            self.nav_view.connect_visible_page_notify(clone!(
                #[weak]
                obj,
                move |_| {
                    if let Some(session) = obj
                        .ancestor(crate::ui::Session::static_type())
                        .and_downcast::<crate::ui::Session>()
                    {
                        session.cancel_pending_forum();
                    }
                    glib::idle_add_local_once(clone!(
                        #[weak]
                        obj,
                        move || {
                            if let Some(session) = obj
                                .ancestor(crate::ui::Session::static_type())
                                .and_downcast::<crate::ui::Session>()
                            {
                                session.sync_visible_conversation();
                            }
                        }
                    ));
                }
            ));
            self.nav_view.visible_page().unwrap().connect_shown(clone!(
                #[weak]
                obj,
                move |_| {
                    if let Some(history) = obj.top_chat_history() {
                        history.focus_entry();
                    }
                }
            ));
        }
    }

    impl WidgetImpl for Content {}
    impl BinImpl for Content {}
}

glib::wrapper! {
    pub(crate) struct Content(ObjectSubclass<imp::Content>)
        @extends gtk::Widget, adw::Bin,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for Content {
    fn default() -> Self {
        Self::new()
    }
}

impl Content {
    pub(crate) fn new() -> Self {
        glib::Object::new()
    }

    pub(crate) fn handle_paste_action(&self) {
        if let Some(history) = self.top_chat_history() {
            history.handle_paste_action();
        }
    }

    pub(crate) fn chat_history(&self) -> ChatHistory {
        self.imp().chat_history.get()
    }

    pub(crate) fn chat(&self) -> Option<model::Chat> {
        self.imp().chat.upgrade()
    }

    pub(crate) fn set_chat(&self, chat: Option<&model::Chat>) {
        if self.chat().as_ref() == chat {
            return;
        }

        let imp = self.imp();

        // Selecting a chat from sidebar returns to the root of the navigation stack.
        imp.nav_view.pop_to_tag("root");

        if chat.is_some() {
            imp.stack.set_visible_child(&imp.chat_history.get());
        } else {
            imp.stack.set_visible_child(&imp.unselected_chat_view.get());
        }

        imp.chat.set(chat);

        imp.chat_history.set_forum_topic(None);
        if let Some(chat) = chat {
            if chat.is_forum() {
                self.show_forum_status(&gettextrs::gettext("Loading topics…"), "");
            } else {
                imp.chat_history.set_chat(Some(chat));
            }
        }

        self.notify("chat");
    }

    pub(crate) fn show_forum_status(&self, title: &str, description: &str) {
        self.imp().forum_status.set_title(title);
        self.imp().forum_status.set_description(Some(description));
        self.imp()
            .stack
            .set_visible_child(&*self.imp().forum_status);
    }

    pub(crate) fn show_forum_topic(&self, topic: &model::ForumTopic, message_id: Option<i64>) {
        let imp = self.imp();
        let pages = imp.nav_view.navigation_stack();
        for position in (0..pages.n_items()).rev() {
            let Some(page) = pages.item(position).and_downcast::<adw::NavigationPage>() else {
                continue;
            };
            if let Some(history) = page.child().and_downcast::<ChatHistory>() {
                if history
                    .forum_topic()
                    .is_some_and(|old| old.chat_() == topic.chat_())
                {
                    imp.nav_view.pop_to_page(&page);
                    if let Some(id) = message_id {
                        history.set_pending_scroll_to_message(id);
                    }
                    history.set_forum_topic(Some(topic));
                    page.set_title(&topic.name());
                    return;
                }
            }
        }
        imp.nav_view.pop_to_tag("root");
        self.set_chat(Some(&topic.chat_()));
        if let Some(id) = message_id {
            imp.chat_history.set_pending_scroll_to_message(id);
        }
        imp.chat_history.set_forum_topic(Some(topic));
        imp.stack.set_visible_child(&*imp.chat_history);
    }

    pub(crate) fn show_selected_chat(&self) {
        self.imp().nav_view.pop_to_tag("root");
    }

    pub(crate) fn push_forum_topic(&self, topic: &model::ForumTopic, message_id: Option<i64>) {
        let history = ChatHistory::new();
        if let Some(id) = message_id {
            history.set_pending_scroll_to_message(id);
        }
        let page = Self::chat_page(&history, &topic.name());
        self.imp().nav_view.push(&page);
        history.set_forum_topic(Some(topic));
        self.sync_visible_conversation();
    }

    /// Returns the chat currently shown to the user, whether it's on the root
    /// page (including a forum while its topics are loading) or a pushed page.
    pub(crate) fn visible_chat(&self) -> Option<model::Chat> {
        let imp = self.imp();
        let page = imp.nav_view.visible_page()?;

        if page.tag().as_deref() == Some("root") {
            self.chat()
        } else {
            let history = page.child().and_downcast::<ChatHistory>()?;
            history
                .comments_source()
                .map(|source| source.chat_())
                .or_else(|| history.forum_topic().map(|topic| topic.chat_()))
                .or_else(|| history.chat())
        }
    }

    /// Returns the currently visible `ChatHistory`, whether it's the root one
    /// bound to the sidebar selection or one pushed on top of it.
    pub(crate) fn top_chat_history(&self) -> Option<ChatHistory> {
        let imp = self.imp();
        let page = imp.nav_view.visible_page()?;

        if page.tag().as_deref() == Some("root") {
            (imp.chat_history.chat().is_some()
                && imp.stack.visible_child().as_ref()
                    == Some(imp.chat_history.upcast_ref::<gtk::Widget>()))
            .then(|| imp.chat_history.get())
        } else {
            page.child().and_downcast::<ChatHistory>()
        }
    }

    /// Pushes a new `ChatHistory` page for `chat` (e.g. from reply/quote, user profile, or another chat).
    pub(crate) fn push_chat(&self, chat: &model::Chat, pending_message_id: Option<i64>) {
        if chat.is_forum() {
            crate::utils::ancestor::<_, crate::ui::Session>(self).open_forum(
                chat,
                pending_message_id,
                true,
            );
            return;
        }
        let chat_history = ChatHistory::new();
        chat_history.set_direct_messages_topic_id(None);

        if let Some(message_id) = pending_message_id {
            chat_history.set_pending_scroll_to_message(message_id);
        }

        let page = Self::chat_page(&chat_history, "");
        expressions::chat_display_name(&gtk::ConstantExpression::new(chat).upcast()).bind(
            &page,
            "title",
            glib::Object::NONE,
        );

        // `ChatHistory::set_chat` consults its `Session` ancestor while setting
        // up actions. Parent the history before initializing it so navigation
        // from links/replies can't hit the infallible ancestor helper unrooted.
        self.imp().nav_view.push(&page);
        chat_history.set_chat(Some(chat));
        self.sync_visible_conversation();
    }

    pub(crate) fn push_comments(&self, message: &model::Message) {
        if self
            .top_chat_history()
            .and_then(|history| history.comments_source())
            .as_ref()
            == Some(message)
        {
            return;
        }
        let history = ChatHistory::new();
        let page = Self::chat_page(&history, &gettextrs::gettext("Comments"));
        self.imp().nav_view.push(&page);
        history.load_comments(message);
        self.sync_visible_conversation();
    }

    pub(crate) fn push_direct_messages_chat(&self, chat: &model::Chat) {
        let chat_history = ChatHistory::new();
        chat_history.set_direct_messages_chat(true);
        let page = Self::chat_page(&chat_history, &chat.title());
        self.imp().nav_view.push(&page);
        chat_history.set_chat(Some(chat));
        self.sync_visible_conversation();
    }

    pub(crate) fn push_direct_messages_topic(&self, chat: &model::Chat, topic_id: i64) {
        let chat_history = ChatHistory::new();
        chat_history.set_direct_messages_chat(true);
        chat_history.set_direct_messages_topic_id(Some(topic_id));

        let title = chat
            .direct_messages_topic(topic_id)
            .map(|topic| topic.sender())
            .map(|sender| crate::strings::message_sender(&sender, true))
            .unwrap_or_else(|| chat.title());
        let page = Self::chat_page(&chat_history, &title);
        self.imp().nav_view.push(&page);
        chat_history.set_chat(Some(chat));
        self.sync_visible_conversation();
    }

    fn sync_visible_conversation(&self) {
        if let Some(session) = self
            .ancestor(crate::ui::Session::static_type())
            .and_downcast::<crate::ui::Session>()
        {
            session.sync_visible_conversation();
        }
    }

    /// Pops the top-most pushed chat page, if any. Returns `false` when
    /// already at the root page.
    pub(crate) fn pop_chat(&self) -> bool {
        self.imp().nav_view.pop()
    }

    fn chat_page(history: &ChatHistory, title: &str) -> adw::NavigationPage {
        let page = adw::NavigationPage::new(history, title);
        page.connect_shown(clone!(
            #[weak]
            history,
            move |_| history.focus_entry()
        ));
        page
    }
}
