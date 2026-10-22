mod channels;
mod music;
mod photo_viewer;

use std::cell::Cell;
use std::cell::OnceCell;
use std::cell::RefCell;
use std::future::Future;
use std::sync::OnceLock;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::gettext;
use glib::clone;
use gtk::gio;
use gtk::glib;
use gtk::CompositeTemplate;
use image::io::Reader as ImageReader;
use tdlib::enums;
use tdlib::functions;
use tdlib::types;

pub(crate) use self::photo_viewer::ProfilePhotoViewer;
use crate::model;
use crate::ui;
use crate::utils;

#[derive(Clone, Debug, Default, PartialEq)]
struct ProfileValues {
    first_name: String,
    last_name: String,
    username: String,
    birthday: Option<types::Birthdate>,
    bio: String,
    channel_id: i64,
}

mod imp {
    use super::*;

    #[derive(Debug, Default, CompositeTemplate)]
    #[template(resource = "/app/drey/paper-plane/ui/session/profile_preferences_page/mod.ui")]
    pub(crate) struct ProfilePreferencesPage {
        pub(super) session: OnceCell<model::ClientStateSession>,
        pub(super) saved: RefCell<Option<ProfileValues>>,
        pub(super) busy: Cell<bool>,
        pub(super) bio_limit: Cell<usize>,
        pub(super) channel_id: Cell<i64>,
        pub(super) avatar_revision: Cell<u64>,
        pub(super) current_photo: RefCell<Option<types::ChatPhoto>>,
        pub(super) public_photo: RefCell<Option<types::ChatPhoto>>,
        pub(super) music_offset: Cell<i32>,
        pub(super) music_loading: Cell<bool>,
        pub(super) music_picker_loading: Cell<bool>,
        pub(super) channel_picker_loading: Cell<bool>,
        pub(super) tracks: RefCell<Vec<ui::Track>>,
        pub(super) play_buttons: RefCell<Vec<(ui::Track, gtk::Button)>>,
        pub(super) player_handlers: RefCell<Vec<glib::SignalHandlerId>>,
        #[template_child]
        pub(super) form_page: TemplateChild<adw::PreferencesPage>,
        #[template_child]
        pub(super) avatar: TemplateChild<ui::Avatar>,
        #[template_child]
        pub(super) avatar_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub(super) change_photo_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub(super) name_group: TemplateChild<adw::PreferencesGroup>,
        #[template_child]
        pub(super) first_name: TemplateChild<adw::EntryRow>,
        #[template_child]
        pub(super) last_name: TemplateChild<adw::EntryRow>,
        #[template_child]
        pub(super) username_group: TemplateChild<adw::PreferencesGroup>,
        #[template_child]
        pub(super) username: TemplateChild<adw::EntryRow>,
        #[template_child]
        pub(super) birthday_group: TemplateChild<adw::PreferencesGroup>,
        #[template_child]
        pub(super) birthday_enabled: TemplateChild<adw::SwitchRow>,
        #[template_child]
        pub(super) birth_day: TemplateChild<adw::SpinRow>,
        #[template_child]
        pub(super) birth_month: TemplateChild<adw::SpinRow>,
        #[template_child]
        pub(super) birth_year: TemplateChild<adw::SpinRow>,
        #[template_child]
        pub(super) bio_group: TemplateChild<adw::PreferencesGroup>,
        #[template_child]
        pub(super) bio: TemplateChild<adw::EntryRow>,
        #[template_child]
        pub(super) music_list: TemplateChild<gtk::ListBox>,
        #[template_child]
        pub(super) add_music_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub(super) more_music_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub(super) channel_row: TemplateChild<adw::ActionRow>,
        #[template_child]
        pub(super) save_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub(super) status_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub(super) spinner: TemplateChild<gtk::Spinner>,
        #[template_child]
        pub(super) retry_button: TemplateChild<gtk::Button>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for ProfilePreferencesPage {
        const NAME: &'static str = "PaplProfilePreferencesPage";
        type Type = super::ProfilePreferencesPage;
        type ParentType = adw::Bin;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
        }
        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for ProfilePreferencesPage {
        fn signals() -> &'static [glib::subclass::Signal] {
            static SIGNALS: OnceLock<Vec<glib::subclass::Signal>> = OnceLock::new();
            SIGNALS.get_or_init(|| vec![glib::subclass::Signal::builder("view-photos").build()])
        }

