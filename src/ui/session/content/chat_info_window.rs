use std::cell::Cell;
use std::cell::OnceCell;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::OnceLock;
use std::time::Duration;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::gettext;
use glib::clone;
use glib::closure;
use gtk::gdk;
use gtk::glib;
use gtk::CompositeTemplate;

use crate::expressions;
use crate::i18n::ngettext_f;
use crate::model;
use crate::strings;
use crate::types::ChatId;
use crate::ui;
use crate::utils;

mod imp {
    use super::*;

    #[derive(Debug, Default, CompositeTemplate)]
    #[template(resource = "/app/drey/paper-plane/ui/session/content/chat_info_window.ui")]
    pub(crate) struct ChatInfoWindow {
        pub(super) chat: OnceCell<model::Chat>,
        pub(super) parent_window: OnceCell<gtk::Window>,
        pub(super) direct_messages_chat: RefCell<Option<model::Chat>>,
        pub(super) direct_messages_admin: Cell<bool>,
        #[template_child]
        pub(super) toast_overlay: TemplateChild<adw::ToastOverlay>,
        #[template_child]
        pub(super) name_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub(super) subtitle_label: TemplateChild<gtk::Inscription>,
        #[template_child]
        pub(super) message_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub(super) mute_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub(super) direct_messages_list: TemplateChild<gtk::ListBox>,
        #[template_child]
        pub(super) direct_messages_row: TemplateChild<adw::ActionRow>,
        #[template_child]
        pub(super) personal_channel_list: TemplateChild<gtk::ListBox>,
        #[template_child]
        pub(super) info_list: TemplateChild<gtk::ListBox>,
        #[template_child]
        pub(super) navigation_view: TemplateChild<adw::NavigationView>,
        #[template_child]
        pub(super) music_link_list: TemplateChild<gtk::ListBox>,
        #[template_child]
        pub(super) music_row: TemplateChild<adw::ActionRow>,
        #[template_child]
        pub(super) music_list: TemplateChild<gtk::ListBox>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for ChatInfoWindow {
        const NAME: &'static str = "PaplChatInfoWindow";
        type Type = super::ChatInfoWindow;
        type ParentType = adw::Dialog;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
            klass.bind_template_callbacks();

            klass.install_action("chat-info.send-message", None, move |widget, _, _| {
                widget.send_message();
            });
            klass.install_action_async("chat-info.toggle-mute", None, |widget, _, _| async move {
                widget.toggle_mute().await;
            });
            klass.install_action("chat-info.open-direct-messages", None, |widget, _, _| {
                widget.open_direct_messages();
            });
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for ChatInfoWindow {
        fn properties() -> &'static [glib::ParamSpec] {
            static PROPERTIES: OnceLock<Vec<glib::ParamSpec>> = OnceLock::new();
            PROPERTIES.get_or_init(|| {
                vec![glib::ParamSpecObject::builder::<model::Chat>("chat")
                    .construct_only()
                    .build()]
            })
        }

        fn set_property(&self, _id: usize, value: &glib::Value, pspec: &glib::ParamSpec) {
            match pspec.name() {
                "chat" => self.chat.set(value.get().unwrap()).unwrap(),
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
            self.obj().setup_window();
        }
    }

    impl WidgetImpl for ChatInfoWindow {}

    impl AdwDialogImpl for ChatInfoWindow {
        // Pop the navigation view back to the info page first; only let the
        // dialog actually close once we're already on the root page.
        fn close_attempt(&self) {
            if !self.navigation_view.pop() {
                self.parent_close_attempt();
            }
        }
    }

    #[gtk::template_callbacks]
    impl ChatInfoWindow {
        #[template_callback]
        fn on_key_pressed(
            &self,
            key: gdk::Key,
            _: u32,
            modifier: gdk::ModifierType,
            _: &gtk::EventControllerKey,
        ) -> glib::Propagation {
            if key == gdk::Key::w && modifier == gdk::ModifierType::CONTROL_MASK {
                self.obj().close();
            }

            glib::Propagation::Proceed
        }
    }
}

glib::wrapper! {
    pub(crate) struct ChatInfoWindow(ObjectSubclass<imp::ChatInfoWindow>)
        @extends gtk::Widget, adw::Dialog,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::ShortcutManager;
}

impl ChatInfoWindow {
    pub(crate) fn new(parent_window: &Option<gtk::Window>, chat: &model::Chat) -> Self {
        let obj: Self = glib::Object::builder().property("chat", chat).build();

        if let Some(parent_window) = parent_window {
            obj.imp().parent_window.set(parent_window.clone()).unwrap();
        }

        obj
    }

