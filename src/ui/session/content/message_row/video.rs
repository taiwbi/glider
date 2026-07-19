use std::cell::Cell;
use std::cell::RefCell;
use std::sync::OnceLock;

use glib::clone;
use gettextrs::gettext;
use gtk::gdk;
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
        pub(super) message: glib::WeakRef<model::Message>,
        pub(super) is_animation: Cell<bool>,
        pub(super) downloaded_path: RefCell<Option<String>>,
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
                vec![glib::ParamSpecObject::builder::<model::Message>("message")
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
            self.click.connect_released(clone!(#[weak] obj, move |_, _, _, _| {
                obj.open_video();
            }));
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
    type Message = model::Message;

    fn set_message(&self, message: &Self::Message) {
        let imp = self.imp();

        let old_message = imp.message.upgrade();
        if old_message.as_ref() == Some(message) {
            return;
        }

        if let Some(old_message) = old_message {
            let handler_id = imp.handler_id.take().unwrap();
            old_message.disconnect(handler_id);
        }

        imp.message_bubble.update_from_message(message, true);

        let handler_id =
            message.connect_content_notify(clone!(#[weak(rename_to = obj)] self, move |message| {
                obj.update_content(message.content().0, &message.chat_().session_());
            }));
        imp.handler_id.replace(Some(handler_id));

        self.update_video_note_forward_label(message);

        self.update_content(message.content().0, &message.chat_().session_());

        imp.message.set(Some(message));
        self.notify("message");
    }
}

impl MessageVideo {
    fn update_video_note_forward_label(&self, message: &model::Message) {
        let imp = self.imp();

        if let Some(binding) = imp.forward_binding.take() {
            binding.unwatch();
        }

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

            let bind_forward = |label: &gtk::Label, expr: gtk::Expression, binding_cell: &RefCell<Option<gtk::ExpressionWatch>>| {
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

    fn update_content(
        &self,
        content: tdlib::enums::MessageContent,
        session: &model::ClientStateSession,
    ) {
        let imp = self.imp();

        let is_video_note = matches!(content, tdlib::enums::MessageContent::MessageVideoNote(_));
        if is_video_note {
            imp.message_bubble.add_css_class("video-note");
        } else {
            imp.message_bubble.remove_css_class("video-note");
        }

        let (caption, file, aspect_ratio, minithumbnail) =
            if let tdlib::enums::MessageContent::MessageAnimation(data) = content {
                imp.indicator.set_label("GIF");
                imp.is_animation.set(true);
                (
                    data.caption,
                    data.animation.animation,
                    data.animation.width as f64 / data.animation.height as f64,
                    data.animation.minithumbnail,
                )
            } else if let tdlib::enums::MessageContent::MessageVideo(data) = content {
                self.update_remaining_time(data.video.duration as i64);
                imp.is_animation.set(false);
                (
                    data.caption,
                    data.video.video,
                    data.video.width as f64 / data.video.height as f64,
                    data.video.minithumbnail,
                )
            } else if let tdlib::enums::MessageContent::MessageVideoNote(data) = content {
                self.update_remaining_time(data.video_note.duration as i64);
                imp.is_animation.set(false);
                (
                    tdlib::types::FormattedText { text: String::new(), entities: vec![] },
                    data.video_note.video,
                    1.0,
                    data.video_note.minithumbnail,
                )
            } else {
                unreachable!();
            };

        let caption = utils::parse_formatted_text(caption);
        imp.message_bubble.set_label(caption);

        imp.picture.set_aspect_ratio(aspect_ratio);

        if file.local.is_downloading_completed {
            imp.downloaded_path.replace(Some(file.local.path.clone()));
            self.load_video(&file.local.path);
        } else {
            imp.downloaded_path.replace(None);
            imp.picture.set_paintable(
                minithumbnail
                    .and_then(|m| {
                        gdk::Texture::from_bytes(&glib::Bytes::from_owned(glib::base64_decode(
                            &m.data,
                        )))
                        .ok()
                    })
                    .as_ref(),
            );

            let file_id = file.id;
            utils::spawn(clone!(#[weak(rename_to = obj)] self, #[weak] session, async move {
                obj.download_video(file_id, &session).await;
            }));
        }
    }

    async fn download_video(&self, file_id: i32, session: &model::ClientStateSession) {
        match session.download_file(file_id).await {
            Ok(file) => {
                self.imp().downloaded_path.replace(Some(file.local.path.clone()));
                self.load_video(&file.local.path);
            }
            Err(e) => {
                log::warn!("Failed to download a video: {e:?}");
            }
        }
    }

    fn load_video(&self, path: &str) {
        let imp = self.imp();

        let media = gtk::MediaFile::for_filename(path);
        media.set_muted(true);
        media.set_loop(true);
        media.play();

        if !imp.is_animation.get() {
            media.connect_timestamp_notify(clone!(#[weak(rename_to = obj)] self, move |media| {
                let time = (media.duration() - media.timestamp()) / i64::pow(10, 6);
                obj.update_remaining_time(time);
            }));
        }

        imp.picture.set_paintable(Some(&media));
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
        let Some(message) = self.imp().message.upgrade() else {
            return;
        };

        if let Some(window) = self.root().and_downcast::<ui::Window>() {
            window.media_viewer().show_message(&message);
            return;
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
