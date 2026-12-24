use std::cell::RefCell;
use std::sync::OnceLock;

use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::CompositeTemplate;

use crate::ui;

mod imp {
    use super::*;

    #[derive(Debug, Default, CompositeTemplate)]
    #[template(resource = "/app/drey/paper-plane/ui/session/content/message_row/label.ui")]
    pub(crate) struct MessageLabel {
        pub(super) indicators: RefCell<Option<ui::MessageIndicators>>,
        pub(super) indicators_size: RefCell<Option<(i32, i32)>>,
        #[template_child]
        pub(super) rich_text: TemplateChild<ui::RichTextView>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for MessageLabel {
        const NAME: &'static str = "PaplMessageLabel";
        type Type = super::MessageLabel;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
            klass.set_css_name("messagelabel");
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for MessageLabel {
        fn properties() -> &'static [glib::ParamSpec] {
            static PROPERTIES: OnceLock<Vec<glib::ParamSpec>> = OnceLock::new();
            PROPERTIES.get_or_init(|| {
                vec![
                    glib::ParamSpecString::builder("label")
                        .explicit_notify()
                        .build(),
                    glib::ParamSpecObject::builder::<ui::MessageIndicators>("indicators")
                        .construct_only()
                        .build(),
                ]
            })
        }

        fn set_property(&self, _id: usize, value: &glib::Value, pspec: &glib::ParamSpec) {
            let obj = self.obj();
            match pspec.name() {
                "label" => obj.set_label(value.get().unwrap()),
                "indicators" => obj.set_indicators(value.get().unwrap()),
                _ => unimplemented!(),
            }
        }

        fn property(&self, _id: usize, pspec: &glib::ParamSpec) -> glib::Value {
            let obj = self.obj();
            match pspec.name() {
                "label" => obj.label().to_value(),
                "indicators" => obj.indicators().to_value(),
                _ => unimplemented!(),
            }
        }

        fn dispose(&self) {
            self.rich_text.unparent();
            if let Some(indicators) = self.indicators.take() {
                indicators.unparent();
            }
        }
    }

    impl WidgetImpl for MessageLabel {
        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let obj = self.obj();

            if let Some(indicators) = self.indicators.borrow().as_ref() {
                let (_, indicators_size) = indicators.preferred_size();
                let new_size = (indicators_size.width(), indicators_size.height());
                if self.indicators_size.replace(Some(new_size)) != Some(new_size) {
                    obj.update_trailing_space(&indicators_size);
                }

                let (mut minimum, mut natural, minimum_baseline, natural_baseline) =
                    self.rich_text.measure(orientation, for_size);
                let (indicators_min, indicators_nat, _, _) =
                    indicators.measure(orientation, for_size);
                minimum = minimum.max(indicators_min);
                natural = natural.max(indicators_nat);

                (minimum, natural, minimum_baseline, natural_baseline)
            } else {
                self.rich_text.measure(orientation, for_size)
            }
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            self.rich_text.allocate(width, height, baseline, None);
            if let Some(indicators) = self.indicators.borrow().as_ref() {
                indicators.allocate(width, height, baseline, None);
            }
        }

        fn request_mode(&self) -> gtk::SizeRequestMode {
            self.rich_text.request_mode()
        }
    }
}

glib::wrapper! {
    pub(crate) struct MessageLabel(ObjectSubclass<imp::MessageLabel>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl MessageLabel {
    fn update_trailing_space(&self, indicators_size: &gtk::Requisition) {
        self.imp()
            .rich_text
            .set_trailing_space(Some((indicators_size.width(), indicators_size.height())));
    }

    pub(crate) fn label(&self) -> String {
        self.imp().rich_text.plain_text()
    }

    pub(crate) fn has_content(&self) -> bool {
        self.imp().rich_text.has_content()
    }

    /// Sets unformatted text. Telegram formatted content should use
    /// `set_formatted_text` so entities are never flattened into markup strings.
    pub(crate) fn set_label(&self, label: String) {
        let changed = self.label() != label;
        self.imp().rich_text.set_plain_text(label);
        if changed {
            self.notify("label");
        }
    }

    pub(crate) fn set_formatted_text(&self, text: tdlib::types::FormattedText) {
        let changed = self.label() != text.text;
        self.imp().rich_text.set_formatted_text(text);
        if changed {
            self.notify("label");
        }
    }

    #[allow(dead_code)]
    pub(crate) fn set_telegram_rich_text(
        &self,
        text: tdlib::enums::RichText,
        session: Option<&crate::model::ClientStateSession>,
    ) {
        self.imp().rich_text.set_telegram_rich_text(text, session);
        self.notify("label");
    }

    pub(crate) fn set_rich_message(
        &self,
        message: tdlib::types::RichMessage,
        session: Option<&crate::model::ClientStateSession>,
        source_message: Option<&crate::model::Message>,
        chat_id: i64,
        message_id: i64,
    ) {
        self.imp().rich_text.set_rich_message(
            message,
            session,
            source_message,
            chat_id,
            message_id,
        );
        self.notify("label");
    }

    pub(crate) fn add_label_class(&self, class: &str) {
        self.imp().rich_text.add_content_class(class);
    }

    pub(crate) fn indicators(&self) -> Option<ui::MessageIndicators> {
        self.imp().indicators.borrow().clone()
    }

    pub(crate) fn set_indicators(&self, indicators: Option<ui::MessageIndicators>) {
        let imp = self.imp();
        let old = imp.indicators.replace(indicators);
        if old == *imp.indicators.borrow() {
            return;
        }

        if let Some(old) = old {
            old.unparent();
        }
        if let Some(indicators) = imp.indicators.borrow().as_ref() {
            indicators.set_parent(self);
            let (_, size) = indicators.preferred_size();
            imp.indicators_size
                .replace(Some((size.width(), size.height())));
            self.update_trailing_space(&size);
        } else {
            imp.indicators_size.replace(None);
            imp.rich_text.set_trailing_space(None);
        }
        self.notify("indicators");
        self.queue_resize();
    }
}
