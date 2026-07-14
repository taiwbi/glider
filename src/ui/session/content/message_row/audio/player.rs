use std::cell::Cell;
use std::cell::OnceCell;
use std::cell::RefCell;
use std::sync::OnceLock;
use std::time::Duration;

use glib::clone;
use glib::subclass::Signal;
use gst::prelude::*;
use gtk::glib;
use gtk::subclass::prelude::*;

mod imp {
    use super::*;

    #[derive(Debug, Default)]
    pub(crate) struct AudioPlayer {
        pub(super) playbin: OnceCell<gst::Element>,
        pub(super) bus_watch: RefCell<Option<gst::bus::BusWatchGuard>>,
        pub(super) tick_id: RefCell<Option<glib::SourceId>>,
        pub(super) pending_seek: Cell<Option<i64>>,
        pub(super) is_playing: Cell<bool>,
        pub(super) is_ended: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for AudioPlayer {
        const NAME: &'static str = "PaplAudioPlayer";
        type Type = super::AudioPlayer;
    }

    impl ObjectImpl for AudioPlayer {
        fn signals() -> &'static [Signal] {
            static SIGNALS: OnceLock<Vec<Signal>> = OnceLock::new();
            SIGNALS.get_or_init(|| {
                vec![
                    Signal::builder("position-updated")
                        .param_types([i64::static_type()])
                        .build(),
                    Signal::builder("ended").build(),
                    Signal::builder("error").build(),
                ]
            })
        }

        fn dispose(&self) {
            self.obj().shutdown();
        }
    }
}

glib::wrapper! {
    /// Plays a local audio file through a bare `playbin` pipeline.
    pub(crate) struct AudioPlayer(ObjectSubclass<imp::AudioPlayer>);
}

impl AudioPlayer {
    pub(crate) fn new(path: &str, resume_position: i64) -> anyhow::Result<Self> {
        let obj: Self = glib::Object::new();
        let imp = obj.imp();

        let playbin = gst::ElementFactory::make("playbin").build()?;
        playbin.set_property("uri", glib::filename_to_uri(path, None)?);
        // Audio only: never decode embedded album art as a video stream.
        playbin.set_property_from_str("flags", "audio+soft-volume");

        // Play at full volume. Some PulseAudio setups otherwise restore a
        // previously-saved per-stream volume (often 0) the first time the app
        // opens an output stream, which looked like "the app was muted".
        playbin.set_property("volume", 1.0_f64);
        playbin.set_property("mute", false);

        // Route through a PulseAudio sink tagged as a music stream so the
        // volume is managed per-stream and never touches the app's global
        // volume. Falls back to playbin's default sink on non-Pulse systems.
        if let Ok(pulsesink) = gst::ElementFactory::make("pulsesink").build() {
            let props = gst::Structure::builder("properties")
                .field("media.role", "music")
                .build();
            pulsesink.set_property("stream-properties", &props);
            pulsesink.set_property("volume", 1.0_f64);
            pulsesink.set_property("mute", false);
            playbin.set_property("audio-sink", &pulsesink);
        }

        let bus = playbin.bus().expect("playbin has no bus");
        let watch = bus.add_watch_local(clone!(
            #[weak]
            obj,
            #[upgrade_or]
            glib::ControlFlow::Break,
            move |_, message| {
                obj.handle_bus_message(message);
                glib::ControlFlow::Continue
            }
        ))?;
        imp.bus_watch.replace(Some(watch));

        if resume_position > 0 {
            imp.pending_seek.set(Some(resume_position));
        }
        imp.playbin.set(playbin).unwrap();

        Ok(obj)
    }

    pub(crate) fn play(&self) {
        let imp = self.imp();
        let Some(playbin) = imp.playbin.get() else {
            return;
        };

        if playbin.set_state(gst::State::Playing).is_err() {
            log::warn!("Failed to set the audio pipeline to playing");
            self.emit_by_name::<()>("error", &[]);
            return;
        }

        imp.is_ended.set(false);
        imp.is_playing.set(true);
        self.start_tick();
    }