    pub(crate) fn show_user_profile(parent_window: Option<gtk::Window>, user: &model::User) {
        let user = user.clone();

        utils::spawn(async move {
            let session = user.session_();
            let chat = if let Some(chat) = session.try_chat(user.id()) {
                Some(chat)
            } else {
                match tdlib::functions::create_private_chat(user.id(), true, session.client_().id())
                    .await
                {
                    Ok(tdlib::enums::Chat::Chat(data)) => wait_for_chat(&session, data.id).await,
                    Err(e) => {
                        log::warn!(
                            "Failed to create private chat for user {}: {e:?}",
                            user.id()
                        );
                        None
                    }
                }
            };

            if let Some(chat) = chat {
                let dialog = ChatInfoWindow::new(&parent_window, &chat);
                dialog.present(parent_window.as_ref());
            }
        });
    }

    fn setup_window(&self) {
        let imp = self.imp();
        let chat_expression = Self::this_expression("chat");

        // Bind the name
        expressions::chat_display_name(&chat_expression).bind(
            &*imp.name_label,
            "label",
            Some(self),
        );

        self.setup_action_buttons();
        self.setup_music();

        match self.chat().unwrap().chat_type() {
            model::ChatType::Private(user) => {
                self.setup_user_info(&user);
            }
            model::ChatType::BasicGroup(basic_group) => {
                self.setup_basic_group_info(&basic_group);
            }
            model::ChatType::Supergroup(supergroup) => {
                self.setup_supergroup_info(&supergroup);
            }
            model::ChatType::Secret(secret) => {
                self.setup_user_info(&secret.user_());
            }
        }
    }

    fn setup_action_buttons(&self) {
        let chat = self.chat().unwrap().clone();

        self.imp().direct_messages_row.connect_activated(clone!(
            #[weak(rename_to = obj)]
            self,
            move |_| {
                obj.open_direct_messages();
            }
        ));

        self.update_mute_button();
        chat.connect_notify_local(
            Some("notification-settings"),
            clone!(
                #[weak(rename_to = obj)]
                self,
                move |_, _| {
                    obj.update_mute_button();
                }
            ),
        );
    }

    fn send_message(&self) {
        let chat = self.chat().unwrap();

        if let Some(window) = self.parent_window() {
            window.push_chat(chat.session_().client_().id(), chat.id());
        }

        self.close();
    }

    fn parent_window(&self) -> Option<ui::Window> {
        self.imp()
            .parent_window
            .get()
            .and_then(|window| window.clone().downcast::<ui::Window>().ok())
    }

    fn update_mute_button(&self) {
        let chat = self.chat().unwrap();
        let muted = is_chat_muted(chat);

        self.imp().mute_button.set_label(&if muted {
            gettext("Unmute")
        } else {
            gettext("Mute")
        });
    }

    async fn toggle_mute(&self) {
        let chat = self.chat().unwrap().clone();
        let mut notifications = chat.notification_settings().0;
        let default = chat_scope_notification_settings(&chat);

        if default.mute_for == notifications.mute_for {
            notifications.use_default_mute_for = false;
            if notifications.mute_for == 0 {
                let now = glib::DateTime::now_utc().unwrap().to_unix() as i32;
                notifications.mute_for = i32::MAX - now;
            } else {
                notifications.mute_for = 0;
            }
        } else {
            notifications.use_default_mute_for = true;
        }

        let result = tdlib::functions::set_chat_notification_settings(
            chat.id(),
            notifications,
            chat.session_().client_().id(),
        )
        .await;
        if let Err(e) = result {
            log::warn!("Failed to unmute/mute chat: {:?}", e);
        }
    }

