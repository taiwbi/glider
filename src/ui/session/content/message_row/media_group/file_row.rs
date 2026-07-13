use std::cell::Cell;
use std::cell::RefCell;
use std::path::Path;

use adw::subclass::prelude::*;
use glib::clone;
use gtk::gdk;
use gtk::gio;
use gtk::glib;
use gtk::prelude::*;
use gtk::CompositeTemplate;

use super::super::audio::format_duration;
use super::super::audio::playback;
use super::super::audio::player::AudioPlayer;
use super::super::document::file_status::FileStatus;
use crate::model;
use crate::ui;
use crate::utils;

mod imp {
    use super::*;

    #[derive(Debug, Default, CompositeTemplate)]
    #[template(
        resource = "/app/drey/paper-plane/ui/session/content/message_row/media_group/file_row.ui"
    )]
    pub(crate) struct AlbumFileRow {
        pub(super) message: glib::WeakRef<model::Message>,
        pub(super) handler_id: RefCell<Option<glib::SignalHandlerId>>,
        pub(super) status_handler_id: RefCell<Option<glib::SignalHandlerId>>,
        pub(super) player: RefCell<Option<AudioPlayer>>,
        pub(super) resume_position: Cell<i64>,
        pub(super) duration: Cell<i32>,
        pub(super) is_audio: Cell<bool>,
        pub(super) downloaded_path: RefCell<Option<String>>,
        #[template_child]
        pub(super) file_box: TemplateChild<gtk::Box>,
        #[template_child]
        pub(super) click: TemplateChild<gtk::GestureClick>,
        #[template_child]
        pub(super) thumbnail_picture: TemplateChild<gtk::Picture>,
        #[template_child]
        pub(super) status_indicator: TemplateChild<ui::MessageDocumentStatusIndicator>,
        #[template_child]
        pub(super) title_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub(super) performer_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub(super) subtitle_label: TemplateChild<gtk::Label>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for AlbumFileRow {
        const NAME: &'static str = "PaplAlbumFileRow";
        type Type = super::AlbumFileRow;
        type ParentType = adw::Bin;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for AlbumFileRow {
        fn dispose(&self) {
            self.obj().stop_playback();
        }
    }

    impl WidgetImpl for AlbumFileRow {}
    impl BinImpl for AlbumFileRow {}
}

glib::wrapper! {
    pub(crate) struct AlbumFileRow(ObjectSubclass<imp::AlbumFileRow>)
        @extends gtk::Widget, adw::Bin,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for AlbumFileRow {
    fn default() -> Self {
        Self::new()
    }
}

impl AlbumFileRow {
    pub(crate) fn new() -> Self {
        glib::Object::new()
    }

    pub(crate) fn set_message(&self, message: &model::Message) {
        let imp = self.imp();

        if let Some(old_message) = imp.message.upgrade() {
            if let Some(handler_id) = imp.handler_id.take() {
                old_message.disconnect(handler_id);
            }
            self.stop_playback();
            imp.resume_position.set(0);
            imp.downloaded_path.replace(None);
        }

        imp.message.set(Some(message));

        let handler_id =
            message.connect_content_notify(clone!(#[weak(rename_to = obj)] self, move |message| {
                obj.update_content(message);
            }));
        imp.handler_id.replace(Some(handler_id));

        self.update_content(message);
    }

    fn update_content(&self, message: &model::Message) {
        let imp = self.imp();
        let session = message.chat_().session_();

        match message.content().0 {
            tdlib::enums::MessageContent::MessageAudio(data) => {
                imp.is_audio.set(true);

                let audio = data.audio;

                let title = if audio.title.is_empty() {
                    &audio.file_name
                } else {
                    &audio.title
                };
                imp.title_label.set_label(title);

                imp.performer_label.set_visible(!audio.performer.is_empty());
                imp.performer_label.set_label(&audio.performer);

                imp.duration.set(audio.duration);

                self.set_thumbnail(
                    audio.album_cover_thumbnail,
                    audio.album_cover_minithumbnail,
                    &session,
                );
                self.update_status(audio.audio, session);
            }
            tdlib::enums::MessageContent::MessageDocument(data) => {
                imp.is_audio.set(false);

                imp.title_label.set_label(&data.document.file_name);
                imp.performer_label.set_visible(false);

                self.set_thumbnail(data.document.thumbnail, data.document.minithumbnail, &session);
                self.update_status(data.document.document, session);
            }
            _ => {}
        }
    }

    fn update_status(
        &self,
        file: tdlib::types::File,
        session: model::ClientStateSession,
    ) -> FileStatus {
        let status = FileStatus::from(&file);

        let size = file.size.max(file.expected_size) as u64;

        if status == FileStatus::Downloaded {
            self.imp()
                .downloaded_path
                .replace(Some(file.local.path.clone()));
        }

        self.update_subtitle_label(status, size);
        self.update_button(file, session, status);

        status
    }

    fn update_button(
        &self,
        file: tdlib::types::File,
        session: model::ClientStateSession,
        status: FileStatus,
    ) {
        let imp = self.imp();
        let click = &*imp.click;
        let file_id = file.id;

        let handler_id = match status {
            FileStatus::Downloading(_) | FileStatus::Uploading(_) => {
                imp.status_indicator.set_status(status);
                return;
            }
            FileStatus::CanBeDownloaded => {
                imp.status_indicator.set_status(status);

                // Download file
                click.connect_released(clone!(#[weak(rename_to = obj)] self, #[weak] session, move |click, _, _, _| {
                    session.download_file_with_updates(file_id, clone!(#[weak] obj, #[weak] session, move |file| {
                        obj.update_status(file, session);
                    }));

                    let imp = obj.imp();

                    imp.status_indicator.set_status(FileStatus::Downloading(0.0));
                    let handler_id = click.connect_released(clone!(#[weak] session, move |_, _, _, _| {
                        session.cancel_download_file(file_id);
                    }));
                    if let Some(handler_id) = imp.status_handler_id.replace(Some(handler_id)) {
                        click.disconnect(handler_id);
                    }
                }))
            }
            FileStatus::Downloaded => {
                imp.status_indicator.set_status(status);

                if imp.is_audio.get() {
                    self.update_play_icon();

                    let path = file.local.path;
                    click.connect_released(clone!(#[weak(rename_to = obj)] self, #[weak] session, move |_, _, _, _| {
                        obj.toggle_playback(file_id, &path, &session);
                    }))
                } else {
                    // Open file
                    if imp.thumbnail_picture.file().is_some() {
                        imp.status_indicator.set_visible(false);
                    }
                    let gio_file = gio::File::for_path(&file.local.path);
                    click.connect_released(move |_, _, _, _| {
                        if let Err(err) = gio::AppInfo::launch_default_for_uri(
                            &gio_file.uri(),
                            gio::AppLaunchContext::NONE,
                        ) {
                            log::error!("Error: {}", err);
                        }
                    })
                }
            }
        };

        if let Some(handler_id) = imp.status_handler_id.replace(Some(handler_id)) {
            click.disconnect(handler_id);
        }
    }

    fn update_subtitle_label(&self, status: FileStatus, size: u64) {
        let imp = self.imp();

        match status {
            FileStatus::Downloading(progress) | FileStatus::Uploading(progress) => {
                let downloaded = glib::format_size((size as f64 * progress) as u64);
                let full_size = glib::format_size(size);

                imp.subtitle_label
                    .set_label(&format!("{downloaded} / {full_size}"));
            }
            FileStatus::CanBeDownloaded => {
                if imp.is_audio.get() {
                    imp.subtitle_label.set_label(&format!(
                        "{} · {}",
                        format_duration(imp.duration.get() as i64),
                        glib::format_size(size)
                    ));
                } else {
                    imp.subtitle_label.set_label(&glib::format_size(size));
                }
            }
            FileStatus::Downloaded => {
                if imp.is_audio.get() {
                    if imp.player.borrow().is_none() {
                        imp.subtitle_label
                            .set_label(&format_duration(imp.duration.get() as i64));
                    }
                } else {
                    imp.subtitle_label.set_label(&glib::format_size(size));
                }
            }
        }
    }

    fn set_thumbnail(
        &self,
        thumbnail: Option<tdlib::types::Thumbnail>,
        minithumbnail: Option<tdlib::types::Minithumbnail>,
        session: &model::ClientStateSession,
    ) {
        let imp = self.imp();

        if let Some(thumbnail) = thumbnail {
            imp.status_indicator.set_masked(false);
            imp.thumbnail_picture.set_visible(true);
            imp.file_box.add_css_class("with-thumbnail");

            if thumbnail.file.local.is_downloading_completed {
                imp.thumbnail_picture
                    .set_filename(Some(&thumbnail.file.local.path));
            } else {
                if let Some(minithumbnail) = minithumbnail {
                    let minithumbnail = gdk::Texture::from_bytes(&glib::Bytes::from_owned(
                        glib::base64_decode(&minithumbnail.data),
                    ))
                    .unwrap();
                    imp.thumbnail_picture.set_paintable(Some(&minithumbnail));
                }

                utils::spawn(clone!(#[weak(rename_to = obj)] self, #[weak] session, async move {
                    if let Ok(file) = session.download_file(thumbnail.file.id).await {
                        obj.imp()
                            .thumbnail_picture
                            .set_filename(Some(&file.local.path));
                    }
                }));
            }
        } else {
            imp.status_indicator.set_masked(true);
            imp.thumbnail_picture.set_visible(false);
            imp.thumbnail_picture.set_paintable(gdk::Paintable::NONE);
            imp.file_box.remove_css_class("with-thumbnail");
        }
    }

    fn toggle_playback(&self, file_id: i32, path: &str, session: &model::ClientStateSession) {
        let imp = self.imp();

        if let Some(player) = imp.player.borrow().as_ref() {
            if player.is_playing() {
                player.pause();
            } else {
                playback::grab(
                    self,
                    clone!(#[weak(rename_to = obj)] self, move || obj.stop_playback()),
                );
                player.play();
            }
            self.update_play_icon();
            return;
        }

        if Path::new(path).exists() {
            self.start_playback(path);
        } else {
            // TDLib pruned the file from the local cache; re-download it.
            imp.downloaded_path.replace(None);
            utils::spawn(clone!(#[weak(rename_to = obj)] self, #[weak] session, async move {
                match session.download_file(file_id).await {
                    Ok(file) => {
                        obj.imp().downloaded_path.replace(Some(file.local.path.clone()));
                        obj.start_playback(&file.local.path);
                    }
                    Err(e) => {
                        log::warn!("Failed to download an audio file: {e:?}");
                    }
                }
            }));
        }
    }

    fn start_playback(&self, path: &str) {
        let imp = self.imp();

        playback::grab(
            self,
            clone!(#[weak(rename_to = obj)] self, move || obj.stop_playback()),
        );

        let player = match AudioPlayer::new(path, imp.resume_position.get()) {
            Ok(player) => player,
            Err(e) => {
                log::warn!("Failed to create an audio player: {e}");
                return;
            }
        };

        player.connect_position_updated(clone!(#[weak(rename_to = obj)] self, move |player, position| {
            obj.update_playing_time(player, position);
        }));

        player.connect_ended(clone!(#[weak(rename_to = obj)] self, move |_| {
            obj.stop_playback();
        }));

        player.connect_error(clone!(#[weak(rename_to = obj)] self, move |_| {
            obj.imp().downloaded_path.replace(None);
            obj.stop_playback();
        }));

        player.play();
        imp.player.replace(Some(player));
        self.update_play_icon();
    }

    fn stop_playback(&self) {
        let imp = self.imp();

        if let Some(player) = imp.player.take() {
            let position = if player.is_ended() { 0 } else { player.position() };
            imp.resume_position.set(position);

            playback::release(self);

            self.update_play_icon();
            imp.subtitle_label
                .set_label(&format_duration(imp.duration.get() as i64));
        }
    }

    fn update_play_icon(&self) {
        let imp = self.imp();

        let is_playing = imp
            .player
            .borrow()
            .as_ref()
            .map(|player| player.is_playing())
            .unwrap_or_default();

        imp.status_indicator.set_icon_name(if is_playing {
            "media-playback-pause-symbolic"
        } else {
            "media-playback-start-symbolic"
        });
    }

    fn update_playing_time(&self, player: &AudioPlayer, position: i64) {
        let imp = self.imp();

        let elapsed = position / i64::pow(10, 6);
        let duration = player.duration();
        let total = if duration > 0 {
            duration / i64::pow(10, 6)
        } else {
            imp.duration.get() as i64
        };

        imp.subtitle_label.set_label(&format!(
            "{} / {}",
            format_duration(elapsed),
            format_duration(total)
        ));
    }
}
