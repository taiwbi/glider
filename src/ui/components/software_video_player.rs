use std::cell::Cell;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::OnceLock;

use gst::prelude::*;
use gtk::gdk;
use gtk::glib;

#[derive(Debug)]
struct VideoFrame {
    width: i32,
    height: i32,
    stride: usize,
    bytes: glib::Bytes,
}

fn schedule_null_state(playbin: gst::Element) {
    static SHUTDOWN_TX: OnceLock<mpsc::Sender<gst::Element>> = OnceLock::new();

    let tx = SHUTDOWN_TX.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<gst::Element>();
        let _ = std::thread::Builder::new()
            .name("gst-teardown".into())
            .spawn(move || {
                while let Ok(element) = rx.recv() {
                    let _ = element.set_state(gst::State::Null);
                }
            });
        tx
    });

    if let Err(err) = tx.send(playbin) {
        let _ = err.0.set_state(gst::State::Null);
    }
}

/// Plays a muted local video (such as a WebM sticker or GIF) using software
/// decoding into `gdk::MemoryTexture` frames, avoiding `gtk::MediaFile`'s
/// per-stream `GdkGLContext`/`GstGLContext` creation (which explodes thread
/// counts and can hit a Mesa `driCreateContextAttribs` shared-context race).
#[derive(Debug)]
pub(crate) struct SoftwareVideoPlayer {
    playbin: gst::Element,
    fakesink: gst::Element,
    bus_watch: RefCell<Option<gst::bus::BusWatchGuard>>,
    frame_task: RefCell<Option<glib::JoinHandle<()>>>,
    handoff_id: RefCell<Option<glib::SignalHandlerId>>,
    preroll_id: RefCell<Option<glib::SignalHandlerId>>,
    active: Arc<AtomicBool>,
    frame_rendered: Arc<AtomicBool>,
    shutdown_done: Cell<bool>,
    ended: Rc<Cell<bool>>,
    latest: Arc<Mutex<Option<VideoFrame>>>,
}

impl SoftwareVideoPlayer {
    pub(crate) fn new(
        path: &str,
        looped: bool,
        on_frame: impl Fn(&gdk::MemoryTexture) + 'static,
        on_error: impl Fn(&str) + 'static,
    ) -> anyhow::Result<Self> {
        let playbin = gst::ElementFactory::make("playbin").build()?;
        playbin.set_property("uri", glib::filename_to_uri(path, None)?);
        playbin.set_property_from_str("flags", "video+force-sw-decoders");

        let sink_bin = gst::Bin::new();
        let videoconvert = gst::ElementFactory::make("videoconvert").build()?;
        let capsfilter = gst::ElementFactory::make("capsfilter").build()?;
        let caps = gst::Caps::builder("video/x-raw")
            .field("format", "RGBA")
            .build();
        capsfilter.set_property("caps", &caps);
        let fakesink = gst::ElementFactory::make("fakesink").build()?;
        fakesink.set_property("sync", true);
        fakesink.set_property("qos", true);
        fakesink.set_property("max-lateness", 20_000_000_i64);
        fakesink.set_property("signal-handoffs", true);

        sink_bin.add_many([&videoconvert, &capsfilter, &fakesink])?;
        gst::Element::link_many([&videoconvert, &capsfilter, &fakesink])?;
        let sink_pad = videoconvert
            .static_pad("sink")
            .ok_or_else(|| anyhow::anyhow!("videoconvert has no sink pad"))?;
        let ghost_pad = gst::GhostPad::with_target(&sink_pad)?;
        sink_bin.add_pad(&ghost_pad)?;
        playbin.set_property("video-sink", &sink_bin);

        let active = Arc::new(AtomicBool::new(true));
        let frame_rendered = Arc::new(AtomicBool::new(false));
        let ended = Rc::new(Cell::new(false));
        let latest: Arc<Mutex<Option<VideoFrame>>> = Arc::new(Mutex::new(None));
        let (sender, receiver) = async_channel::bounded::<()>(1);

        let make_handler = || {
            let active = Arc::clone(&active);
            let frame_rendered = Arc::clone(&frame_rendered);
            let latest = Arc::clone(&latest);
            let sender = sender.clone();
            move |values: &[glib::Value]| -> Option<glib::Value> {
                if !active.load(Ordering::Acquire) {
                    return None;
                }
                let buffer = values.get(1)?.get::<gst::Buffer>().ok()?;
                let pad = values.get(2)?.get::<gst::Pad>().ok()?;
                let caps = pad.current_caps()?;
                let structure = caps.structure(0)?;
                let width = structure.get::<i32>("width").ok()?;
                let height = structure.get::<i32>("height").ok()?;
                if width <= 0 || height <= 0 {
                    return None;
                }
                let map = buffer.map_readable().ok()?;
                let stride = (width as usize).checked_mul(4)?;
                let expected = stride.checked_mul(height as usize)?;
                let slice = map.as_slice();
                if slice.len() < expected {
                    return None;
                }
                let bytes = glib::Bytes::from_owned(slice[..expected].to_vec());
                frame_rendered.store(true, Ordering::Release);
                if let Ok(mut slot) = latest.lock() {
                    *slot = Some(VideoFrame {
                        width,
                        height,
                        stride,
                        bytes,
                    });
                }
                let _ = sender.try_send(());
                None
            }
        };

        let handoff_id = fakesink.connect("handoff", false, make_handler());
        let preroll_id = fakesink.connect("preroll-handoff", false, make_handler());

        let active_rx = Arc::clone(&active);
        let latest_rx = Arc::clone(&latest);
        let frame_task = glib::MainContext::default().spawn_local(async move {
            while receiver.recv().await.is_ok() {
                if !active_rx.load(Ordering::Acquire) {
                    break;
                }
                let frame = latest_rx.lock().ok().and_then(|mut slot| slot.take());
                if let Some(frame) = frame {
                    let texture = gdk::MemoryTexture::new(
                        frame.width,
                        frame.height,
                        gdk::MemoryFormat::R8g8b8a8,
                        &frame.bytes,
                        frame.stride,
                    );
                    on_frame(&texture);
                }
            }
        });

        let bus = playbin.bus().expect("playbin has no bus");
        let playbin_weak = playbin.downgrade();
        let active_bus = Arc::clone(&active);
        let frame_rendered_bus = Arc::clone(&frame_rendered);
        let ended_bus = Rc::clone(&ended);
        let bus_watch = bus.add_watch_local(move |_, message| {
            use gst::MessageView;

            match message.view() {
                MessageView::Eos(_) => {
                    if let Some(playbin) = playbin_weak.upgrade() {
                        if looped && frame_rendered_bus.swap(false, Ordering::AcqRel) {
                            if let Err(err) = playbin.seek_simple(
                                gst::SeekFlags::FLUSH | gst::SeekFlags::KEY_UNIT,
                                gst::ClockTime::from_useconds(0),
                            ) {
                                log::warn!("Failed to loop software video: {err}");
                                ended_bus.set(true);
                                let _ = playbin.set_state(gst::State::Paused);
                            }
                        } else {
                            ended_bus.set(true);
                            let _ = playbin.set_state(gst::State::Paused);
                        }
                    }
                }
                MessageView::Error(error) => {
                    active_bus.store(false, Ordering::Release);
                    on_error(&error.error().to_string());
                    return glib::ControlFlow::Break;
                }
                _ => {}
            }

            glib::ControlFlow::Continue
        })?;

        Ok(Self {
            playbin,
            fakesink,
            bus_watch: RefCell::new(Some(bus_watch)),
            frame_task: RefCell::new(Some(frame_task)),
            handoff_id: RefCell::new(Some(handoff_id)),
            preroll_id: RefCell::new(Some(preroll_id)),
            active,
            frame_rendered,
            shutdown_done: Cell::new(false),
            ended,
            latest,
        })
    }

