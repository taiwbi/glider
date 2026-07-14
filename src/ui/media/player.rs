use std::cell::Cell;
use std::cell::RefCell;
use std::sync::OnceLock;

use glib::clone;
use glib::subclass::Signal;
use gtk::gdk;
use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;

use super::Track;
use crate::types::ChatId;
use crate::ui::AudioPlayer;
use crate::utils;

/// Repeat behaviour of the queue.
pub(crate) const REPEAT_NONE: i32 = 0;
pub(crate) const REPEAT_ALL: i32 = 1;
pub(crate) const REPEAT_ONE: i32 = 2;

mod imp {
    use super::*;

    #[derive(Debug, Default)]
    pub(crate) struct MediaPlayer {
        /// The queue, always in the order tracks were added (e.g. chat order).
        /// Shuffle never reorders this — it only changes what `next()` picks.
        pub(super) queue: RefCell<Vec<Track>>,
        pub(super) current_index: Cell<usize>,
        pub(super) player: RefCell<Option<AudioPlayer>>,

        pub(super) has_track: Cell<bool>,
        pub(super) playing: Cell<bool>,
        pub(super) position: Cell<f64>,
        pub(super) duration: Cell<f64>,
        pub(super) title: RefCell<String>,
        pub(super) subtitle: RefCell<String>,
        pub(super) is_voice: Cell<bool>,
        pub(super) shuffle: Cell<bool>,
        pub(super) repeat: Cell<i32>,
        pub(super) cover: RefCell<Option<gdk::Paintable>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for MediaPlayer {
        const NAME: &'static str = "PaplMediaPlayer";
        type Type = super::MediaPlayer;
    }

    impl ObjectImpl for MediaPlayer {
        fn signals() -> &'static [Signal] {
            static SIGNALS: OnceLock<Vec<Signal>> = OnceLock::new();
            SIGNALS.get_or_init(|| vec![Signal::builder("current-changed").build()])
        }

        fn properties() -> &'static [glib::ParamSpec] {
            static PROPERTIES: OnceLock<Vec<glib::ParamSpec>> = OnceLock::new();
            PROPERTIES.get_or_init(|| {
                vec![
                    glib::ParamSpecBoolean::builder("has-track")
                        .read_only()
                        .build(),
                    glib::ParamSpecBoolean::builder("playing")
                        .read_only()
                        .build(),
                    glib::ParamSpecDouble::builder("position")
                        .read_only()
                        .build(),
                    glib::ParamSpecDouble::builder("duration")
                        .read_only()
                        .build(),
                    glib::ParamSpecString::builder("title").read_only().build(),
                    glib::ParamSpecString::builder("subtitle")
                        .read_only()
                        .build(),
                    glib::ParamSpecBoolean::builder("is-voice")
                        .read_only()
                        .build(),
                    glib::ParamSpecBoolean::builder("shuffle").build(),
                    glib::ParamSpecInt::builder("repeat").build(),
                    glib::ParamSpecObject::builder::<gdk::Paintable>("cover")
                        .read_only()
                        .build(),
                ]
            })
        }

        fn property(&self, _id: usize, pspec: &glib::ParamSpec) -> glib::Value {
            match pspec.name() {
                "has-track" => self.has_track.get().to_value(),
                "playing" => self.playing.get().to_value(),
                "position" => self.position.get().to_value(),
                "duration" => self.duration.get().to_value(),
                "title" => self.title.borrow().to_value(),
                "subtitle" => self.subtitle.borrow().to_value(),
                "is-voice" => self.is_voice.get().to_value(),
                "shuffle" => self.shuffle.get().to_value(),
                "repeat" => self.repeat.get().to_value(),
                "cover" => self.cover.borrow().to_value(),
                _ => unimplemented!(),
            }
        }

        fn set_property(&self, _id: usize, value: &glib::Value, pspec: &glib::ParamSpec) {
            match pspec.name() {
                "shuffle" => self.obj().set_shuffle(value.get().unwrap()),
                "repeat" => self.obj().set_repeat(value.get().unwrap()),
                _ => unimplemented!(),
            }
        }
    }
}