    fn setup_user_info(&self, user: &model::User) {
        let imp = self.imp();
        let client_id = self.chat().unwrap().session_().client_().id();
        let user_id = user.id();

        // Online status or bot label
        if let tdlib::enums::UserType::Bot(_) = user.user_type().0 {
            imp.subtitle_label.set_text(Some(&gettext("bot")));
        } else {
            model::User::this_expression("status")
                .chain_closure::<String>(closure!(
                    |_: glib::Object, status: model::BoxedUserStatus| {
                        strings::user_status(&status.0)
                    }
                ))
                .bind(&*imp.subtitle_label, "text", Some(user));
        }

        // Phone number
        if !user.phone_number().is_empty() {
            let row = new_property_row(&gettext("Mobile"), &format!("+{}", &user.phone_number()));
            self.make_row_copyable(&row);
            imp.info_list.append(&row);
        }

        // Username
        if !user.username().is_empty() {
            let row = new_property_row(&gettext("Username"), &format!("@{}", &user.username()));
            self.make_row_copyable(&row);
            imp.info_list.append(&row);
        }

        self.update_info_list_visibility();

        // Full info
        utils::spawn(clone!(
            #[weak(rename_to = obj)]
            self,
            async move {
                let result = tdlib::functions::get_user_full_info(user_id, client_id).await;
                match result {
                    Ok(tdlib::enums::UserFullInfo::UserFullInfo(full_info)) => {
                        obj.setup_user_full_info(full_info);
                    }
                    Err(e) => {
                        log::warn!("Failed to get user full info: {e:?}");
                    }
                }
            }
        ));
    }

    fn setup_user_full_info(&self, user_full_info: tdlib::types::UserFullInfo) {
        let imp = self.imp();

        // Bot description, shown on the bot's profile page
        if let Some(bot_info) = &user_full_info.bot_info {
            let description = if bot_info.short_description.is_empty() {
                &bot_info.description
            } else {
                &bot_info.short_description
            };

            if !description.is_empty() {
                let row = new_property_row(&gettext("Description"), description);
                self.make_row_copyable(&row);
                imp.info_list.append(&row);
            }
        }

        // Bio
        if let Some(bio) = &user_full_info.bio {
            if !bio.text.is_empty() {
                let row = new_property_row(&gettext("Bio"), &bio.text);
                self.make_row_copyable(&row);
                imp.info_list.append(&row);
            }
        }

        // Birthdate
        if let Some(birthdate) = &user_full_info.birthdate {
            let row = new_property_row(&gettext("Birthday"), &format_birthdate(birthdate));
            imp.info_list.append(&row);
        }

        self.update_info_list_visibility();

        // Personal channel
        if user_full_info.personal_chat_id != 0 {
            self.setup_personal_channel(user_full_info.personal_chat_id);
        }
    }

    fn setup_personal_channel(&self, chat_id: ChatId) {
        let client_id = self.chat().unwrap().session_().client_().id();

        utils::spawn(clone!(
            #[weak(rename_to = obj)]
            self,
            async move {
                let session = obj.chat().unwrap().session_();

                let chat = match session.try_chat(chat_id) {
                    Some(chat) => Some(chat),
                    None => match tdlib::functions::get_chat(chat_id, client_id).await {
                        Ok(tdlib::enums::Chat::Chat(_)) => session.try_chat(chat_id),
                        Err(e) => {
                            log::warn!("Failed to get personal channel chat {chat_id}: {e:?}");
                            None
                        }
                    },
                };

                if let Some(chat) = chat {
                    obj.show_personal_channel(&chat);
                }
            }
        ));
    }

