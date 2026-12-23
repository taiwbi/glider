mod emoji_page;
mod gif_item;
mod gif_page;
mod sticker_page;

use std::cell::Cell;
use std::cell::RefCell;
use std::sync::OnceLock;

use glib::clone;
use glib::subclass::Signal;
use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::CompositeTemplate;

pub(crate) use self::emoji_page::MediaPickerEmojiPage;
pub(crate) use self::gif_item::GifItem;
pub(crate) use self::gif_page::MediaPickerGifPage;
pub(crate) use self::sticker_page::MediaPickerStickerPage;
use crate::model;
use crate::utils;

mod imp {
    use super::*;

    #[derive(Debug, Default, CompositeTemplate)]
    #[template(resource = "/app/drey/paper-plane/ui/components/media_picker/media_picker.ui")]
    pub(crate) struct MediaPicker {
        pub(super) chat: glib::WeakRef<model::Chat>,
        pub(super) topic: RefCell<Option<tdlib::enums::MessageTopic>>,
        pub(super) reply_to_message_id: Cell<i64>,
        pub(super) generation: Cell<u64>,
        #[template_child]
        pub(super) stack: TemplateChild<adw::ViewStack>,
        #[template_child]
        pub(super) sticker_page: TemplateChild<MediaPickerStickerPage>,
        #[template_child]
        pub(super) gif_page: TemplateChild<MediaPickerGifPage>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for MediaPicker {
        const NAME: &'static str = "PaplMediaPicker";
        type Type = super::MediaPicker;
        type ParentType = gtk::Popover;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for MediaPicker {
        fn signals() -> &'static [Signal] {
            static SIGNALS: OnceLock<Vec<Signal>> = OnceLock::new();
            SIGNALS.get_or_init(|| {
                vec![
                    Signal::builder("emoji-picked")
                        .param_types([str::static_type()])
                        .build(),
                    Signal::builder("message-sent").build(),
                ]
            })
        }

        fn properties() -> &'static [glib::ParamSpec] {
            static PROPERTIES: OnceLock<Vec<glib::ParamSpec>> = OnceLock::new();
            PROPERTIES.get_or_init(|| {
                vec![glib::ParamSpecObject::builder::<model::Chat>("chat")
                    .explicit_notify()
                    .build()]
            })
        }

        fn set_property(&self, _id: usize, value: &glib::Value, pspec: &glib::ParamSpec) {
            match pspec.name() {
                "chat" => self.obj().set_chat(value.get().unwrap()),
                _ => unimplemented!(),
            }
        }

        fn property(&self, _id: usize, pspec: &glib::ParamSpec) -> glib::Value {
            match pspec.name() {
                "chat" => self.obj().chat().to_value(),
                _ => unimplemented!(),
            }
        }

        fn constructed(&self) {
            self.parent_constructed();

            let obj = self.obj();

            obj.set_position(gtk::PositionType::Top);

            self.stack.connect_visible_child_notify(clone!(
                #[weak]
                obj,
                move |_| {
                    obj.ensure_visible_page_loaded();
                }
            ));

            obj.connect_map(|obj| {
                obj.ensure_visible_page_loaded();
            });

            // Refetch sticker and GIF metadata the next time the picker is opened
            obj.connect_closed(|obj| {
                let imp = obj.imp();
                imp.sticker_page.reset();
                imp.gif_page.reset();
            });
        }
    }

    impl WidgetImpl for MediaPicker {}
    impl PopoverImpl for MediaPicker {}
}

glib::wrapper! {
    pub(crate) struct MediaPicker(ObjectSubclass<imp::MediaPicker>)
        @extends gtk::Popover, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::Native, gtk::ShortcutManager;
}

impl MediaPicker {
    pub(crate) fn new() -> Self {
        glib::Object::new()
    }

    pub(crate) fn chat(&self) -> Option<model::Chat> {
        self.imp().chat.upgrade()
    }

    pub(crate) fn set_chat(&self, chat: Option<model::Chat>) {
        if self.chat() == chat {
            return;
        }

        self.imp().chat.set(chat.as_ref());
        self.notify("chat");
    }

    pub(crate) fn set_reply_to_message_id(&self, message_id: i64) {
        self.imp().reply_to_message_id.set(message_id);
    }

