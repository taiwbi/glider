use std::cell::Cell;
use std::cell::RefCell;
use std::sync::OnceLock;

use gettextrs::gettext;
use glib::clone;
use gtk::gio;
use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::CompositeTemplate;

use crate::expressions;
use crate::model;
use crate::ui;
use crate::ui::MessageBaseExt;
use crate::utils;

mod imp {
    use super::*;

    #[derive(Debug, Default, CompositeTemplate)]
    #[template(resource = "/app/drey/paper-plane/ui/session/content/message_row/video.ui")]
    pub(crate) struct MessageVideo {
        pub(super) handler_id: RefCell<Option<glib::SignalHandlerId>>,
        pub(super) message: glib::WeakRef<glib::Object>,
        pub(super) is_animation: Cell<bool>,
        pub(super) file_id: Cell<i32>,
        pub(super) content_kind: Cell<u8>,
        pub(super) downloaded_path: RefCell<Option<String>>,
        pub(super) generation: Cell<u64>,
        pub(super) player: RefCell<Option<ui::SoftwareVideoPlayer>>,
        pub(super) position_source: RefCell<Option<glib::SourceId>>,
        pub(super) forward_binding: RefCell<Option<gtk::ExpressionWatch>>,
        #[template_child]
        pub(super) video_note_forward_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub(super) message_bubble: TemplateChild<ui::MessageBubble>,
        #[template_child]
        pub(super) picture: TemplateChild<ui::MediaPicture>,
        #[template_child]
        pub(super) indicator: TemplateChild<gtk::Label>,
        #[template_child]
        pub(super) click: TemplateChild<gtk::GestureClick>,
        #[template_child]
        pub(super) download_button: TemplateChild<ui::FileTransferButton>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for MessageVideo {
        const NAME: &'static str = "PaplMessageVideo";
        type Type = super::MessageVideo;
        type ParentType = ui::MessageBase;

        fn class_init(klass: &mut Self::Class) {
            Self::bind_template(klass);
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for MessageVideo {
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
            self.download_button.connect_transfer_changed(clone!(
                #[weak]
                obj,
                move |_| obj.sync_transfer()
            ));
            self.click.connect_released(clone!(
                #[weak]
                obj,
                move |_, _, _, _| {
                    obj.open_video();
                }
            ));
        }

        fn dispose(&self) {
            self.obj().stop_video();
            if let Some(message) = self.message.upgrade() {
                if let Some(handler) = self.handler_id.take() {
                    message.disconnect(handler);
                }
            }
            if let Some(binding) = self.forward_binding.take() {
                binding.unwatch();
            }
            self.download_button
                .set_transfer(None::<&model::FileTransfer>);
            self.picture.preview().reset();
            self.dispose_template();
        }
    }

    impl WidgetImpl for MessageVideo {}
    impl ui::MessageBaseImpl for MessageVideo {}
}

glib::wrapper! {
    pub(crate) struct MessageVideo(ObjectSubclass<imp::MessageVideo>)
        @extends gtk::Widget, ui::MessageBase,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl ui::MessageBaseExt for MessageVideo {
    type Message = glib::Object;

    fn set_message(&self, message: &Self::Message) {
        let imp = self.imp();

        let old_message = imp.message.upgrade();
        if old_message.as_ref() == Some(message) {
            return;
        }

        if let Some(old_message) = old_message {
            if let Some(handler_id) = imp.handler_id.take() {
                old_message.disconnect(handler_id);
            }
        }

        self.stop_video();
        imp.file_id.set(0);
        imp.content_kind.set(0);
        imp.picture.preview().reset();
        imp.download_button
            .set_transfer(None::<&model::FileTransfer>);
        imp.message.set(Some(message));

        if let Some(msg) = message.downcast_ref::<model::Message>() {
            imp.message_bubble.update_from_message(msg, true);

            let handler_id = msg.connect_content_notify(clone!(
                #[weak(rename_to = obj)]
                self,
                move |msg| {
                    obj.update_content(msg.upcast_ref());
                }
            ));
            imp.handler_id.replace(Some(handler_id));
            self.update_video_note_forward_label(Some(msg));
        } else if let Some(sponsored) = message.downcast_ref::<model::SponsoredMessage>() {
            imp.message_bubble.update_from_sponsored_message(sponsored);
            self.update_video_note_forward_label(None);
        } else {
            unreachable!("Unexpected message type: {:?}", message);
        }

        self.update_content(message);

        self.notify("message");
    }
}

impl MessageVideo {
    fn update_video_note_forward_label(&self, message: Option<&model::Message>) {
        let imp = self.imp();

        if let Some(binding) = imp.forward_binding.take() {
            binding.unwatch();
        }

        let Some(message) = message else {
            imp.video_note_forward_label.set_visible(false);
            return;
        };

        let is_video_note = matches!(
            message.content().0,
            tdlib::enums::MessageContent::MessageVideoNote(_)
        );

        if !is_video_note {
            imp.video_note_forward_label.set_visible(false);
            return;
        }

        if let Some(forward_info) = message.forward_info() {
            imp.video_note_forward_label.set_visible(true);

            let bind_forward =
                |label: &gtk::Label,
                 expr: gtk::Expression,
                 binding_cell: &RefCell<Option<gtk::ExpressionWatch>>| {
                    let fmt = gtk::ClosureExpression::new::<String>(
                        [&expr],
                        gtk::glib::closure!(|_: Option<glib::Object>, name: String| -> String {
                            gettext("Forwarded from {}").replace("{}", &name)
                        }),
                    );
                    let binding = fmt.bind(label, "label", glib::Object::NONE);
                    binding_cell.replace(Some(binding));
                };

            match forward_info.origin() {
                model::MessageForwardOrigin::User(user) => {
                    let expr = expressions::user_display_name(
                        &gtk::ConstantExpression::new(&user).upcast(),
                    );
                    bind_forward(&imp.video_note_forward_label, expr, &imp.forward_binding);
                }
                model::MessageForwardOrigin::Chat { chat, .. }
                | model::MessageForwardOrigin::Channel { chat, .. } => {
                    let expr = expressions::chat_display_name(
                        &gtk::ConstantExpression::new(&chat).upcast(),
                    );
                    bind_forward(&imp.video_note_forward_label, expr, &imp.forward_binding);
                }
                model::MessageForwardOrigin::HiddenUser { sender_name }
                | model::MessageForwardOrigin::MessageImport { sender_name } => {
                    imp.video_note_forward_label
                        .set_label(&gettext("Forwarded from {}").replace("{}", &sender_name));
                }
            }
        } else {
            imp.video_note_forward_label.set_visible(false);
        }
    }

    fn update_content(&self, message: &glib::Object) {
        let (content, chat) = if let Some(msg) = message.downcast_ref::<model::Message>() {
            (msg.content().0, msg.chat_())
        } else if let Some(sponsored) = message.downcast_ref::<model::SponsoredMessage>() {
            (sponsored.content().0, sponsored.chat())
        } else {
            return;
        };
        let session = chat.session_();
        let auto_download_kind = model::AutoDownloadKind::for_content(&content);
        let imp = self.imp();
        let kind = match &content {
            tdlib::enums::MessageContent::MessageAnimation(_) => 1,
            tdlib::enums::MessageContent::MessageVideo(_) => 2,
            tdlib::enums::MessageContent::MessageVideoNote(_) => 3,
            _ => return,
        };

        let is_video_note = matches!(content, tdlib::enums::MessageContent::MessageVideoNote(_));
        if is_video_note {
            imp.message_bubble.add_css_class("video-note");
        } else {
            imp.message_bubble.remove_css_class("video-note");
        }

        let (caption, file, aspect_ratio, minithumbnail, thumbnail) =
            if let tdlib::enums::MessageContent::MessageAnimation(data) = content {
                imp.indicator.set_label("GIF");
                imp.is_animation.set(true);
                let aspect_ratio = if data.animation.height > 0 {
                    data.animation.width as f64 / data.animation.height as f64
                } else {
                    1.0
                };
                (
                    data.caption,
                    data.animation.animation,
                    aspect_ratio,
                    data.animation.minithumbnail,
                    data.animation.thumbnail,
                )
            } else if let tdlib::enums::MessageContent::MessageVideo(data) = content {
                self.update_remaining_time(data.video.duration as i64);
                imp.is_animation.set(false);
                let aspect_ratio = if data.video.height > 0 {
                    data.video.width as f64 / data.video.height as f64
                } else {
                    1.0
                };
                (
                    data.caption,
                    data.video.video,
                    aspect_ratio,
                    data.video.minithumbnail,
                    data.video.thumbnail,
                )
            } else if let tdlib::enums::MessageContent::MessageVideoNote(data) = content {
                self.update_remaining_time(data.video_note.duration as i64);
                imp.is_animation.set(false);
                (
                    tdlib::types::FormattedText {
                        text: String::new(),
                        entities: vec![],
                    },
                    data.video_note.video,
                    1.0,
                    data.video_note.minithumbnail,
                    data.video_note.thumbnail,
                )
            } else {
                unreachable!();
            };

        let same_path = imp
            .downloaded_path
            .borrow()
            .as_ref()
            .is_some_and(|path| !path.is_empty() && path == &file.local.path);
        if imp.content_kind.replace(kind) != kind || (imp.file_id.get() != file.id && !same_path) {
            self.stop_video();
            imp.picture.preview().reset();
        }
        imp.file_id.set(file.id);
        imp.picture.preview().set_source_file(&file);
        self.update_video_note_forward_label(message.downcast_ref::<model::Message>());
        imp.message_bubble.set_formatted_text(caption);

        imp.picture.set_aspect_ratio(aspect_ratio);

        imp.picture
            .preview()
            .show_thumbnail(thumbnail, minithumbnail, &session);
        if let Some(msg) = message.downcast_ref::<model::Message>() {
            imp.download_button.set_file(msg, &file);
        } else {
            imp.download_button
                .set_sponsored_file(&chat, auto_download_kind, &file);
        }
        self.sync_transfer();
    }

    fn sync_transfer(&self) {
        let imp = self.imp();
        if let Some(path) = imp.download_button.preview_path() {
            if imp.downloaded_path.borrow().as_ref() != Some(&path) {
                self.load_video(&path);
            }
        } else {
            if imp.player.borrow().is_some() {
                self.stop_video();
            }
            imp.picture.preview().set_downloaded(false);
        }
    }

    fn stop_video(&self) {
        let imp = self.imp();
        imp.generation.set(imp.generation.get().wrapping_add(1));
        if let Some(source) = imp.position_source.take() {
            source.remove();
        }
        if let Some(player) = imp.player.take() {
            player.shutdown();
            imp.picture.preview().restore_thumbnail();
        }
        imp.downloaded_path.replace(None);
    }

    fn load_video(&self, path: &str) {
        self.stop_video();
        let imp = self.imp();
        let generation = imp.generation.get();
        imp.downloaded_path.replace(Some(path.to_owned()));
        let player = match ui::SoftwareVideoPlayer::new(
            path,
            true,
            clone!(
                #[weak(rename_to = obj)]
                self,
                move |texture| {
                    if obj.imp().generation.get() == generation {
                        obj.imp().picture.preview().set_paintable(Some(texture));
                    }
                }
            ),
            clone!(
                #[weak(rename_to = obj)]
                self,
                move |error| {
                    if obj.imp().generation.get() == generation {
                        obj.stop_video();
                        if let Some(transfer) = obj.imp().download_button.transfer() {
                            transfer.fail(error);
                        }
                    }
                }
            ),
        ) {
            Ok(player) => player,
            Err(error) => {
                log::warn!("Failed to create a video player: {error:?}");
                imp.downloaded_path.replace(None);
                if let Some(transfer) = imp.download_button.transfer() {
                    transfer.fail(&error.to_string());
                }
                return;
            }
        };

        if !player.play() {
            imp.downloaded_path.replace(None);
            return;
        }

        if !imp.is_animation.get() {
            let source = glib::timeout_add_local(
                std::time::Duration::from_millis(500),
                clone!(
                    #[weak(rename_to = obj)]
                    self,
                    #[upgrade_or]
                    glib::ControlFlow::Break,
                    move || {
                        let imp = obj.imp();
                        if imp.generation.get() != generation {
                            return glib::ControlFlow::Break;
                        }
                        if let Some((position, duration)) = imp
                            .player
                            .borrow()
                            .as_ref()
                            .and_then(ui::SoftwareVideoPlayer::position_and_duration)
                        {
                            obj.update_remaining_time(duration.saturating_sub(position) as i64);
                        }
                        glib::ControlFlow::Continue
                    }
                ),
            );
            imp.position_source.replace(Some(source));
        }

        imp.player.replace(Some(player));
    }

    fn update_remaining_time(&self, time: i64) {
        let imp = self.imp();
        let seconds = time % 60;
        let minutes = (time % (60 * 60)) / 60;
        let hours = time / (60 * 60);

        if hours > 0 {
            imp.indicator
                .set_label(&format!("{hours}:{minutes:02}:{seconds:02}"));
        } else {
            imp.indicator.set_label(&format!("{minutes}:{seconds:02}"));
        }
    }

    fn open_video(&self) {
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

        if self.imp().is_animation.get() {
            return;
        }

        if let Some(path) = self.imp().downloaded_path.borrow().as_ref() {
            let file_uri = gio::File::for_path(path);
            let launcher = gtk::FileLauncher::new(Some(&file_uri));
            launcher.launch(gtk::Window::NONE, gio::Cancellable::NONE, |_| {});
        }
    }
}