    fn show_personal_channel(&self, chat: &model::Chat) {
        let imp = self.imp();

        let avatar = ui::Avatar::new();
        avatar.set_size(40);
        avatar.set_item(Some(chat.clone().upcast()));

        let row = adw::ActionRow::builder()
            .title(chat.title())
            .subtitle(gettext("Personal Channel"))
            .activatable(true)
            .build();
        row.add_prefix(&avatar);
        row.add_suffix(
            &gtk::Image::builder()
                .icon_name("go-next-symbolic")
                .css_classes(["dim-label"])
                .build(),
        );

        row.connect_activated(clone!(
            #[weak(rename_to = obj)]
            self,
            #[weak]
            chat,
            move |_| {
                if let Some(window) = obj.parent_window() {
                    window.push_chat(chat.session_().client_().id(), chat.id());
                }

                obj.close();
            }
        ));

        imp.personal_channel_list.append(&row);
        imp.personal_channel_list.set_visible(true);
    }

    fn setup_basic_group_info(&self, basic_group: &model::BasicGroup) {
        let client_id = self.chat().unwrap().session_().client_().id();
        let basic_group_id = basic_group.id();
        let imp = self.imp();

        // Members number
        model::BasicGroup::this_expression("member-count")
            .chain_closure::<String>(closure!(|_: glib::Object, member_count: i32| {
                ngettext_f(
                    "{num} member",
                    "{num} members",
                    member_count as u32,
                    &[("num", &member_count.to_string())],
                )
            }))
            .bind(&*imp.subtitle_label, "text", Some(basic_group));

        self.update_info_list_visibility();

        // Full info
        utils::spawn(clone!(
            #[weak(rename_to = obj)]
            self,
            async move {
                let result =
                    tdlib::functions::get_basic_group_full_info(basic_group_id, client_id).await;
                match result {
                    Ok(tdlib::enums::BasicGroupFullInfo::BasicGroupFullInfo(full_info)) => {
                        obj.setup_basic_group_full_info(full_info);
                    }
                    Err(e) => {
                        log::warn!("Failed to get basic group full info: {e:?}");
                    }
                }
            }
        ));
    }

    fn setup_basic_group_full_info(&self, basic_group_full_info: tdlib::types::BasicGroupFullInfo) {
        let imp = self.imp();

        // Description
        if !basic_group_full_info.description.is_empty() {
            let row = new_property_row(&gettext("Description"), &basic_group_full_info.description);
            self.make_row_copyable(&row);
            imp.info_list.append(&row);
        }

        self.update_info_list_visibility();
    }

    fn setup_supergroup_info(&self, supergroup: &model::Supergroup) {
        let client_id = self.chat().unwrap().session_().client_().id();
        let supergroup_id = supergroup.id();
        let imp = self.imp();

        // Members number
        model::Supergroup::this_expression("member-count")
            .chain_closure::<String>(closure!(|_: glib::Object, member_count: i32| {
                ngettext_f(
                    "{num} member",
                    "{num} members",
                    member_count as u32,
                    &[("num", &member_count.to_string())],
                )
            }))
            .bind(&*imp.subtitle_label, "text", Some(supergroup));

        // Link
        if !supergroup.username().is_empty() {
            let row = new_property_row(
                &gettext("Link"),
                &format!("https://t.me/{}", &supergroup.username()),
            );
            self.make_row_copyable(&row);
            imp.info_list.append(&row);
        }

        self.update_info_list_visibility();

        // Full info
        utils::spawn(clone!(
            #[weak(rename_to = obj)]
            self,
            async move {
                let result =
                    tdlib::functions::get_supergroup_full_info(supergroup_id, client_id).await;
                match result {
                    Ok(tdlib::enums::SupergroupFullInfo::SupergroupFullInfo(full_info)) => {
                        obj.setup_supergroup_full_info(full_info);
                    }
                    Err(e) => {
                        log::warn!("Failed to get supergroup full info: {e:?}");
                    }
                }
            }
        ));
    }

