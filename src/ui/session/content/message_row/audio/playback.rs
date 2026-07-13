use std::cell::RefCell;

use gtk::glib;
use gtk::prelude::*;

thread_local! {
    static ACTIVE: RefCell<Option<(glib::WeakRef<gtk::Widget>, Box<dyn Fn()>)>> =
        const { RefCell::new(None) };
}

/// Registers `stop` as the active playback, stopping whatever was playing before.
/// This guarantees that at most one message holds a media pipeline at a time.
pub(crate) fn grab(widget: &impl IsA<gtk::Widget>, stop: impl Fn() + 'static) {
    let widget = widget.upcast_ref::<gtk::Widget>();

    let prev = ACTIVE.with(|active| {
        active
            .borrow_mut()
            .replace((widget.downgrade(), Box::new(stop)))
    });

    if let Some((prev_widget, prev_stop)) = prev {
        // Don't stop ourselves when re-grabbing, e.g. on resume of the same message.
        if prev_widget.upgrade().as_ref() != Some(widget) {
            prev_stop();
        }
    }
}

/// Removes the active playback entry if it belongs to `widget`, without invoking
/// the stop closure. Callers use this while stopping themselves.
pub(crate) fn release(widget: &impl IsA<gtk::Widget>) {
    let widget = widget.upcast_ref::<gtk::Widget>();

    ACTIVE.with(|active| {
        let mut active = active.borrow_mut();
        if active
            .as_ref()
            .and_then(|(widget, _)| widget.upgrade())
            .as_ref()
            == Some(widget)
        {
            *active = None;
        }
    });
}
