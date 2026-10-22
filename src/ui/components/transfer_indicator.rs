use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::CompositeTemplate;

use crate::model::FileTransferState;

mod imp {
    use super::*;

    #[derive(Debug, Default, CompositeTemplate)]
    #[template(resource = "/app/drey/paper-plane/ui/components/transfer_indicator.ui")]
    pub(crate) struct TransferIndicator {
        #[template_child]
        pub(super) status_image: TemplateChild<gtk::Image>,
        #[template_child]
        pub(super) loading_indicator: TemplateChild<ori::LoadingIndicator>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for TransferIndicator {
        const NAME: &'static str = "PaplTransferIndicator";
        type Type = super::TransferIndicator;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("statusindicator");
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for TransferIndicator {
        fn dispose(&self) {
            self.dispose_template();
        }
    }

    impl WidgetImpl for TransferIndicator {}
}

glib::wrapper! {
    pub(crate) struct TransferIndicator(ObjectSubclass<imp::TransferIndicator>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for TransferIndicator {
    fn default() -> Self {
        glib::Object::new()
    }
}

impl TransferIndicator {
    pub(crate) fn set_status(&self, state: FileTransferState, progress: f64) {
        use FileTransferState::*;
        let (loading, icon) = match state {
            Downloading | Cancelling => (true, "process-stop-symbolic"),
            Uploading => (true, "go-up-symbolic"),
            Idle => (false, "folder-download-symbolic"),
            Failed => (false, "view-refresh-symbolic"),
            Downloaded => (false, "folder-documents-symbolic"),
            Unavailable => (false, "dialog-error-symbolic"),
        };
        self.imp().loading_indicator.set_visible(loading);
        self.imp().loading_indicator.set_progress(progress);
        self.set_icon_name(icon);
    }

    pub(crate) fn set_icon_name(&self, icon_name: &str) {
        self.imp().status_image.set_icon_name(Some(icon_name));
    }
}