        fn constructed(&self) {
            self.parent_constructed();
            self.obj().update_controls();
            self.obj().setup_callbacks();
        }

        fn dispose(&self) {
            let player = ui::MediaPlayer::default();
            for handler in self.player_handlers.take() {
                player.disconnect(handler);
            }
            self.play_buttons.borrow_mut().clear();
            self.dispose_template();
        }
    }

    impl WidgetImpl for ProfilePreferencesPage {}
    impl BinImpl for ProfilePreferencesPage {}
}

glib::wrapper! {
    pub(crate) struct ProfilePreferencesPage(ObjectSubclass<imp::ProfilePreferencesPage>)
        @extends gtk::Widget, adw::Bin,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl ProfilePreferencesPage {
    pub(crate) fn set_session(&self, session: model::ClientStateSession) {
        self.imp().avatar.set_item(Some(session.me_().upcast()));
        self.imp().session.set(session).unwrap();
        utils::spawn(clone!(
            #[weak(rename_to = obj)]
            self,
            async move {
                obj.load().await;
            }
        ));
    }

    pub(crate) fn session(&self) -> &model::ClientStateSession {
        self.imp().session.get().unwrap()
    }
    fn client_id(&self) -> i32 {
        self.session().client_().id()
    }

    pub(crate) fn has_changes(&self) -> bool {
        self.imp()
            .saved
            .borrow()
            .as_ref()
            .is_some_and(|saved| *saved != self.values())
    }

    pub(crate) fn is_busy(&self) -> bool {
        self.imp().busy.get()
    }

    pub(crate) fn photo(&self) -> Option<types::ChatPhoto> {
        self.imp().current_photo.borrow().clone()
    }
    pub(crate) fn public_photo(&self) -> Option<types::ChatPhoto> {
        self.imp().public_photo.borrow().clone()
    }

    pub(crate) fn focus_avatar(&self) {
        self.imp().avatar_button.grab_focus();
    }

    fn setup_callbacks(&self) {
        let imp = self.imp();
        for entry in [&imp.first_name, &imp.last_name, &imp.username, &imp.bio] {
            entry.connect_changed(clone!(
                #[weak(rename_to = obj)]
                self,
                move |_| {
                    obj.update_controls();
                }
            ));
        }
        for row in [&imp.birth_day, &imp.birth_month, &imp.birth_year] {
            row.connect_changed(clone!(
                #[weak(rename_to = obj)]
                self,
                move |_| {
                    obj.update_controls();
                }
            ));
            row.connect_value_notify(clone!(
                #[weak(rename_to = obj)]
                self,
                move |_| {
                    obj.update_controls();
                }
            ));
        }
        imp.birthday_enabled.connect_active_notify(clone!(
            #[weak(rename_to = obj)]
            self,
            move |_| {
                obj.update_controls();
            }
        ));
        imp.save_button.connect_clicked(clone!(
            #[weak(rename_to = obj)]
            self,
            move |_| {
                utils::spawn(clone!(
                    #[weak]
                    obj,
                    async move {
                        obj.save().await;
                    }
                ));
            }
        ));
        imp.retry_button.connect_clicked(clone!(
            #[weak(rename_to = obj)]
            self,
            move |_| {
                utils::spawn(clone!(
                    #[weak]
                    obj,
                    async move {
                        obj.load().await;
                    }
                ));
            }
        ));
        imp.change_photo_button.connect_clicked(clone!(
            #[weak(rename_to = obj)]
            self,
            move |_| {
                utils::spawn(clone!(
                    #[weak]
                    obj,
                    async move {
                        obj.choose_photo().await;
                    }
                ));
            }
        ));
        imp.avatar_button.connect_clicked(clone!(
            #[weak(rename_to = obj)]
            self,
            move |_| {
                if obj.photo().is_some() || obj.public_photo().is_some() {
                    obj.emit_by_name::<()>("view-photos", &[]);
                } else {
                    utils::spawn(clone!(
                        #[weak]
                        obj,
                        async move {
                            obj.choose_photo().await;
                        }
                    ));
                }
            }
        ));
        imp.channel_row.connect_activated(clone!(
            #[weak(rename_to = obj)]
            self,
            move |_| {
                obj.show_channel_picker();
            }
        ));
        imp.add_music_button.connect_clicked(clone!(
            #[weak(rename_to = obj)]
            self,
            move |_| {
                obj.show_music_picker();
            }
        ));
        imp.more_music_button.connect_clicked(clone!(
            #[weak(rename_to = obj)]
            self,
            move |_| {
                utils::spawn(clone!(
                    #[weak]
                    obj,
                    async move {
                        obj.load_music(false).await;
                    }
                ));
            }
        ));
        let player = ui::MediaPlayer::default();
        let current = player.connect_current_changed(clone!(
            #[weak(rename_to = obj)]
            self,
            move |_| {
                obj.update_play_buttons();
            }
        ));
        let playing = player.connect_notify_local(
            Some("playing"),
            clone!(
                #[weak(rename_to = obj)]
                self,
                move |_, _| {
                    obj.update_play_buttons();
                }
            ),
        );
        imp.player_handlers.replace(vec![current, playing]);
    }

    fn values(&self) -> ProfileValues {
        let imp = self.imp();
        ProfileValues {
            first_name: imp.first_name.text().trim().to_owned(),
            last_name: imp.last_name.text().trim().to_owned(),
            username: imp
                .username
                .text()
                .trim()
                .trim_start_matches('@')
                .to_owned(),
            bio: imp.bio.text().to_string(),
            birthday: imp.birthday_enabled.is_active().then(|| types::Birthdate {
                day: imp.birth_day.text().trim().parse().unwrap_or(0),
                month: imp.birth_month.text().trim().parse().unwrap_or(0),
                year: imp.birth_year.text().trim().parse().unwrap_or(-1),
            }),
            channel_id: imp.channel_id.get(),
        }
    }

    fn validate(&self, values: &ProfileValues) -> Result<(), String> {
        if values.first_name.is_empty()
            || values.first_name.chars().count() > 64
            || values.last_name.chars().count() > 64
        {
            self.imp().first_name.grab_focus();
            return Err(gettext(
                "First name is required. Each name can contain up to 64 characters.",
            ));
        }
        if !values.username.is_empty()
            && (!(5..=32).contains(&values.username.len())
                || !values
                    .username
                    .starts_with(|c: char| c.is_ascii_alphabetic())
                || !values
                    .username
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_'))
        {
            self.imp().username.grab_focus();
            return Err(gettext("Username must start with a letter and contain 5–32 letters, numbers, or underscores."));
        }
        if values.bio.contains(['\n', '\r'])
            || (self.imp().bio_limit.get() != 0
                && values.bio.chars().count() > self.imp().bio_limit.get())
        {
            self.imp().bio.grab_focus();
            return Err(gettext("Bio is too long or contains a line break."));
        }
        if let Some(date) = &values.birthday {
            let birthday = glib::DateTime::from_local(
                if date.year == 0 { 2000 } else { date.year },
                date.month,
                date.day,
                0,
                0,
                0.0,
            );
            let today = glib::DateTime::now_local().unwrap();
            if !birthday.is_ok_and(|birthday| date.year == 0 || birthday <= today) {
                self.imp().birth_day.grab_focus();
                return Err(gettext("Enter a valid birthday that is not in the future."));
            }
        }
        Ok(())
    }

    fn update_controls(&self) {
        let imp = self.imp();
        let enabled = imp.saved.borrow().is_some() && !imp.busy.get();
        for group in [
            &imp.name_group,
            &imp.username_group,
            &imp.birthday_group,
            &imp.bio_group,
        ] {
            group.set_sensitive(enabled);
        }
        for row in [&imp.birth_day, &imp.birth_month, &imp.birth_year] {
            row.set_sensitive(imp.birthday_enabled.is_active());
        }
        imp.channel_row
            .set_sensitive(enabled && !imp.channel_picker_loading.get());
        imp.avatar_button.set_sensitive(enabled);
        imp.change_photo_button.set_sensitive(enabled);
        imp.add_music_button
            .set_sensitive(enabled && !imp.music_loading.get() && !imp.music_picker_loading.get());
        imp.more_music_button
            .set_sensitive(enabled && !imp.music_loading.get());
        imp.music_list
            .set_sensitive(enabled && !imp.music_loading.get());
        imp.save_button.set_sensitive(enabled && self.has_changes());
        imp.spinner.set_spinning(imp.busy.get());
        imp.spinner.set_visible(imp.busy.get());
    }

    fn set_status(&self, text: &str) {
        self.imp().status_label.set_label(text);
        self.imp().status_label.set_visible(!text.is_empty());
    }

    fn report_error(&self, message: &str) {
        self.set_status(message);
        self.toast(message);
    }
    fn toast(&self, message: &str) {
        if self.ancestor(adw::ToastOverlay::static_type()).is_some() {
            utils::show_toast(self, message);
        }
    }

    fn begin(&self, text: &str) -> bool {
        if self.imp().busy.replace(true) {
            return false;
        }
        self.imp().retry_button.set_visible(false);
        self.set_status(text);
        self.update_controls();
        true
    }

    fn begin_saving(&self) -> bool {
        if !self.begin("") {
            return false;
        }
        self.imp()
            .save_button
            .set_label(&gettext("Saving changes…"));
        true
    }

    fn finish(&self) {
        self.imp().busy.set(false);
        self.imp().save_button.set_label(&gettext("Save Changes"));
        self.update_controls();
    }

    async fn apply(
        &self,
        request: impl Future<Output = Result<(), types::Error>>,
        success: &str,
    ) -> bool {
        if !self.begin_saving() {
            return false;
        }
        let result = request.await;
        self.finish();
        match result {
            Ok(()) => {
                self.set_status("");
                self.toast(success);
                true
            }
            Err(error) => {
                self.report_error(&error.message);
                false
            }
        }
    }

    async fn save(&self) {
        if !self.has_changes() || self.is_busy() {
            return;
        }
        let values = self.values();
        if let Err(error) = self.validate(&values) {
            self.report_error(&error);
            return;
        }
        if !self.begin_saving() {
            return;
        }
        let result = self.save_fields(&values).await;
        self.finish();
        match result {
            Ok(()) => {
                self.set_status("");
                self.toast(&gettext("Profile updated"));
            }
            Err(error) => self.report_error(&error),
        }
    }

    async fn save_fields(&self, values: &ProfileValues) -> Result<(), String> {
        let client_id = self.client_id();
        let mut saved = self.imp().saved.borrow().as_ref().unwrap().clone();
        if saved.first_name != values.first_name || saved.last_name != values.last_name {
            functions::set_name(
                values.first_name.clone(),
                values.last_name.clone(),
                client_id,
            )
            .await
            .map_err(|error| format!("{}: {}", gettext("Name"), error.message))?;
            saved.first_name.clone_from(&values.first_name);
            saved.last_name.clone_from(&values.last_name);
            self.imp().saved.replace(Some(saved.clone()));
        }
        if saved.username != values.username {
            functions::set_username(values.username.clone(), client_id)
                .await
                .map_err(|error| format!("{}: {}", gettext("Username"), error.message))?;
            saved.username.clone_from(&values.username);
            self.imp().saved.replace(Some(saved.clone()));
        }
        if saved.birthday != values.birthday {
            functions::set_birthdate(values.birthday.clone(), client_id)
                .await
                .map_err(|error| format!("{}: {}", gettext("Birthday"), error.message))?;
            saved.birthday.clone_from(&values.birthday);
            self.imp().saved.replace(Some(saved.clone()));
        }
        if saved.bio != values.bio {
            functions::set_bio(values.bio.clone(), client_id)
                .await
                .map_err(|error| format!("{}: {}", gettext("Bio"), error.message))?;
            saved.bio.clone_from(&values.bio);
            self.imp().saved.replace(Some(saved.clone()));
        }
        if saved.channel_id != values.channel_id {
            functions::set_personal_chat(values.channel_id, client_id)
                .await
                .map_err(|error| format!("{}: {}", gettext("Personal Channel"), error.message))?;
            saved.channel_id = values.channel_id;
            self.imp().saved.replace(Some(saved));
        }
        Ok(())
    }

    async fn load(&self) {
        if !self.begin(&gettext("Loading profile…")) {
            return;
        }
        let result = self.load_fields().await;
        self.finish();
        match result {
            Ok(()) => {
                self.set_status("");
                self.load_music(true).await;
            }
            Err(error) => {
                self.report_error(&error.message);
                self.imp().retry_button.set_visible(true);
            }
        }
    }

    async fn load_fields(&self) -> Result<(), types::Error> {
        let client_id = self.client_id();
        let enums::User::User(user) = functions::get_me(client_id).await?;
        let enums::UserFullInfo::UserFullInfo(info) =
            functions::get_user_full_info(user.id, client_id).await?;
        if let Ok(enums::OptionValue::Integer(limit)) =
            functions::get_option("bio_length_max".into(), client_id).await
        {
            self.imp().bio_limit.set(limit.value.max(0) as usize);
        }
        let imp = self.imp();
        imp.first_name.set_text(&user.first_name);
        imp.last_name.set_text(&user.last_name);
        imp.username.set_text(
            &user
                .usernames
                .map(|names| names.editable_username)
                .unwrap_or_default(),
        );
        imp.bio
            .set_text(&info.bio.map(|bio| bio.text).unwrap_or_default());
        imp.birthday_enabled.set_active(info.birthdate.is_some());
        if let Some(date) = info.birthdate {
            imp.birth_day.set_value(f64::from(date.day));
            imp.birth_month.set_value(f64::from(date.month));
            imp.birth_year.set_value(f64::from(date.year));
        }
        imp.channel_id.set(info.personal_chat_id);
        imp.channel_row
            .set_subtitle(&if info.personal_chat_id == 0 {
                gettext("None")
            } else {
                gettext("Current Channel")
            });
        imp.current_photo.replace(info.photo);
        imp.public_photo.replace(info.public_photo);
        imp.saved.replace(Some(self.values()));
        if info.personal_chat_id != 0 {
            utils::spawn(clone!(
                #[weak(rename_to = obj)]
                self,
                async move {
                    if let Ok(enums::Chat::Chat(chat)) =
                        functions::get_chat(info.personal_chat_id, client_id).await
                    {
                        if obj.imp().channel_id.get() == chat.id {
                            obj.imp().channel_row.set_subtitle(&chat.title);
                        }
                    }
                }
            ));
        }
        Ok(())
    }

    pub(crate) fn photo_deleted(&self, id: i64) {
        let imp = self.imp();
        if imp
            .current_photo
            .borrow()
            .as_ref()
            .is_some_and(|photo| photo.id == id)
        {
            imp.current_photo.replace(None);
        }
        if imp
            .public_photo
            .borrow()
            .as_ref()
            .is_some_and(|photo| photo.id == id)
        {
            imp.public_photo.replace(None);
        }
    }

    pub(crate) async fn refresh_avatar(&self) {
        let revision = self.imp().avatar_revision.get().wrapping_add(1);
        self.imp().avatar_revision.set(revision);
        let result =
            functions::get_user_full_info(self.session().me_().id(), self.client_id()).await;
        if revision != self.imp().avatar_revision.get() {
            return;
        }
        match result {
            Ok(enums::UserFullInfo::UserFullInfo(info)) => {
                self.imp().current_photo.replace(info.photo);
                self.imp().public_photo.replace(info.public_photo);
            }
            Err(error) => self.report_error(&error.message),
        }
    }
    async fn choose_photo(&self) {
        if !self.begin(&gettext("Choose a profile photo…")) {
            return;
        }
        let dialog = gtk::FileDialog::builder()
            .title(gettext("Set Profile Photo"))
            .build();
        let filter = gtk::FileFilter::new();
        filter.set_name(Some(&gettext("Images")));
        for mime in ["image/jpeg", "image/png", "image/webp"] {
            filter.add_mime_type(mime);
        }
        let filters = gio::ListStore::new::<gtk::FileFilter>();
        filters.append(&filter);
        dialog.set_filters(Some(&filters));
        let parent = self.root().and_downcast::<gtk::Window>();
        let selected = dialog.open_future(parent.as_ref()).await;
        let file = match selected {
            Ok(file) => file,
            Err(error) => {
                self.finish();
                self.set_status("");
                if !error.matches(gtk::DialogError::Dismissed) {
                    self.report_error(&error.to_string());
                }
                return;
            }
        };
        let Some(path) = file.path() else {
            self.finish();
            self.report_error(&gettext("Choose a local image file."));
            return;
        };
        self.set_status(&gettext("Preparing photo…"));
        // TDLib requires JPEG. Convert the encoding without cropping or editing.
        let prepared = gio::spawn_blocking(move || -> anyhow::Result<_> {
            let directory = temp_dir::TempDir::new()?;
            let output = directory.path().join("profile.jpg");
            ImageReader::open(path)?
                .decode()?
                .into_rgb8()
                .save(&output)?;
            Ok((directory, output))
        })
        .await;
        let (directory, path) = match prepared {
            Ok(Ok(value)) => value,
            result => {
                self.finish();
                self.report_error(&gettext(
                    "Could not read this image. Choose a JPEG, PNG, or WebP photo.",
                ));
                log::warn!("Could not prepare profile photo: {result:?}");
                return;
            }
        };
        self.set_status(&gettext("Uploading profile photo…"));
        let result = functions::set_profile_photo(
            enums::InputChatPhoto::Static(types::InputChatPhotoStatic {
                photo: enums::InputFile::Local(types::InputFileLocal {
                    path: path.to_string_lossy().into_owned(),
                }),
            }),
            false,
            self.client_id(),
        )
        .await;
        drop(directory);
        self.finish();
        match result {
            Ok(()) => {
                self.set_status("");
                self.toast(&gettext("Profile photo updated"));
                self.refresh_avatar().await;
            }
            Err(error) => self.report_error(&error.message),
        }
    }
}

fn clear_list(list: &gtk::ListBox) {
    while let Some(child) = list.first_child() {
        list.remove(&child);
    }
}

fn audio_row(audio: &types::Audio) -> adw::ActionRow {
    let duration = crate::ui::media::format_duration(i64::from(audio.duration));
    let subtitle = if audio.performer.is_empty() {
        duration
    } else {
        format!("{} · {}", audio.performer, duration)
    };
    adw::ActionRow::builder()
        .title(if audio.title.is_empty() {
            &audio.file_name
        } else {
            &audio.title
        })
        .subtitle(subtitle)
        .use_markup(false)
        .title_lines(2)
        .build()
}
