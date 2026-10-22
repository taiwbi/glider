use std::cell::Cell;
use std::cell::RefCell;
use std::sync::OnceLock;

use glib::clone;
use gtk::gdk;
use gtk::gio;
use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;

use crate::model;
use crate::strings;
use crate::types::ChatId;
use crate::utils;

mod imp {
    use super::*;

    #[derive(Debug, Default)]
    pub(crate) struct Track {
        pub(super) title: RefCell<String>,
        pub(super) performer: RefCell<String>,
        pub(super) duration: Cell<i32>,
        pub(super) is_voice: Cell<bool>,
        pub(super) is_profile_audio: Cell<bool>,
        pub(super) audio_file_id: Cell<i32>,
        pub(super) cover_file_id: Cell<i32>,
        pub(super) cover_minithumbnail: RefCell<Option<String>>,
        pub(super) session: glib::WeakRef<model::ClientStateSession>,
        pub(super) chat_id: Cell<ChatId>,
        pub(super) message: RefCell<Option<model::Message>>,
        pub(super) path: RefCell<Option<String>>,
        pub(super) cover: RefCell<Option<gdk::Paintable>>,
        pub(super) cover_loaded: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Track {
        const NAME: &'static str = "PaplTrack";
        type Type = super::Track;
    }

    impl ObjectImpl for Track {
        fn properties() -> &'static [glib::ParamSpec] {
            static PROPERTIES: OnceLock<Vec<glib::ParamSpec>> = OnceLock::new();
            PROPERTIES.get_or_init(|| {
                vec![
                    glib::ParamSpecString::builder("title").read_only().build(),
                    glib::ParamSpecString::builder("performer")
                        .read_only()
                        .build(),
                    glib::ParamSpecString::builder("subtitle")
                        .read_only()
                        .build(),
                ]
            })
        }

        fn property(&self, _id: usize, pspec: &glib::ParamSpec) -> glib::Value {
            match pspec.name() {
                "title" => self.title.borrow().to_value(),
                "performer" => self.performer.borrow().to_value(),
                "subtitle" => self.obj().subtitle().to_value(),
                _ => unimplemented!(),
            }
        }
    }
}

glib::wrapper! {
    /// A single playable item in the [`MediaPlayer`](super::MediaPlayer) queue.
    pub(crate) struct Track(ObjectSubclass<imp::Track>);
}

impl Track {
    /// Builds a track from an audio (music) message.
    pub(crate) fn for_audio(message: &model::Message) -> Option<Self> {
        let tdlib::enums::MessageContent::MessageAudio(data) = message.content().0 else {
            return None;
        };
        let audio = data.audio;

        let obj = Self::from_audio(&audio, &message.chat_().session_());
        obj.fill_common(message);
        Some(obj)
    }

    pub(crate) fn for_profile_audio(
        audio: &tdlib::types::Audio,
        session: &model::ClientStateSession,
    ) -> Self {
        let obj = Self::from_audio(audio, session);
        obj.imp().is_profile_audio.set(true);
        obj
    }

    fn from_audio(audio: &tdlib::types::Audio, session: &model::ClientStateSession) -> Self {
        let obj: Self = glib::Object::new();
        let imp = obj.imp();
        imp.title.replace(if audio.title.is_empty() {
            audio.file_name.clone()
        } else {
            audio.title.clone()
        });
        imp.performer.replace(audio.performer.clone());
        imp.duration.set(audio.duration);
        imp.audio_file_id.set(audio.audio.id);
        imp.session.set(Some(session));
        if audio.audio.local.is_downloading_completed
            && std::path::Path::new(&audio.audio.local.path).exists()
        {
            imp.path.replace(Some(audio.audio.local.path.clone()));
        }
        if let Some(thumbnail) = &audio.album_cover_thumbnail {
            imp.cover_file_id.set(thumbnail.file.id);
        }
        imp.cover_minithumbnail.replace(
            audio
                .album_cover_minithumbnail
                .as_ref()
                .map(|m| m.data.clone()),
        );
        obj
    }

    pub(crate) fn same_source(&self, other: &Self) -> bool {
        let Some(session) = self.session() else {
            return false;
        };
        if other.session().as_ref() != Some(&session)
            || self.is_profile_audio() != other.is_profile_audio()
        {
            return false;
        }
        if self.is_profile_audio() {
            self.audio_file_id() == other.audio_file_id()
        } else {
            self.matches(other.chat_id(), other.message_id())
        }
    }

    pub(crate) fn is_profile_audio(&self) -> bool {
        self.imp().is_profile_audio.get()
    }

