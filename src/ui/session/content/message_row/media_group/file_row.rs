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
        pub(super) player_handlers: RefCell<Vec<glib::SignalHandlerId>>,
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
        fn constructed(&self) {
            self.parent_constructed();
            self.obj().connect_player();
        }

        fn dispose(&self) {
            self.obj().disconnect_player();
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
                    self.sync_playback_state();

                    click.connect_released(clone!(#[weak(rename_to = obj)] self, move |_, _, _, _| {
                        obj.play_from_here();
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
                    self.sync_playback_state();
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

    fn connect_player(&self) {
        let player = ui::MediaPlayer::default();
        let mut handlers = Vec::new();

        handlers.push(player.connect_notify_local(
            Some("playing"),
            clone!(#[weak(rename_to = obj)] self, move |_, _| obj.sync_playback_state()),
        ));
        handlers.push(player.connect_notify_local(
            Some("position"),
            clone!(#[weak(rename_to = obj)] self, move |_, _| obj.sync_playback_state()),
        ));
        handlers.push(player.connect_current_changed(
            clone!(#[weak(rename_to = obj)] self, move |_| obj.sync_playback_state()),
        ));

        self.imp().player_handlers.replace(handlers);
    }

    fn disconnect_player(&self) {
        let player = ui::MediaPlayer::default();
        for handler in self.imp().player_handlers.take() {
            player.disconnect(handler);
        }
    }

    /// Plays this album track through the global player, then expands the queue
    /// with the rest of the chat's music.
    fn play_from_here(&self) {
        let imp = self.imp();
        let Some(message) = imp.message.upgrade() else {
            return;
        };
        let chat = message.chat_();
        let player = ui::MediaPlayer::default();

        if player.is_current(chat.id(), message.id()) {
            player.toggle();
            return;
        }

        let Some(track) = ui::Track::for_audio(&message) else {
            return;
        };
        if let Some(path) = imp.downloaded_path.borrow().clone() {
            if Path::new(&path).exists() {
                track.set_path(Some(path));
            }
        }
        player.play_tracks(vec![track], 0);

        utils::spawn(clone!(#[weak] player, async move {
            if let Ok(mut messages) = chat.search_audio_messages().await {
                messages.reverse();
                let tracks: Vec<ui::Track> =
                    messages.iter().filter_map(ui::Track::for_audio).collect();
                player.set_queue_keep_current(tracks);
            }
        }));
    }

    fn sync_playback_state(&self) {
        let imp = self.imp();
        if !imp.is_audio.get() {
            return;
        }

        let downloaded = imp
            .downloaded_path
            .borrow()
            .as_ref()
            .map(|path| Path::new(path).exists())
            .unwrap_or(false);
        if !downloaded {
            return;
        }

        let Some(message) = imp.message.upgrade() else {
            return;
        };
        let player = ui::MediaPlayer::default();
        let is_current = player.is_current(message.chat_().id(), message.id());
        let playing = is_current && player.is_playing();

        imp.status_indicator.set_icon_name(if playing {
            "media-playback-pause-symbolic"
        } else {
            "media-playback-start-symbolic"
        });

        if is_current {
            let position = player.property::<f64>("position") as i64;
            let duration = player.property::<f64>("duration") as i64;
            let total = if duration > 0 {
                duration
            } else {
                imp.duration.get() as i64
            };
            imp.subtitle_label.set_label(&format!(
                "{} / {}",
                format_duration(position),
                format_duration(total)
            ));
        } else {
            imp.subtitle_label
                .set_label(&format_duration(imp.duration.get() as i64));
        }
    }
}
