use std::cell::Cell;
use std::cell::OnceCell;
use std::cell::RefCell;
use std::sync::OnceLock;

use gettextrs::gettext;
use glib::clone;
use gtk::gio;
use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;

use crate::config;
use crate::model;
use crate::model::FileTransferState;
use crate::ui;
use crate::utils;

mod imp {
    use super::*;

    #[derive(Debug, Default, glib::Properties)]
    #[properties(wrapper_type = super::FileTransferButton)]
    pub(crate) struct FileTransferButton {
        #[property(get, set = Self::set_transfer, explicit_notify, nullable)]
        pub(super) transfer: RefCell<Option<model::FileTransfer>>,
        #[property(get, set = Self::set_hide_when_ready, explicit_notify)]
        pub(super) hide_when_ready: Cell<bool>,
        pub(super) handler: RefCell<Option<glib::SignalHandlerId>>,
        pub(super) message: glib::WeakRef<model::Message>,
        pub(super) message_handler: RefCell<Option<glib::SignalHandlerId>>,
        pub(super) settings: OnceCell<gio::Settings>,
        pub(super) settings_handler: RefCell<Option<glib::SignalHandlerId>>,
        pub(super) download_policy:
            Cell<Option<(model::AutoDownloadScope, model::AutoDownloadKind)>>,
        pub(super) indicator: ui::TransferIndicator,
        pub(super) ready_icon: RefCell<String>,
        pub(super) ready_label: RefCell<String>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for FileTransferButton {
        const NAME: &'static str = "PaplFileTransferButton";
        type Type = super::FileTransferButton;
        type ParentType = gtk::Button;
    }

    #[glib::derived_properties]
    impl ObjectImpl for FileTransferButton {
        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();
            obj.add_css_class("file-transfer");
            obj.add_css_class("circular");
            obj.set_halign(gtk::Align::Center);
            obj.set_valign(gtk::Align::Center);
            obj.set_child(Some(&self.indicator));
            self.ready_icon.replace("folder-documents-symbolic".into());
            self.ready_label.replace(gettext("Open File"));
            obj.connect_clicked(|obj| {
                if !obj.handle_transfer() {
                    obj.emit_by_name::<()>("ready-activated", &[]);
                }
            });
        }

        fn signals() -> &'static [glib::subclass::Signal] {
            static SIGNALS: OnceLock<Vec<glib::subclass::Signal>> = OnceLock::new();
            SIGNALS.get_or_init(|| {
                vec![
                    glib::subclass::Signal::builder("ready-activated").build(),
                    glib::subclass::Signal::builder("transfer-changed").build(),
                ]
            })
        }

        fn dispose(&self) {
            self.set_transfer(None);
            if let Some(handler) = self.settings_handler.take() {
                self.settings.get().unwrap().disconnect(handler);
            }
        }
    }

    impl WidgetImpl for FileTransferButton {}
    impl ButtonImpl for FileTransferButton {}

    impl FileTransferButton {
        fn set_transfer(&self, transfer: Option<model::FileTransfer>) {
            if transfer.is_none() {
                self.download_policy.set(None);
                self.set_message(None);
            }
            if *self.transfer.borrow() == transfer {
                return;
            }
            if let Some(old) = self.transfer.take() {
                if let Some(handler) = self.handler.take() {
                    old.disconnect(handler);
                }
            }
            if let Some(transfer) = transfer.as_ref() {
                let obj = self.obj();
                let handler = transfer.connect_notify_local(
                    None,
                    clone!(
                        #[weak]
                        obj,
                        move |_, _| {
                            obj.update();
                        }
                    ),
                );
                self.handler.replace(Some(handler));
            }
            self.transfer.replace(transfer);
            let obj = self.obj();
            obj.notify_transfer();
            obj.update();
        }

        pub(super) fn set_message(&self, message: Option<&model::Message>) {
            if self.message.upgrade().as_ref() == message {
                return;
            }
            if let Some(old) = self.message.upgrade() {
                if let Some(handler) = self.message_handler.take() {
                    old.disconnect(handler);
                }
            }
            self.message.set(message);
            if let Some(message) = message {
                let obj = self.obj();
                let handler = message.connect_notify_local(
                    None,
                    clone!(
                        #[weak]
                        obj,
                        move |_, pspec| {
                            if matches!(
                                pspec.name(),
                                "sending-state" | "is-cancelling-send" | "is-outgoing"
                            ) {
                                obj.update();
                            }
                        }
                    ),
                );
                self.message_handler.replace(Some(handler));
            }
        }

        fn set_hide_when_ready(&self, hide: bool) {
            if self.hide_when_ready.replace(hide) != hide {
                self.obj().notify_hide_when_ready();
                self.obj().update();
            }
        }
    }
}

