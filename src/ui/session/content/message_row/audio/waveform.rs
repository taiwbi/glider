use std::cell::Cell;
use std::cell::RefCell;
use std::sync::OnceLock;

use glib::clone;
use glib::subclass::Signal;
use gtk::gdk;
use gtk::glib;
use gtk::graphene;
use gtk::gsk;
use gtk::prelude::*;
use gtk::subclass::prelude::*;

const BAR_WIDTH: f32 = 2.0;
const BAR_ADVANCE: i32 = 4;
const MIN_WIDTH: i32 = 60;
const MAX_WIDTH: i32 = 200;
const MIN_HEIGHT: i32 = 24;

mod imp {
    use super::*;

    #[derive(Debug, Default)]
    pub(crate) struct VoiceNoteWaveform {
        pub(super) samples: RefCell<Vec<u8>>,
        pub(super) progress: Cell<f64>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for VoiceNoteWaveform {
        const NAME: &'static str = "PaplVoiceNoteWaveform";
        type Type = super::VoiceNoteWaveform;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("voicenotewaveform");
        }
    }

    impl ObjectImpl for VoiceNoteWaveform {
        fn signals() -> &'static [Signal] {
            static SIGNALS: OnceLock<Vec<Signal>> = OnceLock::new();
            SIGNALS.get_or_init(|| {
                vec![Signal::builder("seek-requested")
                    .param_types([f64::static_type()])
                    .build()]
            })
        }

        fn constructed(&self) {
            self.parent_constructed();

            let obj = self.obj();

            let click = gtk::GestureClick::new();
            // Claim the sequence so the click doesn't also reach the play/pause
            // gesture on the enclosing file box.
            click.connect_pressed(|click, _, _, _| {
                click.set_state(gtk::EventSequenceState::Claimed);
            });
            click.connect_released(clone!(
                #[weak]
                obj,
                move |_, _, x, _| {
                    let width = obj.width();
                    if width > 0 {
                        let fraction = (x / width as f64).clamp(0.0, 1.0);
                        obj.emit_by_name::<()>("seek-requested", &[&fraction]);
                    }
                }
            ));
            obj.add_controller(click);
        }
    }

    impl WidgetImpl for VoiceNoteWaveform {
        fn measure(&self, orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            if orientation == gtk::Orientation::Vertical {
                (MIN_HEIGHT, MIN_HEIGHT, -1, -1)
            } else {
                let natural =
                    (self.samples.borrow().len() as i32 * BAR_ADVANCE).clamp(MIN_WIDTH, MAX_WIDTH);
                (MIN_WIDTH, natural, -1, -1)
            }
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let widget = self.obj();
            let samples = self.samples.borrow();

            let width = widget.width() as f32;
            let height = widget.height() as f32;
            let n_bars = (width / BAR_ADVANCE as f32) as usize;
            if n_bars == 0 {
                return;
            }

            let played_color = widget.color();
            let remaining_color = gdk::RGBA::new(
                played_color.red(),
                played_color.green(),
                played_color.blue(),
                played_color.alpha() * 0.4,
            );

            let played_bars = (self.progress.get() * n_bars as f64) as usize;

            for i in 0..n_bars {
                let sample = if samples.is_empty() {
                    0
                } else {
                    samples[i * samples.len() / n_bars]
                };

                let bar_height = BAR_WIDTH + f32::from(sample) / 31.0 * (height - BAR_WIDTH);
                let rect = graphene::Rect::new(
                    i as f32 * BAR_ADVANCE as f32,
                    (height - bar_height) / 2.0,
                    BAR_WIDTH,
                    bar_height,
                );

                let color = if i < played_bars {
                    &played_color
                } else {
                    &remaining_color
                };

                snapshot.push_rounded_clip(&gsk::RoundedRect::from_rect(rect, BAR_WIDTH / 2.0));
                snapshot.append_color(color, &rect);
                snapshot.pop();
            }
        }
    }
}

glib::wrapper! {
    pub(crate) struct VoiceNoteWaveform(ObjectSubclass<imp::VoiceNoteWaveform>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl VoiceNoteWaveform {
    pub(crate) fn set_waveform(&self, samples: Vec<u8>) {
        self.imp().samples.replace(samples);
        self.queue_resize();
    }

    pub(crate) fn set_progress(&self, progress: f64) {
        self.imp().progress.set(progress.clamp(0.0, 1.0));
        self.queue_draw();
    }

    pub(crate) fn connect_seek_requested<F: Fn(&Self, f64) + 'static>(
        &self,
        f: F,
    ) -> glib::SignalHandlerId {
        self.connect_local("seek-requested", true, move |values| {
            let obj = values[0].get::<Self>().unwrap();
            let fraction = values[1].get::<f64>().unwrap();
            f(&obj, fraction);

            None
        })
    }
}

/// Decodes the 5 bit packed samples of a Telegram voice note waveform into
/// one byte per sample, each in the range `0..=31`.
pub(super) fn decode_waveform(data: &[u8]) -> Vec<u8> {
    (0..data.len() * 8 / 5)
        .map(|i| {
            let bit = i * 5;
            let (byte, shift) = (bit / 8, bit % 8);
            let word = (data[byte] as u16) | ((*data.get(byte + 1).unwrap_or(&0) as u16) << 8);
            ((word >> shift) & 0x1f) as u8
        })
        .collect()
}
