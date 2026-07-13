pub(super) mod playback;
pub(crate) mod player;
mod voice_note;
mod waveform;

use std::cell::Cell;
use std::cell::RefCell;
use std::path::Path;
use std::sync::OnceLock;

use glib::clone;
use gtk::gdk;
use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::CompositeTemplate;

pub(crate) use self::voice_note::MessageVoiceNote;
pub(crate) use self::waveform::VoiceNoteWaveform;
use self::player::AudioPlayer;
use super::document::file_status::FileStatus;
use crate::model;
use crate::ui;
use crate::ui::MessageBaseExt;
use crate::utils;

mod imp {
    use super::*;

    #[derive(Debug, Default, CompositeTemplate)]
    #[template(resource = "/app/drey/paper-plane/ui/session/content/message_row/audio/mod.ui")]
    pub(crate) struct MessageAudio {
        pub(super) handler_id: RefCell<Option<glib::SignalHandlerId>>,
        pub(super) status_handler_id: RefCell<Option<glib::SignalHandlerId>>,
        pub(super) message: glib::WeakRef<model::Message>,
        pub(super) player: RefCell<Option<AudioPlayer>>,
        pub(super) resume_position: Cell<i64>,
        pub(super) duration: Cell<i32>,
        pub(super) downloaded_path: RefCell<Option<String>>,
        #[template_child]
        pub(super) message_bubble: TemplateChild<ui::MessageBubble>,
        #[template_child]
        pub(super) file_box: TemplateChild<gtk::Box>,
        #[template_child]
        pub(super) click: TemplateChild<gtk::GestureClick>,
        #[template_child]
        pub(super) album_cover_picture: TemplateChild<gtk::Picture>,
        #[template_child]
        pub(super) status_indicator: TemplateChild<ui::MessageDocumentStatusIndicator>,
        #[template_child]
        pub(super) title_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub(super) performer_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub(super) time_label: TemplateChild<gtk::Label>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for MessageAudio {
        const NAME: &'static str = "PaplMessageAudio";
        type Type = super::MessageAudio;
        type ParentType = ui::MessageBase;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for MessageAudio {
        fn properties() -> &'static [glib::ParamSpec] {
            static PROPERTIES: OnceLock<Vec<glib::ParamSpec>> = OnceLock::new();
            PROPERTIES.get_or_init(|| {
                vec![glib::ParamSpecObject::builder::<glib::Object>("message")
                    .explicit_notify()
                    .build()]
            })
        }

        fn set_property(&self, _id: usize, value: &glib::Value, pspec: &glib::ParamSpec) {
            let obj = self.obj();

            match pspec.name() {
                "message" => obj.set_message(value.get().unwrap()),
                _ => unimplemented!(),
            }
        }

        fn property(&self, _id: usize, pspec: &glib::ParamSpec) -> glib::Value {
            match pspec.name() {
                "message" => self.message.upgrade().to_value(),
                _ => unimplemented!(),
            }
        }

        fn dispose(&self) {
            self.obj().stop_playback();
        }
    }

    impl WidgetImpl for MessageAudio {}
    impl ui::MessageBaseImpl for MessageAudio {}
}

glib::wrapper! {
    pub(crate) struct MessageAudio(ObjectSubclass<imp::MessageAudio>)
        @extends gtk::Widget, ui::MessageBase,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl ui::MessageBaseExt for MessageAudio {
    type Message = model::Message;

    fn set_message(&self, message: &Self::Message) {
        let imp = self.imp();

        let old_message = imp.message.upgrade();
        if old_message.as_ref() == Some(message) {
            return;
        }

        if let Some(old_message) = old_message {
            if let Some(handler_id) = imp.handler_id.take() {
                old_message.disconnect(handler_id);
            }
            self.stop_playback();
            imp.resume_position.set(0);
            imp.downloaded_path.replace(None);
        }

        imp.message_bubble.update_from_message(message, false);

        let handler_id =
            message.connect_content_notify(clone!(#[weak(rename_to = obj)] self, move |message| {
                obj.update_audio(message);
            }));
        imp.handler_id.replace(Some(handler_id));
        self.update_audio(message);

        imp.message.set(Some(message));
        self.notify("message");
    }
}

impl MessageAudio {
    fn update_audio(&self, message: &model::Message) {
        if let tdlib::enums::MessageContent::MessageAudio(data) = message.content().0 {
            let imp = self.imp();

            let message_text = utils::parse_formatted_text(data.caption);
            imp.message_bubble.set_label(message_text);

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

            let session = message.chat_().session_();

            self.try_load_album_cover(message);
            self.update_status(audio.audio, session);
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

        self.update_time_label(status, size);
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
                self.update_play_icon();

                let path = file.local.path;
                click.connect_released(clone!(#[weak(rename_to = obj)] self, #[weak] session, move |_, _, _, _| {
                    obj.toggle_playback(file_id, &path, &session);
                }))
            }
        };

        if let Some(handler_id) = imp.status_handler_id.replace(Some(handler_id)) {
            click.disconnect(handler_id);
        }
    }

    fn update_time_label(&self, status: FileStatus, size: u64) {
        let imp = self.imp();

        match status {
            FileStatus::Downloading(progress) | FileStatus::Uploading(progress) => {
                let downloaded = glib::format_size((size as f64 * progress) as u64);
                let full_size = glib::format_size(size);

                imp.time_label
                    .set_label(&format!("{downloaded} / {full_size}"));
            }
            FileStatus::CanBeDownloaded => {
                imp.time_label.set_label(&format!(
                    "{} · {}",
                    format_duration(imp.duration.get() as i64),
                    glib::format_size(size)
                ));
            }
            FileStatus::Downloaded => {
                if imp.player.borrow().is_none() {
                    imp.time_label
                        .set_label(&format_duration(imp.duration.get() as i64));
                }
            }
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
            imp.time_label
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

        imp.time_label.set_label(&format!(
            "{} / {}",
            format_duration(elapsed),
            format_duration(total)
        ));
    }

    fn try_load_album_cover(&self, message: &model::Message) {
        if let tdlib::enums::MessageContent::MessageAudio(data) = message.content().0 {
            let imp = self.imp();
            if let Some(thumbnail) = data.audio.album_cover_thumbnail {
                imp.status_indicator.set_masked(false);
                imp.album_cover_picture.set_visible(true);
                imp.file_box.add_css_class("with-thumbnail");
                if thumbnail.file.local.is_downloading_completed {
                    imp.album_cover_picture
                        .set_filename(Some(&thumbnail.file.local.path));
                } else {
                    if let Some(minithumbnail) = data.audio.album_cover_minithumbnail {
                        let minithumbnail = gdk::Texture::from_bytes(&glib::Bytes::from_owned(
                            glib::base64_decode(&minithumbnail.data),
                        ))
                        .unwrap();
                        imp.album_cover_picture
                            .set_paintable(Some(&minithumbnail));
                    }

                    let session = message.chat_().session_();
                    utils::spawn(clone!(#[weak(rename_to = obj)] self, async move {
                        if let Ok(file) = session.download_file(thumbnail.file.id).await
                        {
                            obj.imp()
                                .album_cover_picture
                                .set_filename(Some(&file.local.path));
                        }
                    }));
                }
            } else {
                imp.status_indicator.set_masked(true);
                imp.album_cover_picture.set_visible(false);
                imp.album_cover_picture.set_paintable(gdk::Paintable::NONE);
            }
        }
    }
}

pub(super) fn format_duration(time: i64) -> String {
    let seconds = time % 60;
    let minutes = (time % (60 * 60)) / 60;
    let hours = time / (60 * 60);

    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}