glib::wrapper! {
    pub(crate) struct FileTransferButton(ObjectSubclass<imp::FileTransferButton>)
        @extends gtk::Widget, gtk::Button,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::Actionable;
}

impl Default for FileTransferButton {
    fn default() -> Self {
        glib::Object::new()
    }
}

impl FileTransferButton {
    pub(crate) fn set_file(&self, message: &model::Message, file: &tdlib::types::File) {
        self.set_file_with_policy(
            message,
            file,
            model::AutoDownloadKind::for_content(&message.content().0),
        );
    }

    pub(crate) fn set_file_with_kind(
        &self,
        message: &model::Message,
        file: &tdlib::types::File,
        kind: model::AutoDownloadKind,
    ) {
        self.set_file_with_policy(message, file, Some(kind));
    }

    pub(crate) fn set_sponsored_file(
        &self,
        chat: &model::Chat,
        kind: Option<model::AutoDownloadKind>,
        file: &tdlib::types::File,
    ) {
        self.set_file_for_chat(None, chat, file, kind);
    }

    fn set_file_with_policy(
        &self,
        message: &model::Message,
        file: &tdlib::types::File,
        kind: Option<model::AutoDownloadKind>,
    ) {
        self.set_file_for_chat(Some(message), &message.chat_(), file, kind);
    }

    fn set_file_for_chat(
        &self,
        message: Option<&model::Message>,
        chat: &model::Chat,
        file: &tdlib::types::File,
        kind: Option<model::AutoDownloadKind>,
    ) {
        let imp = self.imp();
        imp.set_message(message);
        imp.download_policy
            .set(kind.map(|kind| (model::AutoDownloadScope::for_chat(chat), kind)));
        let settings = imp
            .settings
            .get_or_init(|| gio::Settings::new(config::APP_ID));
        if imp.settings_handler.borrow().is_none() {
            let handler = settings.connect_changed(
                None,
                clone!(
                    #[weak(rename_to = obj)]
                    self,
                    move |_, key| {
                        if key.starts_with("auto-download-") {
                            obj.maybe_download_automatically();
                        }
                    }
                ),
            );
            imp.settings_handler.replace(Some(handler));
        }
        self.set_transfer(Some(chat.session_().file_transfer(file)));
        self.update();
    }

    fn maybe_download_automatically(&self) {
        let imp = self.imp();
        if imp
            .message
            .upgrade()
            .is_some_and(|message| message.sending_state().is_some())
        {
            return;
        }
        let Some((scope, kind)) = imp.download_policy.get() else {
            return;
        };
        let Some(settings) = imp.settings.get() else {
            return;
        };
        if settings.boolean(&kind.enabled_key(scope)) {
            if let Some(transfer) = self.transfer() {
                transfer.download_automatically(settings.uint(&kind.limit_key(scope)));
            }
        }
    }

    /// Returns true when this click was consumed by a transfer action.
    pub(crate) fn handle_transfer(&self) -> bool {
        if let Some(message) = self.sending_message() {
            let weak = self.downgrade();
            utils::spawn(async move {
                if let Err(error) = message.cancel_send().await {
                    log::warn!("Could not cancel sending: {error:?}");
                    if let Some(obj) = weak
                        .upgrade()
                        .filter(|obj| obj.imp().message.upgrade().as_ref() == Some(&message))
                    {
                        if obj.ancestor(adw::ToastOverlay::static_type()).is_some() {
                            utils::show_toast(
                                &obj,
                                gettext("Could not cancel sending. Please try again."),
                            );
                        }
                    }
                }
            });
            return true;
        }
        let Some(transfer) = self.transfer() else {
            return true;
        };
        let was_downloading = transfer.state() == FileTransferState::Downloading;
        if transfer.is_ready() {
            return false;
        }
        match transfer.state() {
            FileTransferState::Idle | FileTransferState::Failed => transfer.download(),
            FileTransferState::Downloading if was_downloading => transfer.cancel(),
            _ => {}
        }
        true
    }

