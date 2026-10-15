use std::cell::OnceCell;

use adw::prelude::*;
use adw::subclass::prelude::*;
use glib::clone;
use gtk::glib;
use gtk::graphene;

use crate::model;

mod imp {
    use super::*;

    #[derive(Debug, Default)]
    pub(crate) struct SpoilerBin {
        pub(super) message: glib::WeakRef<model::Message>,
        pub(super) signals: OnceCell<glib::SignalGroup>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for SpoilerBin {
        const NAME: &'static str = "PaplSpoilerBin";
        type Type = super::SpoilerBin;
        type ParentType = adw::Bin;
    }

    impl ObjectImpl for SpoilerBin {
        fn constructed(&self) {
            self.parent_constructed();

            let obj = self.obj();
            let signals = glib::SignalGroup::new::<model::Message>();
            for property in ["content", "spoiler-revealed"] {
                signals.connect_notify_local(
                    Some(property),
                    clone!(
                        #[weak]
                        obj,
                        move |_, _| obj.queue_draw()
                    ),
                );
            }
            self.signals.set(signals).unwrap();
        }

        fn dispose(&self) {
            self.signals
                .get()
                .unwrap()
                .set_target(None::<&model::Message>);
        }
    }

    impl WidgetImpl for SpoilerBin {
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let obj = self.obj();
            let hidden = self
                .message
                .upgrade()
                .is_some_and(|message| message.photo_spoiler_hidden());
            if hidden {
                snapshot.push_clip(&graphene::Rect::new(
                    0.0,
                    0.0,
                    obj.width() as f32,
                    obj.height() as f32,
                ));
                snapshot.push_blur(24.0);
            }
            self.parent_snapshot(snapshot);
            if hidden {
                snapshot.pop();
                snapshot.pop();
            }
        }
    }

    impl BinImpl for SpoilerBin {}
}

glib::wrapper! {
    pub(crate) struct SpoilerBin(ObjectSubclass<imp::SpoilerBin>)
        @extends gtk::Widget, adw::Bin,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for SpoilerBin {
    fn default() -> Self {
        glib::Object::new()
    }
}

impl SpoilerBin {
    pub(crate) fn set_message(&self, message: Option<&model::Message>) {
        let imp = self.imp();
        imp.message.set(message);
        imp.signals.get().unwrap().set_target(message);
        self.queue_draw();
    }

    pub(crate) fn reveal(&self) -> bool {
        if let Some(message) = self.imp().message.upgrade() {
            if message.photo_spoiler_hidden() {
                message.set_spoiler_revealed(true);
                return true;
            }
        }
        false
    }
}