    pub(crate) fn topic(&self) -> Option<tdlib::enums::MessageTopic> {
        self.imp().topic.borrow().clone()
    }

    pub(crate) fn reply_to_message_id(&self) -> i64 {
        self.imp().reply_to_message_id.get()
    }

    pub(crate) fn set_topic(&self, topic: Option<tdlib::enums::MessageTopic>) {
        self.imp().topic.replace(topic);
        self.imp()
            .generation
            .set(self.imp().generation.get().wrapping_add(1));
    }

    pub(crate) async fn send(&self, content: tdlib::enums::InputMessageContent) {
        let Some(chat) = self.chat() else {
            return;
        };
        let client_id = chat.session_().client_().id();
        let topic = self.imp().topic.borrow().clone();
        let reply_id = self.imp().reply_to_message_id.get();
        let generation = self.imp().generation.get();

        let result = tdlib::functions::send_message(
            chat.id(),
            topic.clone(),
            self.reply_to(),
            None,
            content,
            client_id,
        )
        .await;
        match result {
            Ok(_) => {
                if self.chat().as_ref() == Some(&chat)
                    && *self.imp().topic.borrow() == topic
                    && self.imp().reply_to_message_id.get() == reply_id
                    && self.imp().generation.get() == generation
                {
                    self.message_sent();
                }
            }
            Err(e) => {
                log::warn!("Error sending a media message: {e:?}");
                utils::show_toast(self, e.message);
            }
        }
    }

    pub(crate) async fn send_inline_result(&self, query_id: i64, result_id: String) {
        let Some(chat) = self.chat() else {
            return;
        };
        let client_id = chat.session_().client_().id();
        let topic = self.imp().topic.borrow().clone();
        let reply_id = self.imp().reply_to_message_id.get();
        let generation = self.imp().generation.get();

        let result = tdlib::functions::send_inline_query_result_message(
            chat.id(),
            topic.clone(),
            self.reply_to(),
            None,
            query_id,
            result_id,
            false,
            client_id,
        )
        .await;
        match result {
            Ok(_) => {
                if self.chat().as_ref() == Some(&chat)
                    && *self.imp().topic.borrow() == topic
                    && self.imp().reply_to_message_id.get() == reply_id
                    && self.imp().generation.get() == generation
                {
                    self.message_sent();
                }
            }
            Err(e) => {
                log::warn!("Error sending an inline query result: {e:?}");
                utils::show_toast(self, e.message);
            }
        }
    }

    pub(crate) fn emit_emoji_picked(&self, emoji: &str) {
        self.emit_by_name::<()>("emoji-picked", &[&emoji]);
    }

    pub(crate) fn connect_emoji_picked<F: Fn(&Self, &str) + 'static>(
        &self,
        f: F,
    ) -> glib::SignalHandlerId {
        self.connect_local("emoji-picked", true, move |values| {
            let obj = values[0].get::<Self>().unwrap();
            let emoji = values[1].get::<&str>().unwrap();
            f(&obj, emoji);

            None
        })
    }

    pub(crate) fn connect_message_sent<F: Fn(&Self) + 'static>(
        &self,
        f: F,
    ) -> glib::SignalHandlerId {
        self.connect_local("message-sent", true, move |values| {
            let obj = values[0].get::<Self>().unwrap();
            f(&obj);

            None
        })
    }

    fn message_sent(&self) {
        self.emit_by_name::<()>("message-sent", &[]);
        self.popdown();
    }

    fn reply_to(&self) -> Option<tdlib::enums::InputMessageReplyTo> {
        let message_id = self.imp().reply_to_message_id.get();
        (message_id != 0).then(|| {
            tdlib::enums::InputMessageReplyTo::Message(tdlib::types::InputMessageReplyToMessage {
                message_id,
                quote: None,
                checklist_task_id: 0,
                poll_option_id: String::new(),
            })
        })
    }

    fn ensure_visible_page_loaded(&self) {
        let imp = self.imp();
        match imp.stack.visible_child_name().as_deref() {
            Some("stickers") => imp.sticker_page.ensure_loaded(),
            Some("gifs") => imp.gif_page.ensure_loaded(),
            _ => {}
        }
    }
}

impl Default for MediaPicker {
    fn default() -> Self {
        Self::new()
    }
}