    fn sending_message(&self) -> Option<model::Message> {
        self.imp()
            .message
            .upgrade()
            .filter(model::Message::is_sending)
    }

    pub(crate) fn ready_path(&self) -> Option<String> {
        if self.sending_message().is_some() {
            return None;
        }
        self.transfer()
            .filter(|t| t.is_ready())
            .map(|t| t.local_path())
    }

    pub(crate) fn preview_path(&self) -> Option<String> {
        let transfer = self.transfer()?;
        if (self.sending_message().is_some() || transfer.state() == FileTransferState::Uploading)
            && !transfer.local_path().is_empty()
            && std::path::Path::new(&transfer.local_path()).exists()
        {
            Some(transfer.local_path())
        } else {
            self.ready_path()
        }
    }

    pub(crate) fn set_ready_action(&self, icon: &str, label: &str) {
        self.imp().ready_icon.replace(icon.into());
        self.imp().ready_label.replace(label.into());
        if self.sending_message().is_none()
            && self
                .transfer()
                .is_some_and(|t| t.state() == FileTransferState::Downloaded)
        {
            self.imp().indicator.set_icon_name(icon);
            self.update_property(&[gtk::accessible::Property::Label(label)]);
        }
    }

    fn update(&self) {
        use FileTransferState::*;
        let Some(transfer) = self.transfer() else {
            self.set_sensitive(false);
            return;
        };
        let sending = self.sending_message();
        let state = match sending.as_ref() {
            Some(message) if message.is_cancelling_send() => Cancelling,
            Some(_) => Uploading,
            None => transfer.state(),
        };
        let imp = self.imp();
        imp.indicator.set_status(state, transfer.progress());
        self.set_visible(!(self.hide_when_ready() && state == Downloaded));
        if sending.is_some() {
            imp.indicator.set_icon_name("process-stop-symbolic");
        }
        self.set_sensitive(
            !matches!(state, Cancelling | Unavailable) && (state != Uploading || sending.is_some()),
        );
        let label = match state {
            Idle => gettext("Download"),
            Downloading => gettext("Cancel Download"),
            Cancelling if sending.is_some() => gettext("Cancelling…"),
            Cancelling => gettext("Cancelling Download"),
            Uploading if sending.is_some() => gettext("Cancel Sending"),
            Uploading => gettext("Uploading"),
            Failed => gettext("Retry Download"),
            Unavailable => gettext("File Unavailable"),
            Downloaded => {
                imp.indicator.set_icon_name(&imp.ready_icon.borrow());
                imp.ready_label.borrow().clone()
            }
        };
        let description = if state == Failed {
            transfer.error()
        } else {
            transfer.size_label()
        };
        let tooltip = if sending.is_some() {
            format!("{label}\n{description}")
        } else {
            description.clone()
        };
        self.set_tooltip_text(Some(&tooltip));
        self.update_property(&[
            gtk::accessible::Property::Label(&label),
            gtk::accessible::Property::Description(&description),
        ]);
        self.emit_by_name::<()>("transfer-changed", &[]);
        self.maybe_download_automatically();
    }

    pub(crate) fn connect_transfer_changed<F: Fn(&Self) + 'static>(&self, f: F) {
        self.connect_local("transfer-changed", false, move |values| {
            f(&values[0].get::<Self>().unwrap());
            None
        });
    }

    pub(crate) fn connect_ready_activated<F: Fn(&Self) + 'static>(&self, f: F) {
        self.connect_local("ready-activated", false, move |values| {
            f(&values[0].get::<Self>().unwrap());
            None
        });
    }
}