    pub(crate) fn preroll(&self) -> bool {
        if self.shutdown_done.get() {
            return false;
        }
        if let Err(err) = self.playbin.set_state(gst::State::Paused) {
            log::warn!("Failed to preroll software video: {err:?}");
            return false;
        }
        true
    }

    pub(crate) fn play(&self) -> bool {
        if self.shutdown_done.get() {
            return false;
        }
        if self.ended.replace(false) {
            self.frame_rendered.store(false, Ordering::Release);
            if let Err(err) = self.playbin.seek_simple(
                gst::SeekFlags::FLUSH | gst::SeekFlags::KEY_UNIT,
                gst::ClockTime::from_useconds(0),
            ) {
                log::warn!("Failed to restart software video: {err}");
            }
        }
        if let Err(err) = self.playbin.set_state(gst::State::Playing) {
            log::warn!("Failed to start software video: {err:?}");
            return false;
        }
        true
    }

    pub(crate) fn pause(&self) {
        if self.shutdown_done.get() {
            return;
        }
        let _ = self.playbin.set_state(gst::State::Paused);
    }

    pub(crate) fn position_and_duration(&self) -> Option<(u64, u64)> {
        if self.shutdown_done.get() {
            return None;
        }
        let duration = self.playbin.query_duration::<gst::ClockTime>()?;
        let position = self.playbin.query_position::<gst::ClockTime>()?;
        Some((position.seconds(), duration.seconds()))
    }

    pub(crate) fn shutdown(&self) {
        if self.shutdown_done.replace(true) {
            return;
        }
        self.active.store(false, Ordering::Release);
        self.fakesink.set_property("signal-handoffs", false);
        if let Some(handle) = self.frame_task.take() {
            handle.abort();
        }
        self.bus_watch.take();
        if let Some(id) = self.handoff_id.take() {
            self.fakesink.disconnect(id);
        }
        if let Some(id) = self.preroll_id.take() {
            self.fakesink.disconnect(id);
        }
        if let Ok(mut slot) = self.latest.lock() {
            slot.take();
        }
        schedule_null_state(self.playbin.clone());
    }
}

impl Drop for SoftwareVideoPlayer {
    fn drop(&mut self) {
        self.shutdown();
    }
}