    fn setup_supergroup_full_info(&self, supergroup_full_info: tdlib::types::SupergroupFullInfo) {
        let imp = self.imp();

        // Description
        if !supergroup_full_info.description.is_empty() {
            let row = new_property_row(&gettext("Description"), &supergroup_full_info.description);
            self.make_row_copyable(&row);
            imp.info_list.append(&row);
        }

        let direct_messages_chat_id = supergroup_full_info.direct_messages_chat_id;
        if direct_messages_chat_id != 0 {
            let (is_admin, can_manage) = match self.chat().unwrap().chat_type() {
                model::ChatType::Supergroup(supergroup) => match supergroup.status().0 {
                    tdlib::enums::ChatMemberStatus::Creator(_) => (true, true),
                    tdlib::enums::ChatMemberStatus::Administrator(admin) => {
                        (true, admin.rights.can_manage_direct_messages)
                    }
                    _ => (false, false),
                },
                _ => (false, false),
            };

            // Admin accounts need the explicit direct-messages right to open the inbox.
            if is_admin && !can_manage {
                self.update_info_list_visibility();
                return;
            }

            let session = self.chat().unwrap().session_();
            let client_id = session.client_().id();
            utils::spawn(clone!(
                #[weak(rename_to = obj)]
                self,
                async move {
                    let direct_chat = if let Some(chat) = session.try_chat(direct_messages_chat_id)
                    {
                        Some(chat)
                    } else {
                        match tdlib::functions::get_chat(direct_messages_chat_id, client_id).await {
                            Ok(tdlib::enums::Chat::Chat(data)) => Some(session.upsert_chat(data)),
                            Err(e) => {
                                log::warn!("Failed to open channel direct messages chat: {e:?}");
                                None
                            }
                        }
                    };

                    if let Some(chat) = direct_chat {
                        obj.set_direct_messages_chat(chat, can_manage);
                    }
                }
            ));
        }

        self.update_info_list_visibility();
    }

    fn set_direct_messages_chat(&self, chat: model::Chat, can_manage: bool) {
        let imp = self.imp();
        imp.direct_messages_chat.replace(Some(chat));
        imp.direct_messages_admin.set(can_manage);
        let title = if can_manage {
            gettext("Direct Messages")
        } else {
            gettext("Message admins")
        };
        imp.direct_messages_row.set_title(&title);
        imp.direct_messages_list.set_visible(true);
    }

    fn open_direct_messages(&self) {
        let Some(chat) = self.imp().direct_messages_chat.borrow().clone() else {
            return;
        };
        let Some(window) = self.parent_window() else {
            return;
        };

        if self.imp().direct_messages_admin.get() {
            let inbox = ui::DirectMessagesInboxWindow::new(window.upcast_ref(), &chat);
            inbox.present(Some(&window));
        } else {
            window.push_direct_messages_chat(chat.session_().client_().id(), chat.id());
        }

        self.close();
    }

    fn setup_music(&self) {
        let imp = self.imp();
        let chat = self.chat().unwrap().clone();

        imp.music_row.connect_activated(clone!(
            #[weak(rename_to = obj)]
            self,
            move |_| {
                obj.imp().navigation_view.push_by_tag("music");
            }
        ));

        utils::spawn(clone!(
            #[weak(rename_to = obj)]
            self,
            async move {
                match chat.search_audio_messages().await {
                    Ok(messages) => obj.setup_music_messages(messages),
                    Err(e) => log::warn!("Failed to load chat music: {:?}", e),
                }
            }
        ));
    }

    fn setup_music_messages(&self, messages: Vec<model::Message>) {
        let imp = self.imp();

        // Build the queue once; every row plays the whole list from its index.
        let tracks: Rc<Vec<ui::Track>> =
            Rc::new(messages.iter().filter_map(ui::Track::for_audio).collect());
        let count = tracks.len() as u32;

        for index in 0..tracks.len() {
            imp.music_list.append(&new_music_row(&tracks, index));
        }

        if count > 0 {
            imp.music_row.set_subtitle(&ngettext_f(
                "{num} track",
                "{num} tracks",
                count,
                &[("num", &count.to_string())],
            ));
            imp.music_link_list.set_visible(true);
        }
    }

    fn update_info_list_visibility(&self) {
        let info_list = &self.imp().info_list;
        info_list.set_visible(info_list.first_child().is_some());
    }

