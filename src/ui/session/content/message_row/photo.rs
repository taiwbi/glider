use std::cell::RefCell;
use std::sync::OnceLock;

use glib::clone;
use glib::closure;
use gtk::gio;
use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::CompositeTemplate;

use crate::model;
use crate::ui;
use crate::ui::MessageBaseExt;
use crate::utils;

mod imp {
    use super::*;

    #[derive(Debug, Default, CompositeTemplate)]
    #[template(resource = "/app/drey/paper-plane/ui/session/content/message_row/photo.ui")]
    pub(crate) struct MessagePhoto {
        pub(super) binding: RefCell<Option<gtk::ExpressionWatch>>,
        pub(super) handler_id: RefCell<Option<glib::SignalHandlerId>>,
        pub(super) message: glib::WeakRef<glib::Object>,
        #[template_child]
        pub(super) message_bubble: TemplateChild<ui::MessageBubble>,
        #[template_child]
        pub(super) picture: TemplateChild<ui::MediaPicture>,
        #[template_child]
        pub(super) spoiler: TemplateChild<ui::SpoilerBin>,
        #[template_child]
        pub(super) click: TemplateChild<gtk::GestureClick>,
        #[template_child]
        pub(super) download_button: TemplateChild<ui::FileTransferButton>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for MessagePhoto {
        const NAME: &'static str = "PaplMessagePhoto";
        type Type = super::MessagePhoto;
        type ParentType = ui::MessageBase;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for MessagePhoto {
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

        fn constructed(&self) {
            self.parent_constructed();

            let obj = self.obj();
            obj.connect_scale_factor_notify(|obj| {
                if let Some(message) = obj.imp().message.upgrade() {
                    obj.update_photo(&message);
                }
            });

            self.picture.preview().connect_load_error(clone!(
                #[weak]
                obj,
                move |_, error| {
                    if let Some(transfer) = obj.imp().download_button.transfer() {
                        if transfer.is_ready() {
                            transfer.fail(error);
                        }
                    }
                }
            ));
            self.download_button.connect_transfer_changed(clone!(
                #[weak]
                obj,
                move |_| obj.sync_transfer()
            ));
            self.click.connect_released(clone!(
                #[weak]
                obj,
                move |_, _, _, _| {
                    obj.open_photo();
                }
            ));
        }

        fn dispose(&self) {
            if let Some(message) = self.message.upgrade() {
                if let Some(handler) = self.handler_id.take() {
                    message.disconnect(handler);
                }
            }
            if let Some(binding) = self.binding.take() {
                binding.unwatch();
            }
            self.download_button
                .set_transfer(None::<&model::FileTransfer>);
            self.picture.preview().reset();
            self.dispose_template();
        }
    }

    impl WidgetImpl for MessagePhoto {}
    impl ui::MessageBaseImpl for MessagePhoto {}
}

glib::wrapper! {
    pub(crate) struct MessagePhoto(ObjectSubclass<imp::MessagePhoto>)
        @extends gtk::Widget, ui::MessageBase,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl ui::MessageBaseExt for MessagePhoto {
    type Message = glib::Object;

    fn set_message(&self, message: &Self::Message) {
        let imp = self.imp();

        let old_message = imp.message.upgrade();
        if old_message.as_ref() == Some(message) {
            return;
        }

        if let Some(binding) = imp.binding.take() {
            binding.unwatch();
        }

        if let Some(old_message) = old_message {
            if let Some(handler_id) = imp.handler_id.take() {
                old_message.disconnect(handler_id);
            }
        }

        imp.message.set(Some(message));
        imp.download_button
            .set_transfer(None::<&model::FileTransfer>);
        imp.picture.preview().reset();

        if let Some(msg) = message.downcast_ref::<model::Message>() {
            imp.spoiler.set_message(Some(msg));
            imp.message_bubble.update_from_message(msg, true);

            let caption_binding = model::Message::this_expression("content")
                .chain_closure::<model::BoxedFormattedText>(closure!(
                    |_: model::Message, content: model::BoxedMessageContent| {
                        photo_caption(content.0)
                    }
                ))
                .bind(&*imp.message_bubble, "formatted-text", Some(msg));
            imp.binding.replace(Some(caption_binding));

            let handler_id = msg.connect_content_notify(clone!(
                #[weak(rename_to = obj)]
                self,
                move |msg| {
                    obj.update_photo(msg.upcast_ref());
                }
            ));
            imp.handler_id.replace(Some(handler_id));
        } else if let Some(sponsored) = message.downcast_ref::<model::SponsoredMessage>() {
            imp.spoiler.set_message(None);
            imp.message_bubble.update_from_sponsored_message(sponsored);

            let caption_binding = model::SponsoredMessage::this_expression("content")
                .chain_closure::<model::BoxedFormattedText>(closure!(
                    |_: model::SponsoredMessage, content: model::BoxedMessageContent| {
                        photo_caption(content.0)
                    }
                ))
                .bind(&*imp.message_bubble, "formatted-text", Some(sponsored));
            imp.binding.replace(Some(caption_binding));
        } else {
            unreachable!("Unexpected message type: {:?}", message);
        }

        self.update_photo(message);

        self.notify("message");
    }
}

impl MessagePhoto {
    fn update_photo(&self, message: &glib::Object) {
        let content = if let Some(msg) = message.downcast_ref::<model::Message>() {
            msg.content().0
        } else if let Some(sponsored) = message.downcast_ref::<model::SponsoredMessage>() {
            sponsored.content().0
        } else {
            return;
        };
        let auto_download_kind = model::AutoDownloadKind::for_content(&content);

        if let tdlib::enums::MessageContent::MessagePhoto(data) = content {
            let imp = self.imp();
            let photo_size = utils::select_photo_size(data.photo.sizes, self.scale_factor());
            if let Some(size) = &photo_size {
                imp.picture.preview().set_source_file(&size.photo);
            }
            imp.picture
                .preview()
                .show_minithumbnail(data.photo.minithumbnail);
            let Some(photo_size) = photo_size else {
                imp.picture.set_aspect_ratio(1.0);
                imp.download_button
                    .set_transfer(None::<&model::FileTransfer>);
                imp.download_button.set_visible(false);
                return;
            };

            let aspect_ratio = if photo_size.height > 0 {
                photo_size.width as f64 / photo_size.height as f64
            } else {
                1.0
            };
            imp.picture.set_aspect_ratio(aspect_ratio);
            imp.download_button.set_visible(true);
            if let Some(msg) = message.downcast_ref::<model::Message>() {
                imp.download_button.set_file(msg, &photo_size.photo);
            } else if let Some(sponsored) = message.downcast_ref::<model::SponsoredMessage>() {
                imp.download_button.set_sponsored_file(
                    &sponsored.chat(),
                    auto_download_kind,
                    &photo_size.photo,
                );
            }
            self.sync_transfer();
        }
    }

    fn sync_transfer(&self) {
        if let Some(path) = self.imp().download_button.preview_path() {
            self.imp().picture.preview().set_downloaded(true);
            self.imp().picture.preview().load_file(path, false);
        } else {
            self.imp().picture.preview().set_downloaded(false);
        }
    }

    fn open_photo(&self) {
        if self.imp().spoiler.reveal() {
            return;
        }
        if self.imp().download_button.handle_transfer() {
            return;
        }
        let Some(message) = self.imp().message.upgrade() else {
            return;
        };

        if let Some(msg) = message.downcast_ref::<model::Message>() {
            if let Some(window) = self.root().and_downcast::<ui::Window>() {
                window.media_viewer().show_message(msg);
                return;
            }
        } else if let Some(sponsored) = message.downcast_ref::<model::SponsoredMessage>() {
            let sponsored_click = sponsored.clone();
            utils::spawn(async move {
                if let Err(error) = sponsored_click.click(true, false).await {
                    log::warn!("Failed to record sponsored media click: {error:?}");
                }
            });
            if let Some(window) = self.root().and_downcast::<ui::Window>() {
                window.media_viewer().show_sponsored_message(sponsored);
                return;
            }
        }

        if let Some(path) = self.imp().download_button.ready_path().as_ref() {
            let file = gio::File::for_path(path);
            let launcher = gtk::FileLauncher::new(Some(&file));
            launcher.launch(gtk::Window::NONE, gio::Cancellable::NONE, |_| {});
        }
    }
}

fn photo_caption(content: tdlib::enums::MessageContent) -> model::BoxedFormattedText {
    if let tdlib::enums::MessageContent::MessagePhoto(data) = content {
        model::BoxedFormattedText(data.caption)
    } else {
        model::BoxedFormattedText(tdlib::types::FormattedText {
            text: String::new(),
            entities: Vec::new(),
        })
    }
}