glib::wrapper! {
    /// Application-wide music/voice player. A single instance owns the GStreamer
    /// pipeline so playback continues while the user moves between chats and
    /// windows.
    pub(crate) struct MediaPlayer(ObjectSubclass<imp::MediaPlayer>);
}

thread_local! {
    static INSTANCE: MediaPlayer = glib::Object::new();
}

impl MediaPlayer {
    /// The single shared player instance.
    pub(crate) fn default() -> Self {
        INSTANCE.with(|player| player.clone())
    }

    // --- State accessors -------------------------------------------------

    pub(crate) fn has_track(&self) -> bool {
        self.imp().has_track.get()
    }

    pub(crate) fn is_playing(&self) -> bool {
        self.imp().playing.get()
    }

    pub(crate) fn is_voice(&self) -> bool {
        self.imp().is_voice.get()
    }

    pub(crate) fn current_track(&self) -> Option<Track> {
        let imp = self.imp();
        imp.queue.borrow().get(imp.current_index.get()).cloned()
    }

    /// The full queue, always in the order tracks were added (never reordered
    /// by shuffle). Used by the player dialog's playlist.
    pub(crate) fn tracks(&self) -> Vec<Track> {
        self.imp().queue.borrow().clone()
    }

    /// Index of the current track within [`tracks`](Self::tracks).
    pub(crate) fn current_index(&self) -> usize {
        self.imp().current_index.get()
    }

    pub(crate) fn is_current(&self, chat_id: ChatId, message_id: i64) -> bool {
        self.current_track()
            .map(|track| track.matches(chat_id, message_id))
            .unwrap_or(false)
    }

    // --- Queue control ---------------------------------------------------

    /// Replaces the queue with `tracks` and starts playing `start_index`.
    pub(crate) fn play_tracks(&self, tracks: Vec<Track>, start_index: usize) {
        if tracks.is_empty() {
            return;
        }
        let imp = self.imp();

        let start_index = start_index.min(tracks.len() - 1);
        imp.queue.replace(tracks);
        imp.current_index.set(start_index);
        self.load_current(true);
    }

    /// Replaces the queue while keeping the currently playing track (matched by
    /// chat/message id) uninterrupted. Used to lazily fill in the rest of a
    /// chat's music/voice notes after playback of a single track has already
    /// started.
    pub(crate) fn set_queue_keep_current(&self, mut tracks: Vec<Track>) {
        let Some(current) = self.current_track() else {
            self.play_tracks(tracks, 0);
            return;
        };
        if tracks.is_empty() {
            return;
        }

        let index = match tracks
            .iter()
            .position(|t| t.matches(current.chat_id(), current.message_id()))
        {
            Some(i) => {
                // Keep the already-loaded object (its path/cover are cached).
                tracks[i] = current;
                i
            }
            None => {
                tracks.insert(0, current);
                0
            }
        };

        let imp = self.imp();
        imp.queue.replace(tracks);
        imp.current_index.set(index);
        // Note: no load_current — playback of the current track continues.
        self.emit_by_name::<()>("current-changed", &[]);
    }

    /// Jumps to a specific position in the queue.
    pub(crate) fn play_index(&self, index: usize) {
        let imp = self.imp();
        if index >= imp.queue.borrow().len() {
            return;
        }
        imp.current_index.set(index);
        self.load_current(true);
    }

    pub(crate) fn toggle(&self) {
        let imp = self.imp();
        let Some(player) = imp.player.borrow().clone() else {
            // Nothing loaded yet but we have a queue: (re)start it.
            if self.has_track() {
                self.load_current(true);
            }
            return;
        };

        if player.is_playing() {
            player.pause();
        } else {
            player.play();
        }
        self.set_playing(player.is_playing());
    }

    pub(crate) fn next(&self) {
        self.advance(true);
    }