    /// Builds a track from a voice-note message.
    pub(crate) fn for_voice_note(message: &model::Message) -> Option<Self> {
        let tdlib::enums::MessageContent::MessageVoiceNote(data) = message.content().0 else {
            return None;
        };
        let voice_note = data.voice_note;

        let obj: Self = glib::Object::new();
        let imp = obj.imp();

        imp.title.replace(strings::message_content(message));
        imp.performer
            .replace(strings::message_sender(&message.sender(), false));
        imp.duration.set(voice_note.duration);
        imp.is_voice.set(true);
        imp.audio_file_id.set(voice_note.voice.id);

        obj.fill_common(message);

        Some(obj)
    }

    fn fill_common(&self, message: &model::Message) {
        let imp = self.imp();
        imp.session.set(Some(&message.chat_().session_()));
        imp.chat_id.set(message.chat_().id());
        imp.message.replace(Some(message.clone()));
    }

    pub(crate) fn title(&self) -> String {
        self.imp().title.borrow().clone()
    }

    pub(crate) fn performer(&self) -> String {
        self.imp().performer.borrow().clone()
    }

    pub(crate) fn subtitle(&self) -> String {
        let imp = self.imp();
        let performer = imp.performer.borrow();
        let duration = super::format_duration(imp.duration.get() as i64);
        if performer.is_empty() {
            duration
        } else {
            format!("{} · {}", performer, duration)
        }
    }

    pub(crate) fn duration(&self) -> i32 {
        self.imp().duration.get()
    }

    pub(crate) fn is_voice(&self) -> bool {
        self.imp().is_voice.get()
    }

    pub(crate) fn audio_file_id(&self) -> i32 {
        self.imp().audio_file_id.get()
    }

    pub(crate) fn session(&self) -> Option<model::ClientStateSession> {
        self.imp().session.upgrade()
    }

    pub(crate) fn chat_id(&self) -> ChatId {
        self.imp().chat_id.get()
    }

    pub(crate) fn message_id(&self) -> i64 {
        self.imp()
            .message
            .borrow()
            .as_ref()
            .map(model::Message::id)
            .unwrap_or(0)
    }

    pub(crate) fn path(&self) -> Option<String> {
        self.imp().path.borrow().clone()
    }

    pub(crate) fn set_path(&self, path: Option<String>) {
        self.imp().path.replace(path);
    }

    pub(crate) fn matches(&self, chat_id: ChatId, message_id: i64) -> bool {
        !self.is_profile_audio()
            && self.imp().chat_id.get() == chat_id
            && self
                .imp()
                .message
                .borrow()
                .as_ref()
                .map(model::Message::id)
                .unwrap_or(0)
                == message_id
    }

    /// The currently known cover paintable, if any has been loaded yet.
    pub(crate) fn cover(&self) -> Option<gdk::Paintable> {
        self.imp().cover.borrow().clone()
    }

    /// Loads the album cover, calling `on_ready` once a paintable is available.
    /// Serves the mini-thumbnail immediately and then the full cover once it is
    /// downloaded. Does nothing (beyond the mini-thumbnail) for voice notes.
    pub(crate) fn load_cover<F: Fn(gdk::Paintable) + 'static>(&self, on_ready: F) {
        let imp = self.imp();

        if let Some(cover) = imp.cover.borrow().clone() {
            on_ready(cover);
            return;
        }

        // Mini-thumbnail as an instant, low-resolution placeholder.
        if let Some(data) = imp.cover_minithumbnail.borrow().as_ref() {
            if let Ok(texture) =
                gdk::Texture::from_bytes(&glib::Bytes::from_owned(glib::base64_decode(data)))
            {
                let paintable: gdk::Paintable = texture.upcast();
                on_ready(paintable);
            }
        }

        let cover_file_id = imp.cover_file_id.get();
        if cover_file_id == 0 || imp.cover_loaded.get() {
            return;
        }
        let Some(session) = self.session() else {
            return;
        };

        imp.cover_loaded.set(true);
        utils::spawn(clone!(
            #[weak(rename_to = obj)]
            self,
            async move {
                let file = match session.download_file(cover_file_id).await {
                    Ok(file) => file,
                    Err(e) => {
                        log::warn!("Failed to download an album cover: {e:?}");
                        return;
                    }
                };

                let path = file.local.path;
                let result = gio::spawn_blocking(move || utils::decode_image_from_path(&path))
                    .await
                    .unwrap();

                match result {
                    Ok(texture) => {
                        let paintable: gdk::Paintable = texture.upcast();
                        obj.imp().cover.replace(Some(paintable.clone()));
                        on_ready(paintable);
                    }
                    Err(e) => log::warn!("Failed to decode an album cover: {e:?}"),
                }
            }
        ));
    }
}
