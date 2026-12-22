use std::cell::Cell;
use std::cell::RefCell;
use std::sync::OnceLock;

use gettextrs::gettext;
use glib::clone;
use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::CompositeTemplate;

use super::format_duration;
use super::waveform;
use crate::model;
use crate::model::FileTransferState;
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
        pub(super) player_handlers: RefCell<Vec<glib::SignalHandlerId>>,
        pub(super) message: glib::WeakRef<model::Message>,
        pub(super) duration: Cell<i32>,
        #[template_child]
        pub(super) message_bubble: TemplateChild<ui::MessageBubble>,
        #[template_child]
        pub(super) click: TemplateChild<gtk::GestureClick>,
        #[template_child]
        pub(super) status_indicator: TemplateChild<ui::FileTransferButton>,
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

            self.click.connect_released(clone!(
                #[weak]
                obj,
                move |_, _, _, _| {
                    if !obj.imp().status_indicator.handle_transfer() {
                        obj.play_voice_note();
                    }
                }
            ));

            self.waveform.connect_seek_requested(clone!(
                #[weak]
                obj,
                move |_, fraction| {
                    obj.seek_to(fraction);
                }
            ));

            self.status_indicator.connect_ready_activated(clone!(
                #[weak]
                obj,
                move |_| obj.play_voice_note()
            ));
            self.status_indicator.connect_transfer_changed(clone!(
                #[weak]
                obj,
                move |_| obj.sync_transfer()
            ));
            obj.connect_player();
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
            self.dispose_template();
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
            imp.waveform.set_progress(0.0);
        }

        imp.status_indicator
            .set_transfer(None::<&model::FileTransfer>);
        imp.message_bubble.update_from_message(message, false);

        let handler_id = message.connect_content_notify(clone!(
            #[weak(rename_to = obj)]
            self,
            move |message| {
                obj.update_voice_note(message);
            }
        ));
        imp.handler_id.replace(Some(handler_id));

        imp.message.set(Some(message));
        self.update_voice_note(message);

        self.notify("message");
    }
}

impl MessageVoiceNote {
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

    fn update_voice_note(&self, message: &model::Message) {
        if let tdlib::enums::MessageContent::MessageVoiceNote(data) = message.content().0 {
            let imp = self.imp();

            imp.message_bubble.set_formatted_text(data.caption);

            let voice_note = data.voice_note;

            imp.duration.set(voice_note.duration);
            imp.waveform
                .set_waveform(waveform::decode_waveform(&glib::base64_decode(
                    &voice_note.waveform,
                )));
            imp.listened_dot
                .set_visible(!data.is_listened && !message.is_outgoing());

            imp.time_label
                .set_label(&format_duration(voice_note.duration as i64));

            imp.status_indicator.set_file(message, &voice_note.voice);
            self.sync_transfer();
        }
    }

    fn sync_transfer(&self) {
        let imp = self.imp();
        let Some(transfer) = imp.status_indicator.transfer() else {
            return;
        };
        let ready = transfer.state() == FileTransferState::Downloaded;
        if ready {
            self.sync_playback_state();
        } else if matches!(
            transfer.state(),
            FileTransferState::Downloading
                | FileTransferState::Cancelling
                | FileTransferState::Uploading
        ) {
            imp.time_label.set_label(&transfer.size_label());
        } else {
            imp.time_label
                .set_label(&format_duration(imp.duration.get() as i64));
        }
    }

    fn play_voice_note(&self) {
        let imp = self.imp();
        let Some(message) = imp.message.upgrade() else {
            return;
        };
        let player = ui::MediaPlayer::default();

        if player.is_current(message.chat_().id(), message.id()) {
            player.toggle();
            return;
        }

        if let Some(path) = imp.status_indicator.ready_path() {
            self.start_voice_playback(&message, &path);
        }
    }

    fn start_voice_playback(&self, message: &model::Message, path: &str) {
        self.mark_listened(message);

        let Some(track) = ui::Track::for_voice_note(message) else {
            return;
        };
        track.set_path(Some(path.to_owned()));

        let chat = message.chat_();
        let player = ui::MediaPlayer::default();
        player.play_tracks(vec![track], 0);
        let topic = message.forum_message_topic();
        let message_id = message.id();

        // Expand the queue with the rest of the chat's voice notes so playback
        // automatically continues to the next one on end, skipping over any
        // other message types (including music) in between.
        utils::spawn(clone!(
            #[weak]
            player,
            async move {
                if let Ok(mut messages) = chat.search_voice_notes_in_topic(topic).await {
                    if !player.is_current(chat.id(), message_id) {
                        return;
                    }
                    messages.reverse();
                    let tracks: Vec<ui::Track> = messages
                        .iter()
                        .filter_map(ui::Track::for_voice_note)
                        .collect();
                    player.set_queue_keep_current(tracks);
                }
            }
        ));
    }

    fn seek_to(&self, fraction: f64) {
        let imp = self.imp();
        let Some(message) = imp.message.upgrade() else {
            return;
        };
        let player = ui::MediaPlayer::default();

        if player.is_current(message.chat_().id(), message.id()) {
            player.seek_fraction(fraction);
            imp.waveform.set_progress(fraction);
        }
    }

    /// Reflects the global player state on this row when it owns the current
    /// track: the play/pause icon, the waveform progress and the time label.
    fn sync_playback_state(&self) {
        let imp = self.imp();
        if !imp
            .status_indicator
            .transfer()
            .is_some_and(|t| t.state() == FileTransferState::Downloaded)
        {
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
            let position = player.property::<f64>("position");
            let duration = player
                .property::<f64>("duration")
                .max(imp.duration.get() as f64);
            imp.time_label.set_label(&format!(
                "{} / {}",
                format_duration(position as i64),
                format_duration(imp.duration.get() as i64)
            ));
            if duration > 0.0 {
                imp.waveform
                    .set_progress((position / duration).clamp(0.0, 1.0));
            }
        } else {
            imp.time_label
                .set_label(&format_duration(imp.duration.get() as i64));
            imp.waveform.set_progress(0.0);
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