    pub(crate) fn previous(&self) {
        let imp = self.imp();

        // Restart the current track if we're more than a few seconds in.
        if imp.position.get() > 3.0 {
            self.seek_seconds(0.0);
            return;
        }

        let pos = imp.current_index.get();
        if pos == 0 {
            if imp.repeat.get() == REPEAT_ALL {
                let len = imp.queue.borrow().len();
                imp.current_index.set(len.saturating_sub(1));
            } else {
                self.seek_seconds(0.0);
                return;
            }
        } else {
            imp.current_index.set(pos - 1);
        }
        self.load_current(true);
    }

    /// Advances to the next track. `user` distinguishes an explicit skip from an
    /// automatic advance at end-of-track (which honours repeat-one).
    fn advance(&self, user: bool) {
        let imp = self.imp();

        if !user && imp.repeat.get() == REPEAT_ONE {
            self.seek_seconds(0.0);
            if let Some(player) = imp.player.borrow().clone() {
                player.play();
                self.set_playing(true);
            }
            return;
        }

        let len = imp.queue.borrow().len();
        if len == 0 {
            return;
        }

        if imp.shuffle.get() {
            // Non-destructive shuffle: the queue order never changes, we just
            // jump to a random other track each time.
            let pos = imp.current_index.get();
            let next = if len == 1 {
                0
            } else {
                loop {
                    let candidate = (glib::random_double() * len as f64) as usize;
                    let candidate = candidate.min(len - 1);
                    if candidate != pos {
                        break candidate;
                    }
                }
            };
            imp.current_index.set(next);
            self.load_current(true);
            return;
        }

        let pos = imp.current_index.get();
        if pos + 1 >= len {
            if imp.repeat.get() == REPEAT_ALL {
                imp.current_index.set(0);
            } else {
                // End of queue: stop at the last track.
                self.set_playing(false);
                self.set_position(0.0);
                if let Some(player) = imp.player.borrow().clone() {
                    player.pause();
                    player.seek(0);
                }
                return;
            }
        } else {
            imp.current_index.set(pos + 1);
        }
        self.load_current(true);
    }

    pub(crate) fn seek_fraction(&self, fraction: f64) {
        let duration = self.imp().duration.get();
        if duration > 0.0 {
            self.seek_seconds(fraction * duration);
        }
    }

    pub(crate) fn seek_seconds(&self, seconds: f64) {
        if let Some(player) = self.imp().player.borrow().clone() {
            player.seek((seconds * 1_000_000.0) as i64);
        }
        self.set_position(seconds);
    }

    /// Stops playback and clears the queue, hiding the now-playing UI.
    pub(crate) fn stop(&self) {
        let imp = self.imp();
        imp.player.replace(None);
        imp.queue.replace(Vec::new());
        imp.current_index.set(0);

        self.set_position(0.0);
        self.set_duration(0.0);
        self.set_playing(false);
        imp.cover.replace(None);
        self.notify("cover");

        imp.has_track.set(false);
        self.notify("has-track");
        self.emit_by_name::<()>("current-changed", &[]);
    }

    // --- Shuffle / repeat ------------------------------------------------

    /// Toggling shuffle never touches the queue order — it only changes what
    /// [`next`](Self::next) picks. The playlist view always shows the stable,
    /// chat-order queue regardless of this flag.
    pub(crate) fn set_shuffle(&self, shuffle: bool) {
        let imp = self.imp();
        if imp.shuffle.get() == shuffle {
            return;
        }
        imp.shuffle.set(shuffle);
        self.notify("shuffle");
    }

    pub(crate) fn set_repeat(&self, repeat: i32) {
        let imp = self.imp();
        let repeat = repeat.clamp(REPEAT_NONE, REPEAT_ONE);
        if imp.repeat.get() == repeat {
            return;
        }
        imp.repeat.set(repeat);
        self.notify("repeat");
    }

    pub(crate) fn cycle_repeat(&self) {
        self.set_repeat((self.imp().repeat.get() + 1) % 3);
    }

    // --- Internals -------------------------------------------------------

