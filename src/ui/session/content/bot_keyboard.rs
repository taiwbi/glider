use adw::prelude::*;
use gettextrs::gettext;
use gtk::glib;

#[derive(Debug, Default)]
pub(super) struct KeyboardVisibility {
    pub(super) message_id: i64,
    pub(super) expanded: bool,
    pub(super) dismissed: bool,
}

impl KeyboardVisibility {
    pub(super) fn select(&mut self, message_id: i64) {
        if self.message_id != message_id {
            self.message_id = message_id;
            self.expanded = message_id != 0;
            self.dismissed = false;
        }
    }

    pub(super) fn toggle(&mut self) {
        self.expanded = !self.expanded;
    }

    pub(super) fn dismiss(&mut self) {
        self.expanded = false;
        self.dismissed = true;
    }
}

pub(super) fn needs_start(
    is_bot: bool,
    is_empty: bool,
    is_blocked: bool,
    ordinary_chat: bool,
) -> bool {
    is_bot && is_empty && !is_blocked && ordinary_chat
}

pub(super) fn applicable_topic(
    scope: &Option<tdlib::enums::MessageTopic>,
    message_topic: &Option<tdlib::enums::MessageTopic>,
) -> bool {
    scope == message_topic
}

pub(super) fn button(text: &str) -> gtk::Button {
    let label = gtk::Label::builder()
        .label(text)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .width_chars(1)
        .build();
    gtk::Button::builder()
        .child(&label)
        .tooltip_text(text)
        .hexpand(true)
        .build()
}

pub(super) fn unsupported(widget: &impl IsA<gtk::Widget>) {
    notice(widget, gettext("This bot button is not supported yet."));
}

pub(super) fn notice(widget: &impl IsA<gtk::Widget>, text: impl Into<glib::GString>) {
    let text = text.into();
    if let Some(overlay) = widget
        .ancestor(adw::ToastOverlay::static_type())
        .and_downcast::<adw::ToastOverlay>()
    {
        overlay.add_toast(adw::Toast::new(&text));
    } else if widget.root().is_some() {
        let dialog = adw::AlertDialog::builder().body(text).build();
        dialog.add_response("ok", &gettext("OK"));
        dialog.set_close_response("ok");
        dialog.present(Some(widget));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn start_requires_an_empty_unblocked_bot_chat() {
        assert!(needs_start(true, true, false, true));
        assert!(!needs_start(false, true, false, true));
        assert!(!needs_start(true, false, false, true));
        assert!(!needs_start(true, true, true, true));
        assert!(!needs_start(true, true, false, false));
    }

    #[test]
    fn toggling_preserves_markup_and_new_keyboards_open() {
        let mut visibility = KeyboardVisibility::default();
        visibility.select(10);
        assert!(visibility.expanded);
        visibility.toggle();
        visibility.select(10);
        assert!(!visibility.expanded);
        assert_eq!(visibility.message_id, 10);
        visibility.select(20);
        assert!(visibility.expanded);
        visibility.dismiss();
        visibility.select(20);
        assert!(visibility.dismissed);
        assert!(!visibility.expanded);
        visibility.select(0);
        assert!(!visibility.expanded);
        assert!(!visibility.dismissed);
    }

    #[test]
    fn keyboard_topics_do_not_leak_between_scopes() {
        let first = Some(crate::model::direct_messages_message_topic(10));
        let second = Some(crate::model::direct_messages_message_topic(20));
        assert!(applicable_topic(&None, &None));
        assert!(applicable_topic(&first, &first));
        assert!(!applicable_topic(&first, &second));
        assert!(!applicable_topic(&None, &first));
        assert!(!applicable_topic(&first, &None));
    }
}
