use std::cell::Cell;
use std::cell::RefCell;
use std::path::Path;
use std::sync::OnceLock;

use glib::clone;
use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::CompositeTemplate;

use super::format_duration;
use super::playback;
use super::player::AudioPlayer;
use super::waveform;
use super::FileStatus;
use crate::model;
use crate::ui;
use crate::ui::MessageBaseExt;
use crate::utils;

mod imp {
    use super::*;

    #[derive(Debug, Default, CompositeTemplate)]
    #[template(
        resource = "/app/drey/paper-plane/ui/session/content/message_row/audio/voice_note.ui"
    )]
    pub(crate) struct MessageVoiceNote {
        pub(super) handler_id: RefCell<Option<glib::SignalHandlerId>>,
        pub(super) message: glib::WeakRef<model::Message>,
        pub(super) player: RefCell<Option<AudioPlayer>>,
        pub(super) resume_position: Cell<i64>,
        pub(super) duration: Cell<i32>,
        pub(super) downloaded_path: RefCell<Option<String>>,
        #[template_child]
        pub(super) message_bubble: TemplateChild<ui::MessageBubble>,
        #[template_child]
        pub(super) click: TemplateChild<gtk::GestureClick>,
        #[template_child]
        pub(super) status_indicator: TemplateChild<ui::MessageDocumentStatusIndicator>,
        #[template_child]
        pub(super) waveform: TemplateChild<waveform::VoiceNoteWaveform>,
        #[template_child]
        pub(super) time_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub(super) listened_dot: TemplateChild<gtk::Label>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for MessageVoiceNote {
        const NAME: &'static str = "PaplMessageVoiceNote";
        type Type = super::MessageVoiceNote;
        type ParentType = ui::MessageBase;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for MessageVoiceNote {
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

            self.click.connect_released(clone!(#[weak] obj, move |_, _, _, _| {
                obj.toggle_playback();
            }));

            self.waveform
                .connect_seek_requested(clone!(#[weak] obj, move |_, fraction| {
                    obj.seek_to(fraction);
                }));
        }

        fn dispose(&self) {
            self.obj().stop_playback();
        }
    }

    impl WidgetImpl for MessageVoiceNote {}
    impl ui::MessageBaseImpl for MessageVoiceNote {}
}

glib::wrapper! {
    pub(crate) struct MessageVoiceNote(ObjectSubclass<imp::MessageVoiceNote>)
        @extends gtk::Widget, ui::MessageBase,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl ui::MessageBaseExt for MessageVoiceNote {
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
            imp.waveform.set_progress(0.0);
        }

        imp.message_bubble.update_from_message(message, false);

        let handler_id =
            message.connect_content_notify(clone!(#[weak(rename_to = obj)] self, move |message| {
                obj.update_voice_note(message);
            }));
        imp.handler_id.replace(Some(handler_id));

        imp.message.set(Some(message));
        self.update_voice_note(message);

        self.notify("message");
    }
}

impl MessageVoiceNote {
    fn update_voice_note(&self, message: &model::Message) {
        if let tdlib::enums::MessageContent::MessageVoiceNote(data) = message.content().0 {
            let imp = self.imp();

            let message_text = utils::parse_formatted_text(data.caption);
            imp.message_bubble.set_label(message_text);

            let voice_note = data.voice_note;

            imp.duration.set(voice_note.duration);
            imp.waveform.set_waveform(waveform::decode_waveform(
                &glib::base64_decode(&voice_note.waveform),
            ));
            imp.listened_dot
                .set_visible(!data.is_listened && !message.is_outgoing());

            if imp.player.borrow().is_none() {
                imp.time_label
                    .set_label(&format_duration(voice_note.duration as i64));
            }

            let file = voice_note.voice;
            if file.local.is_downloading_completed && Path::new(&file.local.path).exists() {
                imp.downloaded_path.replace(Some(file.local.path));
                imp.status_indicator.set_status(FileStatus::Downloaded);
                self.update_play_icon();
            } else {
                imp.downloaded_path.replace(None);
                imp.status_indicator
                    .set_status(FileStatus::Downloading(0.0));

                let session = message.chat_().session_();
                let file_id = file.id;
                utils::spawn(clone!(#[weak(rename_to = obj)] self, async move {
                    obj.download_voice_note(file_id, &session).await;
                }));
            }
        }
    }

    async fn download_voice_note(&self, file_id: i32, session: &model::ClientStateSession) {
        match session.download_file(file_id).await {
            Ok(file) => {
                let imp = self.imp();
                imp.downloaded_path.replace(Some(file.local.path));
                imp.status_indicator.set_status(FileStatus::Downloaded);
                self.update_play_icon();
            }
            Err(e) => {
                log::warn!("Failed to download a voice note: {e:?}");
            }
        }
    }

    fn toggle_playback(&self) {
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

        let Some(path) = imp.downloaded_path.borrow().clone() else {
            return;
        };
        let Some(message) = imp.message.upgrade() else {
            return;
        };

        if Path::new(&path).exists() {
            self.mark_listened(&message);
            self.start_playback(&path);
        } else if let tdlib::enums::MessageContent::MessageVoiceNote(data) = message.content().0 {
            // TDLib pruned the file from the local cache; re-download it.
            imp.downloaded_path.replace(None);

            let session = message.chat_().session_();
            let file_id = data.voice_note.voice.id;
            utils::spawn(clone!(#[weak(rename_to = obj)] self, async move {
                match session.download_file(file_id).await {
                    Ok(file) => {
                        obj.imp().downloaded_path.replace(Some(file.local.path.clone()));
                        obj.mark_listened(&message);
                        obj.start_playback(&file.local.path);
                    }
                    Err(e) => {
                        log::warn!("Failed to download a voice note: {e:?}");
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

            if position == 0 {
                imp.waveform.set_progress(0.0);
            }
        }
    }

    fn seek_to(&self, fraction: f64) {
        let imp = self.imp();

        if let Some(player) = imp.player.borrow().as_ref() {
            let duration = player.duration();
            let duration = if duration > 0 {
                duration
            } else {
                imp.duration.get() as i64 * 1_000_000
            };
            player.seek((fraction * duration as f64) as i64);
            imp.waveform.set_progress(fraction);
            return;
        }

        if imp.downloaded_path.borrow().is_some() {
            imp.resume_position
                .set((fraction * imp.duration.get() as f64 * 1_000_000.0) as i64);
            imp.waveform.set_progress(fraction);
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
        imp.time_label.set_label(&format!(
            "{} / {}",
            format_duration(elapsed),
            format_duration(imp.duration.get() as i64)
        ));

        let duration = player.duration();
        if duration > 0 {
            imp.waveform.set_progress(position as f64 / duration as f64);
        }
    }

    fn mark_listened(&self, message: &model::Message) {
        let imp = self.imp();

        if !imp.listened_dot.is_visible() {
            return;
        }
        imp.listened_dot.set_visible(false);

        let chat = message.chat_();
        let chat_id = chat.id();
        let message_id = message.id();
        let client_id = chat.session_().client_().id();
        utils::spawn(async move {
            if let Err(e) =
                tdlib::functions::open_message_content(chat_id, message_id, client_id).await
            {
                log::warn!("Failed to mark a voice note as listened: {e:?}");
            }
        });
    }
}
