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
        pub(super) player_handlers: RefCell<Vec<glib::SignalHandlerId>>,
        pub(super) message: glib::WeakRef<model::Message>,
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

        fn constructed(&self) {
            self.parent_constructed();
            self.obj().connect_player();
        }

        fn dispose(&self) {
            self.obj().disconnect_player();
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
    /// Keeps this row's play icon and time label in sync with the global player.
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
                self.sync_playback_state();

                click.connect_released(clone!(#[weak(rename_to = obj)] self, move |_, _, _, _| {
                    obj.play_from_here();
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
                self.sync_playback_state();
            }
        }
    }

    /// Starts playing this track through the global player, then expands the
    /// queue with the rest of the chat's music.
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

    /// Reflects the global player state (this track playing/paused, elapsed
    /// time) on the row. Only touches the UI while the file is downloaded, so it
    /// never clobbers download progress indicators.
    fn sync_playback_state(&self) {
        let imp = self.imp();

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
            imp.time_label.set_label(&format!(
                "{} / {}",
                format_duration(position),
                format_duration(total)
            ));
        } else {
            imp.time_label
                .set_label(&format_duration(imp.duration.get() as i64));
        }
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
