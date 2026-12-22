pub(crate) mod player;
mod voice_note;
mod waveform;

use std::cell::Cell;
use std::cell::RefCell;
use std::path::Path;
use std::sync::OnceLock;

use gettextrs::gettext;
use glib::clone;
use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::CompositeTemplate;

pub(crate) use self::voice_note::MessageVoiceNote;
pub(crate) use self::waveform::VoiceNoteWaveform;
use crate::model;
use crate::model::FileTransferState;
use crate::ui;
use crate::ui::MessageBaseExt;
use crate::utils;

mod imp {
    use super::*;

    #[derive(Debug, Default, CompositeTemplate)]
    #[template(resource = "/app/drey/paper-plane/ui/session/content/message_row/audio/mod.ui")]
    pub(crate) struct MessageAudio {
        pub(super) handler_id: RefCell<Option<glib::SignalHandlerId>>,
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
        pub(super) album_cover_picture: TemplateChild<ui::MediaPreview>,
        #[template_child]
        pub(super) status_indicator: TemplateChild<ui::FileTransferButton>,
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
            let obj = self.obj();
            obj.connect_player();
            self.click.connect_released(clone!(
                #[weak]
                obj,
                move |_, _, _, _| {
                    if !obj.imp().status_indicator.handle_transfer() {
                        obj.play_from_here();
                    }
                }
            ));
            self.status_indicator.connect_ready_activated(clone!(
                #[weak]
                obj,
                move |_| obj.play_from_here()
            ));
            self.status_indicator.connect_transfer_changed(clone!(
                #[weak]
                obj,
                move |_| obj.sync_transfer()
            ));
        }

        fn dispose(&self) {
            self.obj().disconnect_player();
            if let Some(message) = self.message.upgrade() {
                if let Some(handler) = self.handler_id.take() {
                    message.disconnect(handler);
                }
            }
            self.status_indicator
                .set_transfer(None::<&model::FileTransfer>);
            self.album_cover_picture.reset();
            self.dispose_template();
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

        imp.message.set(Some(message));
        imp.status_indicator
            .set_transfer(None::<&model::FileTransfer>);
        imp.album_cover_picture.reset();
        imp.message_bubble.update_from_message(message, false);

        let handler_id = message.connect_content_notify(clone!(
            #[weak(rename_to = obj)]
            self,
            move |message| {
                obj.update_audio(message);
            }
        ));
        imp.handler_id.replace(Some(handler_id));
        self.update_audio(message);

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
            clone!(
                #[weak(rename_to = obj)]
                self,
                move |_, _| obj.sync_playback_state()
            ),
        ));
        handlers.push(player.connect_notify_local(
            Some("position"),
            clone!(
                #[weak(rename_to = obj)]
                self,
                move |_, _| obj.sync_playback_state()
            ),
        ));
        handlers.push(player.connect_current_changed(clone!(
            #[weak(rename_to = obj)]
            self,
            move |_| obj.sync_playback_state()
        )));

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

            imp.message_bubble.set_formatted_text(data.caption);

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

            self.try_load_album_cover(message);
            imp.status_indicator.set_file(message, &audio.audio);
            self.sync_transfer();
        }
    }

    fn sync_transfer(&self) {
        let imp = self.imp();
        let Some(transfer) = imp.status_indicator.transfer() else {
            return;
        };
        let ready = transfer.state() == FileTransferState::Downloaded;
        imp.downloaded_path
            .replace(ready.then(|| transfer.local_path()));
        imp.album_cover_picture.set_downloaded(ready);
        match transfer.state() {
            FileTransferState::Downloaded => self.sync_playback_state(),
            FileTransferState::Downloading
            | FileTransferState::Cancelling
            | FileTransferState::Uploading => {
                imp.time_label.set_label(&transfer.size_label());
            }
            _ => imp.time_label.set_label(&format!(
                "{} · {}",
                format_duration(imp.duration.get() as i64),
                transfer.size_label()
            )),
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
        let topic = message.forum_message_topic();
        let message_id = message.id();

        utils::spawn(clone!(
            #[weak]
            player,
            async move {
                if let Ok(mut messages) = chat.search_audio_in_topic(topic).await {
                    if !player.is_current(chat.id(), message_id) {
                        return;
                    }
                    messages.reverse();
                    let tracks: Vec<ui::Track> =
                        messages.iter().filter_map(ui::Track::for_audio).collect();
                    player.set_queue_keep_current(tracks);
                }
            }
        ));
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

        imp.status_indicator.set_ready_action(
            if playing {
                "media-playback-pause-symbolic"
            } else {
                "media-playback-start-symbolic"
            },
            &if playing {
                gettext("Pause")
            } else {
                gettext("Play")
            },
        );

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
            let has_cover = data.audio.album_cover_thumbnail.is_some()
                || data.audio.album_cover_minithumbnail.is_some();
            imp.album_cover_picture.set_visible(has_cover);
            if has_cover {
                imp.file_box.add_css_class("with-thumbnail");
            } else {
                imp.file_box.remove_css_class("with-thumbnail");
            }
            imp.album_cover_picture.show_thumbnail(
                data.audio.album_cover_thumbnail,
                data.audio.album_cover_minithumbnail,
                &message.chat_().session_(),
            );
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