    /// Loads the current track's metadata, cover and audio file, then starts
    /// playback if `autoplay`.
    fn load_current(&self, autoplay: bool) {
        let imp = self.imp();

        let Some(track) = self.current_track() else {
            return;
        };

        imp.has_track.set(true);
        self.notify("has-track");

        imp.title.replace(track.title());
        self.notify("title");
        imp.subtitle.replace(track.performer());
        self.notify("subtitle");
        imp.is_voice.set(track.is_voice());
        self.notify("is-voice");

        self.set_duration(track.duration() as f64);
        self.set_position(0.0);

        // Cover
        imp.cover.replace(None);
        self.notify("cover");
        if !track.is_voice() {
            track.load_cover(clone!(
                #[weak(rename_to = obj)]
                self,
                #[strong]
                track,
                move |paintable| {
                    // Ignore late callbacks for a track we've moved past.
                    if obj.current_track().as_ref() == Some(&track) {
                        obj.imp().cover.replace(Some(paintable));
                        obj.notify("cover");
                    }
                }
            ));
        }

        self.emit_by_name::<()>("current-changed", &[]);

        // Audio file
        if let Some(path) = track.path().filter(|p| std::path::Path::new(p).exists()) {
            self.start_pipeline(&path, autoplay);
        } else {
            let file_id = track.audio_file_id();
            let Some(session) = track.session() else {
                return;
            };
            utils::spawn(clone!(
                #[weak(rename_to = obj)]
                self,
                #[strong]
                track,
                async move {
                    match session.download_file(file_id).await {
                        Ok(file) => {
                            if obj.current_track().as_ref() != Some(&track) {
                                return;
                            }
                            track.set_path(Some(file.local.path.clone()));
                            obj.start_pipeline(&file.local.path, autoplay);
                        }
                        Err(e) => log::warn!("Failed to download audio for playback: {e:?}"),
                    }
                }
            ));
        }
    }

    fn start_pipeline(&self, path: &str, autoplay: bool) {
        let imp = self.imp();

        let player = match AudioPlayer::new(path, 0) {
            Ok(player) => player,
            Err(e) => {
                log::warn!("Failed to create the audio pipeline: {e}");
                return;
            }
        };

        player.connect_position_updated(clone!(
            #[weak(rename_to = obj)]
            self,
            move |player, position| {
                obj.set_position(position as f64 / 1_000_000.0);
                let duration = player.duration();
                if duration > 0 {
                    obj.set_duration(duration as f64 / 1_000_000.0);
                }
            }
        ));

        player.connect_ended(clone!(
            #[weak(rename_to = obj)]
            self,
            move |_| obj.advance(false)
        ));

        player.connect_error(clone!(
            #[weak(rename_to = obj)]
            self,
            move |_| {
                // Drop the cached path so a retry re-downloads.
                if let Some(track) = obj.current_track() {
                    track.set_path(None);
                }
                obj.set_playing(false);
            }
        ));

        if autoplay {
            player.play();
        }
        self.set_playing(player.is_playing());
        imp.player.replace(Some(player));
    }

    fn set_playing(&self, playing: bool) {
        let imp = self.imp();
        if imp.playing.get() != playing {
            imp.playing.set(playing);
            self.notify("playing");
        }
    }

    fn set_position(&self, position: f64) {
        let imp = self.imp();
        if (imp.position.get() - position).abs() > f64::EPSILON {
            imp.position.set(position);
            self.notify("position");
        }
    }

    fn set_duration(&self, duration: f64) {
        let imp = self.imp();
        if (imp.duration.get() - duration).abs() > f64::EPSILON {
            imp.duration.set(duration);
            self.notify("duration");
        }
    }

    pub(crate) fn connect_current_changed<F: Fn(&Self) + 'static>(
        &self,
        f: F,
    ) -> glib::SignalHandlerId {
        self.connect_local("current-changed", true, move |values| {
            let obj = values[0].get::<Self>().unwrap();
            f(&obj);
            None
        })
    }
}