    pub(crate) fn pause(&self) {
        let imp = self.imp();
        let Some(playbin) = imp.playbin.get() else {
            return;
        };

        let _ = playbin.set_state(gst::State::Paused);
        imp.is_playing.set(false);
        self.stop_tick();
    }

    pub(crate) fn is_playing(&self) -> bool {
        self.imp().is_playing.get()
    }

    pub(crate) fn is_ended(&self) -> bool {
        self.imp().is_ended.get()
    }

    /// Current position in microseconds, `0` if unknown.
    pub(crate) fn position(&self) -> i64 {
        self.imp()
            .playbin
            .get()
            .and_then(|playbin| playbin.query_position::<gst::ClockTime>())
            .map(|position| position.useconds() as i64)
            .unwrap_or_default()
    }

    /// Duration in microseconds, `0` if unknown.
    pub(crate) fn duration(&self) -> i64 {
        self.imp()
            .playbin
            .get()
            .and_then(|playbin| playbin.query_duration::<gst::ClockTime>())
            .map(|duration| duration.useconds() as i64)
            .unwrap_or_default()
    }

    /// Seeks to the given position in microseconds.
    pub(crate) fn seek(&self, position: i64) {
        if let Some(playbin) = self.imp().playbin.get() {
            if let Err(e) = playbin.seek_simple(
                gst::SeekFlags::FLUSH | gst::SeekFlags::ACCURATE,
                gst::ClockTime::from_useconds(position.max(0) as u64),
            ) {
                log::warn!("Failed to seek audio: {e}");
            }
        }
    }

    pub(crate) fn connect_position_updated<F: Fn(&Self, i64) + 'static>(
        &self,
        f: F,
    ) -> glib::SignalHandlerId {
        self.connect_local("position-updated", true, move |values| {
            let obj = values[0].get::<Self>().unwrap();
            let position = values[1].get::<i64>().unwrap();
            f(&obj, position);

            None
        })
    }

    pub(crate) fn connect_ended<F: Fn(&Self) + 'static>(&self, f: F) -> glib::SignalHandlerId {
        self.connect_local("ended", true, move |values| {
            let obj = values[0].get::<Self>().unwrap();
            f(&obj);

            None
        })
    }

    pub(crate) fn connect_error<F: Fn(&Self) + 'static>(&self, f: F) -> glib::SignalHandlerId {
        self.connect_local("error", true, move |values| {
            let obj = values[0].get::<Self>().unwrap();
            f(&obj);

            None
        })
    }

    fn handle_bus_message(&self, message: &gst::Message) {
        use gst::MessageView;

        match message.view() {
            MessageView::AsyncDone(_) => {
                if let Some(position) = self.imp().pending_seek.take() {
                    self.seek(position);
                }
            }
            MessageView::Eos(_) => {
                let imp = self.imp();
                imp.is_ended.set(true);
                imp.is_playing.set(false);
                self.stop_tick();
                self.emit_by_name::<()>("ended", &[]);
            }
            MessageView::Error(error) => {
                log::warn!("Audio playback error: {}", error.error());
                self.imp().is_playing.set(false);
                self.stop_tick();
                self.emit_by_name::<()>("error", &[]);
            }
            _ => {}
        }
    }

    fn start_tick(&self) {
        let imp = self.imp();
        if imp.tick_id.borrow().is_some() {
            return;
        }

        let id = glib::timeout_add_local(
            Duration::from_millis(200),
            clone!(
                #[weak(rename_to = obj)]
                self,
                #[upgrade_or]
                glib::ControlFlow::Break,
                move || {
                    obj.emit_by_name::<()>("position-updated", &[&obj.position()]);
                    glib::ControlFlow::Continue
                }
            ),
        );
        imp.tick_id.replace(Some(id));
    }

    fn stop_tick(&self) {
        if let Some(id) = self.imp().tick_id.take() {
            id.remove();
        }
    }

    fn shutdown(&self) {
        self.stop_tick();
        self.imp().bus_watch.take();
        if let Some(playbin) = self.imp().playbin.get() {
            let _ = playbin.set_state(gst::State::Null);
        }
    }
}