    fn make_row_copyable(&self, action_row: &adw::ActionRow) {
        action_row.set_activatable(true);
        action_row.connect_activated(clone!(
            #[weak(rename_to = obj)]
            self,
            move |action_row| {
                action_row
                    .clipboard()
                    .set_text(&action_row.subtitle().unwrap_or_default());

                let toast = adw::Toast::new(&gettext("Copied to clipboard"));
                obj.imp().toast_overlay.add_toast(toast);
            }
        ));
    }

    pub(crate) fn chat(&self) -> Option<&model::Chat> {
        self.imp().chat.get()
    }
}

async fn wait_for_chat(
    session: &model::ClientStateSession,
    chat_id: ChatId,
) -> Option<model::Chat> {
    // TDLib responses can arrive before the corresponding NewChat update is
    // handled on the main context.
    for _ in 0..20 {
        if let Some(chat) = session.try_chat(chat_id) {
            return Some(chat);
        }
        glib::timeout_future(Duration::from_millis(25)).await;
    }

    log::warn!("Created chat {chat_id} was not available in the session");
    None
}

fn new_property_row(title: &str, subtitle: &str) -> adw::ActionRow {
    let row = adw::ActionRow::builder()
        .title(title)
        .subtitle(subtitle)
        .build();
    row.add_css_class("property");
    row
}

/// Returns the notification settings of the scope (private chats, groups or channels) that the
/// given chat belongs to, i.e. the settings that apply when the chat itself uses the default.
fn chat_scope_notification_settings(chat: &model::Chat) -> tdlib::types::ScopeNotificationSettings {
    match chat.chat_type() {
        model::ChatType::Private(_) | model::ChatType::Secret(_) => {
            chat.session_().private_chats_notification_settings().0
        }
        model::ChatType::Supergroup(supergroup) if supergroup.is_channel() => {
            chat.session_().channel_chats_notification_settings().0
        }
        _ => chat.session_().group_chats_notification_settings().0,
    }
}

fn is_chat_muted(chat: &model::Chat) -> bool {
    let notifications = chat.notification_settings().0;
    if notifications.use_default_mute_for {
        chat_scope_notification_settings(chat).mute_for != 0
    } else {
        notifications.mute_for != 0
    }
}

/// Builds a profile/chat music row that plays the whole list through the global
/// [`MediaPlayer`](ui::MediaPlayer) starting at `index`.
fn new_music_row(tracks: &Rc<Vec<ui::Track>>, index: usize) -> adw::ActionRow {
    let track = &tracks[index];

    let row = adw::ActionRow::builder()
        .title(glib::markup_escape_text(&track.title()))
        .subtitle(glib::markup_escape_text(&track.subtitle()))
        .build();

    let play_button = gtk::Button::builder()
        .icon_name("media-playback-start-symbolic")
        .valign(gtk::Align::Center)
        .css_classes(vec!["flat".to_string(), "circular".to_string()])
        .build();
    row.add_suffix(&play_button);
    row.set_activatable_widget(Some(&play_button));

    let chat_id = track.chat_id();
    let message_id = track.message_id();

    play_button.connect_clicked(clone!(
        #[strong]
        tracks,
        move |_| {
            let player = ui::MediaPlayer::default();
            if player.is_current(chat_id, message_id) {
                player.toggle();
            } else {
                player.play_tracks((*tracks).clone(), index);
            }
        }
    ));

    row
}

fn format_birthdate(birthdate: &tdlib::types::Birthdate) -> String {
    // The year is irrelevant if unknown; a leap year is used so Feb 29 doesn't fail to parse.
    let year = if birthdate.year != 0 {
        birthdate.year
    } else {
        2000
    };

    let Ok(date) = glib::DateTime::new(
        &glib::TimeZone::utc(),
        year,
        birthdate.month,
        birthdate.day,
        0,
        0,
        0.0,
    ) else {
        return String::new();
    };

    let month_day = date.format("%d %B").unwrap_or_default();
    if birthdate.year != 0 {
        format!("{month_day} {}", birthdate.year)
    } else {
        month_day.to_string()
    }
}
