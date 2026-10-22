use std::cell::RefCell;
use std::sync::OnceLock;

use glib::clone;
use gtk::gio;
use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::CompositeTemplate;

use crate::model;
use crate::ui;
use crate::ui::MessageBaseExt;

mod imp {
    use super::*;

    #[derive(Debug, Default, CompositeTemplate)]
    #[template(resource = "/app/drey/paper-plane/ui/session/content/message_row/document/mod.ui")]
    pub(crate) struct MessageDocument {
        pub(super) handler_id: RefCell<Option<glib::SignalHandlerId>>,
        pub(super) message: glib::WeakRef<model::Message>,
        #[template_child]
        pub(super) message_bubble: TemplateChild<ui::MessageBubble>,
        #[template_child]
        pub(super) file_box: TemplateChild<gtk::Box>,
        #[template_child]
        pub(super) click: TemplateChild<gtk::GestureClick>,
        #[template_child]
        pub(super) file_thumbnail_picture: TemplateChild<ui::MediaPreview>,
        #[template_child]
        pub(super) status_indicator: TemplateChild<ui::FileTransferButton>,
        #[template_child]
        pub(super) file_name_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub(super) file_size_label: TemplateChild<gtk::Label>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for MessageDocument {
        const NAME: &'static str = "PaplMessageDocument";
        type Type = super::MessageDocument;
        type ParentType = ui::MessageBase;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for MessageDocument {
        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();
            self.click.connect_released(clone!(
                #[weak]
                obj,
                move |_, _, _, _| obj.activate_file()
            ));
            self.status_indicator.connect_ready_activated(clone!(
                #[weak]
                obj,
                move |_| obj.open_file()
            ));
            self.status_indicator.connect_transfer_changed(clone!(
                #[weak]
                obj,
                move |_| obj.sync_transfer()
            ));
        }

        fn dispose(&self) {
            if let Some(message) = self.message.upgrade() {
                if let Some(handler) = self.handler_id.take() {
                    message.disconnect(handler);
                }
            }
            self.status_indicator
                .set_transfer(None::<&model::FileTransfer>);
            self.file_thumbnail_picture.reset();
            self.dispose_template();
        }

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
    }

    impl WidgetImpl for MessageDocument {}
    impl ui::MessageBaseImpl for MessageDocument {}
}

glib::wrapper! {
    pub(crate) struct MessageDocument(ObjectSubclass<imp::MessageDocument>)
        @extends gtk::Widget, ui::MessageBase,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl ui::MessageBaseExt for MessageDocument {
    type Message = model::Message;

    fn set_message(&self, message: &Self::Message) {
        let imp = self.imp();

        if imp.message.upgrade().as_ref() == Some(message) {
            return;
        }

        if let Some(old) = imp.message.upgrade() {
            if let Some(handler) = imp.handler_id.take() {
                old.disconnect(handler);
            }
        }
        imp.message.set(Some(message));
        imp.status_indicator
            .set_transfer(None::<&model::FileTransfer>);
        imp.file_thumbnail_picture.reset();
        imp.message_bubble.update_from_message(message, false);

        let handler_id = message.connect_content_notify(clone!(
            #[weak(rename_to = obj)]
            self,
            move |message| {
                obj.update_document(message);
            }
        ));
        imp.handler_id.replace(Some(handler_id));
        self.update_document(message);

        self.notify("message");
    }
}

impl MessageDocument {
    fn update_document(&self, message: &model::Message) {
        if let tdlib::enums::MessageContent::MessageDocument(data) = message.content().0 {
            let imp = self.imp();
            imp.message_bubble.set_formatted_text(data.caption);
            imp.file_name_label.set_label(&data.document.file_name);
            let session = message.chat_().session_();
            let has_thumbnail =
                data.document.thumbnail.is_some() || data.document.minithumbnail.is_some();
            imp.file_thumbnail_picture.set_visible(has_thumbnail);
            if has_thumbnail {
                imp.file_box.add_css_class("with-thumbnail");
            } else {
                imp.file_box.remove_css_class("with-thumbnail");
            }
            imp.file_thumbnail_picture.show_thumbnail(
                data.document.thumbnail,
                data.document.minithumbnail,
                &session,
            );
            imp.status_indicator
                .set_file(&session, &data.document.document);
            self.sync_transfer();
        }
    }

    fn sync_transfer(&self) {
        if let Some(transfer) = self.imp().status_indicator.transfer() {
            self.imp().file_size_label.set_label(&transfer.size_label());
            self.imp()
                .file_thumbnail_picture
                .set_downloaded(transfer.state() == model::FileTransferState::Downloaded);
        }
    }

    fn activate_file(&self) {
        if !self.imp().status_indicator.handle_transfer() {
            self.open_file();
        }
    }

    fn open_file(&self) {
        if let Some(path) = self.imp().status_indicator.ready_path() {
            let launcher = gtk::FileLauncher::new(Some(&gio::File::for_path(path)));
            launcher.launch(gtk::Window::NONE, gio::Cancellable::NONE, |_| {});
        }
    }
}
