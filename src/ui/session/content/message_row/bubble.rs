use std::cell::Cell;
use std::cell::OnceCell;
use std::cell::RefCell;
use std::collections::hash_map::DefaultHasher;
use std::hash::Hash;
use std::hash::Hasher;
use std::sync::OnceLock;

use adw::prelude::*;
use gettextrs::gettext;
use gtk::glib;
use gtk::subclass::prelude::*;
use gtk::CompositeTemplate;

use crate::expressions;
use crate::model;
use crate::ui;
use crate::utils;

const MAX_WIDTH: i32 = 400;
const POLL_WIDTH: i32 = 320;
const RICH_MAX_WIDTH: i32 = 560;
const SENDER_COLOR_CLASSES: &[&str] = &[
    "sender-text-red",
    "sender-text-orange",
    "sender-text-violet",
    "sender-text-green",
    "sender-text-cyan",
    "sender-text-blue",
    "sender-text-pink",
];

mod imp {
    use super::*;

    #[derive(Debug, Default, CompositeTemplate)]
    #[template(resource = "/app/drey/paper-plane/ui/session/content/message_row/bubble.ui")]
    pub(crate) struct MessageBubble {
        pub(super) metadata_signals: OnceCell<glib::SignalGroup>,
        pub(super) force_hide_sender: Cell<bool>,
        pub(super) indicators_in_footer: Cell<bool>,
        pub(super) sender_user: RefCell<Option<model::User>>,
        pub(super) sender_color_class: RefCell<Option<String>>,
        pub(super) sender_binding: RefCell<Option<gtk::ExpressionWatch>>,
        pub(super) forward_binding: RefCell<Option<gtk::ExpressionWatch>>,
        pub(super) sponsored_message: RefCell<Option<model::SponsoredMessage>>,
        pub(super) sponsor_avatar_generation: Cell<u64>,
        #[template_child]
        pub(super) container: TemplateChild<gtk::Box>,
        #[template_child]
        pub(super) comments: TemplateChild<ui::MessageComments>,
        #[template_child]
        pub(super) sponsor_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub(super) sponsor_button_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub(super) overlay: TemplateChild<gtk::Overlay>,
        #[template_child]
        pub(super) forward_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub(super) sender_box: TemplateChild<gtk::Box>,
        #[template_child]
        pub(super) sponsor_avatar: TemplateChild<ui::MediaPreview>,
        #[template_child]
        pub(super) sender_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub(super) message_reply_bin: TemplateChild<adw::Bin>,
        #[template_child]
        pub(super) prefix_bin: TemplateChild<adw::Bin>,
        #[template_child]
        pub(super) message_label: TemplateChild<ui::MessageLabel>,
        #[template_child]
        pub(super) indicators: TemplateChild<ui::MessageIndicators>,
        #[template_child]
        pub(super) suffix_bin: TemplateChild<adw::Bin>,
        #[template_child]
        pub(super) reactions_bar: TemplateChild<ui::MessageReactions>,
        #[template_child]
        pub(super) indicators_bin: TemplateChild<adw::Bin>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for MessageBubble {
        const NAME: &'static str = "PaplMessageBubble";
        type Type = super::MessageBubble;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
            klass.set_css_name("messagebubble");
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for MessageBubble {
        fn properties() -> &'static [glib::ParamSpec] {
            static PROPERTIES: OnceLock<Vec<glib::ParamSpec>> = OnceLock::new();
            PROPERTIES.get_or_init(|| {
                vec![
                    glib::ParamSpecObject::builder::<gtk::Widget>("prefix")
                        .write_only()
                        .build(),
                    glib::ParamSpecString::builder("label").write_only().build(),
                    glib::ParamSpecBoxed::builder::<model::BoxedFormattedText>("formatted-text")
                        .write_only()
                        .build(),
                    glib::ParamSpecObject::builder::<gtk::Widget>("suffix")
                        .write_only()
                        .build(),
                ]
            })
        }

        fn set_property(&self, _id: usize, value: &glib::Value, pspec: &glib::ParamSpec) {
            let obj = self.obj();

            match pspec.name() {
                "prefix" => obj.set_prefix(value.get().unwrap()),
                "label" => obj.set_label(value.get().unwrap()),
                "formatted-text" => {
                    let text: model::BoxedFormattedText = value.get().unwrap();
                    obj.set_formatted_text(text.0);
                }
                "suffix" => obj.set_suffix(value.get().unwrap()),
                _ => unimplemented!(),
            }
        }

        fn constructed(&self) {
            self.parent_constructed();

            let obj = self.obj();
            self.comments.connect_visible_notify(glib::clone!(
                #[weak]
                obj,
                move |comments| {
                    if comments.is_visible() {
                        obj.add_css_class("with-comments");
                    } else {
                        obj.remove_css_class("with-comments");
                    }
                }
            ));
            self.sender_label.connect_visible_notify(glib::clone!(
                #[weak]
                obj,
                move |label| {
                    obj.imp().sender_box.set_visible(label.is_visible());
                    if label.is_visible() {
                        obj.add_css_class("with-sender");
                    } else {
                        obj.remove_css_class("with-sender");
                    }
                }
            ));
            self.sponsor_button.connect_visible_notify(glib::clone!(
                #[weak]
                obj,
                move |button| {
                    if button.is_visible() {
                        obj.add_css_class("with-sponsor-button");
                    } else {
                        obj.remove_css_class("with-sponsor-button");
                    }
                }
            ));
            let signals = glib::SignalGroup::new::<model::Message>();
            for property in ["sender", "is-outgoing", "forward-info", "reply-to"] {
                signals.connect_notify_local(
                    Some(property),
                    glib::clone!(
                        #[weak]
                        obj,
                        move |message, _| {
                            let message = message.downcast_ref::<model::Message>().unwrap();
                            obj.update_from_message(message, obj.imp().force_hide_sender.get());
                        }
                    ),
                );
            }
            self.metadata_signals.set(signals).unwrap();
            self.reactions_bar.connect_visible_notify(glib::clone!(
                #[weak]
                obj,
                move |_| obj.update_indicators_position()
            ));
            let click = gtk::GestureClick::new();
            click.connect_released(glib::clone!(
                #[weak]
                obj,
                move |_, _, _, _| {
                    obj.open_sender_profile();
                }
            ));
            self.sender_box.add_controller(click);
            self.sponsor_button.connect_clicked(glib::clone!(
                #[weak]
                obj,
                move |_| {
                    obj.open_sponsor_link();
                }
            ));
        }

        fn dispose(&self) {
            if let Some(signals) = self.metadata_signals.get() {
                signals.set_target(glib::Object::NONE);
            }
            self.sponsored_message.take();
            self.obj().clear_sponsor_avatar();
            utils::unparent_children(&*self.obj());
        }
    }

    impl WidgetImpl for MessageBubble {
        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let is_poll = self.obj().has_css_class("poll");
            let max_width = if self.obj().has_css_class("rich-message") {
                RICH_MAX_WIDTH
            } else if is_poll {
                POLL_WIDTH
            } else {
                MAX_WIDTH
            };

            // Limit the widget width
            if orientation == gtk::Orientation::Horizontal {
                let (minimum, natural, minimum_baseline, natural_baseline) =
                    self.container.measure(orientation, for_size);

                if is_poll {
                    let min_width = minimum.min(POLL_WIDTH);
                    (
                        min_width,
                        POLL_WIDTH.max(min_width),
                        minimum_baseline,
                        natural_baseline,
                    )
                } else {
                    (
                        minimum.min(max_width),
                        natural.min(max_width),
                        minimum_baseline,
                        natural_baseline,
                    )
                }
            } else {
                let adjusted_for_size = for_size.min(max_width);
                self.container.measure(orientation, adjusted_for_size)
            }
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            self.container.allocate(width, height, baseline, None);
        }

        fn request_mode(&self) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }
    }
}

glib::wrapper! {
    pub(crate) struct MessageBubble(ObjectSubclass<imp::MessageBubble>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl MessageBubble {
    pub(crate) fn set_comments_item(&self, item: &glib::Object) {
        self.imp().comments.set_item(item);
    }

    pub(crate) fn update_from_message(&self, message: &model::Message, force_hide_sender: bool) {
        let imp = self.imp();
        imp.force_hide_sender.set(force_hide_sender);
        imp.metadata_signals
            .get()
            .unwrap()
            .set_target(Some(message));

        self.set_comments_item(message.upcast_ref());
        self.set_sponsor_message(None);
        self.clear_sponsor_avatar();
        imp.sender_box.set_tooltip_text(None);
        imp.indicators.set_message(message.upcast_ref());
        imp.reactions_bar.set_message(Some(message));

        self.update_indicators_position();

        let is_channel = if let model::ChatType::Supergroup(data) = message.chat_().chat_type() {
            data.is_channel()
        } else {
            false
        };

        if message.is_outgoing() && !is_channel {
            self.add_css_class("outgoing");
        } else {
            self.remove_css_class("outgoing");
        }

        if let Some(binding) = imp.sender_binding.take() {
            binding.unwatch();
        }

        if let Some(binding) = imp.forward_binding.take() {
            binding.unwatch();
        }

        // For video notes, the forward label lives outside the bubble to avoid
        // stretching its circular clip. It is rendered by MessageVideo directly.
        let is_video_note = matches!(
            message.content().0,
            tdlib::enums::MessageContent::MessageVideoNote(_)
        );

        if let Some(forward_info) = message.forward_info().filter(|_| !is_video_note) {
            imp.forward_label.set_visible(true);

            let bind_forward = |expr: gtk::Expression| {
                let formatted_expr = gtk::ClosureExpression::new::<String>(
                    [&expr],
                    gtk::glib::closure!(|_: Option<glib::Object>, name: String| -> String {
                        gettext("Forwarded from {}").replace("{}", &name)
                    }),
                );
                let binding = formatted_expr.bind(&*imp.forward_label, "label", glib::Object::NONE);
                imp.forward_binding.replace(Some(binding));
            };

            match forward_info.origin() {
                model::MessageForwardOrigin::User(user) => {
                    let expr = expressions::user_display_name(
                        &gtk::ConstantExpression::new(&user).upcast(),
                    );
                    bind_forward(expr);
                }
                model::MessageForwardOrigin::Chat { chat, .. }
                | model::MessageForwardOrigin::Channel { chat, .. } => {
                    let expr = expressions::chat_display_name(
                        &gtk::ConstantExpression::new(&chat).upcast(),
                    );
                    bind_forward(expr);
                }
                model::MessageForwardOrigin::HiddenUser { sender_name }
                | model::MessageForwardOrigin::MessageImport { sender_name } => {
                    imp.forward_label
                        .set_label(&gettext("Forwarded from {}").replace("{}", &sender_name));
                }
            }
            self.add_css_class("with-forward");
        } else {
            imp.forward_label.set_visible(false);
            self.remove_css_class("with-forward");
        }

        let show_sender = if force_hide_sender {
            None
        } else if message.chat_().is_own_chat() {
            if message.is_outgoing() {
                None
            } else {
                Some(message.forward_info().unwrap().origin().id())
            }
        } else if message.is_outgoing() {
            if matches!(message.sender(), model::MessageSender::Chat(_)) {
                Some(Some(message.sender().id()))
            } else {
                None
            }
        } else if matches!(
            message.chat_().chat_type(),
            model::ChatType::BasicGroup(_) | model::ChatType::Supergroup(_)
        ) {
            Some(Some(message.sender().id()))
        } else {
            None
        };

        let sender_user = if show_sender.is_some() {
            super::user_profile_for_message(message)
        } else {
            None
        };
        imp.sender_user.replace(sender_user.clone());
        imp.sender_box
            .set_cursor_from_name(sender_user.as_ref().map(|_| "pointer"));

        // Handle MessageReply
        if matches!(
            message.reply_to(),
            Some(model::BoxedMessageReplyTo(
                tdlib::enums::MessageReplyTo::Message(_)
            ))
        ) {
            let reply = ui::MessageReply::new(message);

            // FIXME: Do not show message reply when message is being deleted
            imp.message_reply_bin.set_child(Some(&reply));

            self.add_css_class("with-reply");
        } else {
            imp.message_reply_bin.set_child(gtk::Widget::NONE);

            self.remove_css_class("with-reply");
        }

        // Show sender label, if needed
        if let Some(maybe_id) = show_sender {
            let sender_name_expression = message.sender_display_name_expression();
            let sender_binding =
                sender_name_expression.bind(&*imp.sender_label, "label", glib::Object::NONE);
            imp.sender_binding.replace(Some(sender_binding));

            self.update_sender_color(maybe_id);

            imp.sender_label.set_visible(true);
        } else {
            if let Some(old_class) = imp.sender_color_class.take() {
                imp.sender_label.remove_css_class(&old_class);
            }

            imp.sender_label.set_label("");
            imp.sender_label.set_visible(false);
        }
    }

    pub(crate) fn update_from_sponsored_message(
        &self,
        sponsored_message: &model::SponsoredMessage,
    ) {
        let imp = self.imp();
        imp.metadata_signals
            .get()
            .unwrap()
            .set_target(glib::Object::NONE);

        self.set_comments_item(sponsored_message.upcast_ref());
        self.set_sponsor_message(Some(sponsored_message));
        imp.sender_user.replace(None);

        imp.indicators.set_message(sponsored_message.upcast_ref());
        imp.reactions_bar.set_message(None);
        self.update_indicators_position();

        self.remove_css_class("outgoing");

        if let Some(binding) = imp.forward_binding.take() {
            binding.unwatch();
        }
        imp.forward_label.set_visible(false);
        self.remove_css_class("with-forward");

        imp.message_reply_bin.set_child(gtk::Widget::NONE);
        self.remove_css_class("with-reply");

        if let Some(binding) = imp.sender_binding.take() {
            binding.unwatch();
        }

        let url = sponsor_url(sponsored_message);
        imp.sender_box
            .set_cursor_from_name(url.as_ref().map(|_| "pointer"));
        imp.sender_box.set_tooltip_text(url.as_deref());

        self.update_sponsor_avatar(sponsored_message);

        imp.sender_label
            .set_label(&sponsored_message.sponsor_label());

        let color_key = if sponsored_message.accent_color_id() >= 0 {
            i64::from(sponsored_message.accent_color_id())
        } else {
            hash_label(&sponsored_message.sponsor_label())
        };
        self.update_sender_color(Some(color_key));

        imp.sender_label.set_visible(true);
    }

    pub(crate) fn set_prefix(&self, prefix: Option<&gtk::Widget>) {
        self.imp().prefix_bin.set_child(prefix);
    }

    fn clear_sponsor_avatar(&self) {
        let imp = self.imp();
        imp.sponsor_avatar_generation
            .set(imp.sponsor_avatar_generation.get().wrapping_add(1));
        imp.sponsor_avatar.reset();
        imp.sponsor_avatar.set_visible(false);
    }

    fn update_sponsor_avatar(&self, sponsored_message: &model::SponsoredMessage) {
        self.clear_sponsor_avatar();
        let Some(model::BoxedPhoto(photo)) = sponsored_message.sponsor_photo() else {
            return;
        };
        let target_px = 20 * self.scale_factor().max(1);
        let Some(photo_size) = photo
            .sizes
            .iter()
            .filter(|size| size.width >= target_px && size.height >= target_px)
            .min_by_key(|size| i64::from(size.width) * i64::from(size.height))
            .or_else(|| {
                photo
                    .sizes
                    .iter()
                    .max_by_key(|size| i64::from(size.width) * i64::from(size.height))
            })
            .cloned()
        else {
            return;
        };

        let imp = self.imp();
        imp.sponsor_avatar.set_visible(true);
        imp.sponsor_avatar.set_source_file(&photo_size.photo);
        imp.sponsor_avatar.show_minithumbnail(photo.minithumbnail);

        if photo_size.photo.local.is_downloading_completed
            && std::path::Path::new(&photo_size.photo.local.path).exists()
        {
            imp.sponsor_avatar.set_downloaded(true);
            imp.sponsor_avatar
                .load_file(photo_size.photo.local.path, false);
            return;
        }

        let session = sponsored_message.chat().session_();
        let generation = imp.sponsor_avatar_generation.get();
        let file_id = photo_size.photo.id;
        utils::spawn(glib::clone!(
            #[weak(rename_to = obj)]
            self,
            #[weak]
            session,
            async move {
                if let Ok(file) = session.download_file(file_id).await {
                    if obj.imp().sponsor_avatar_generation.get() == generation {
                        obj.imp().sponsor_avatar.set_downloaded(true);
                        obj.imp().sponsor_avatar.load_file(file.local.path, false);
                    }
                }
            }
        ));
    }

    fn set_sponsor_message(&self, sponsored_message: Option<&model::SponsoredMessage>) {
        let imp = self.imp();
        imp.sponsored_message.replace(sponsored_message.cloned());
        let url = sponsored_message.and_then(sponsor_url);

        if let (Some(message), Some(url)) = (sponsored_message, url) {
            let text = message.button_text();
            let text = text.trim();
            let label = if text.is_empty() {
                gettext("Open Link")
            } else {
                text.to_owned()
            };
            imp.sponsor_button_label.set_label(&label);
            imp.sponsor_button.set_tooltip_text(Some(&url));
            imp.sponsor_button.set_visible(true);
        } else {
            imp.sponsor_button_label.set_label("");
            imp.sponsor_button.set_tooltip_text(None);
            imp.sponsor_button.set_visible(false);
        }
    }

    fn open_sponsor_link(&self) {
        let Some(sponsored_message) = self.imp().sponsored_message.borrow().clone() else {
            return;
        };
        let Some(url) = sponsor_url(&sponsored_message) else {
            return;
        };

        utils::spawn(async move {
            if let Err(error) = sponsored_message.click(false, false).await {
                log::warn!("Failed to record sponsored message click: {error:?}");
            }
        });
        ui::links::open_link(self, &url);
    }

    fn open_sender_profile(&self) {
        if let Some(user) = self.imp().sender_user.borrow().clone() {
            let parent_window = self
                .root()
                .and_then(|root| root.downcast::<gtk::Window>().ok());
            ui::ChatInfoWindow::show_user_profile(parent_window, &user);
        } else {
            self.open_sponsor_link();
        }
    }

    pub(crate) fn set_label(&self, label: String) {
        let imp = self.imp();
        self.remove_css_class("rich-message");

        if label.is_empty() {
            imp.message_label.set_label(String::new());
            imp.message_label.set_visible(false);

            self.remove_css_class("with-label");
        } else {
            imp.message_label.set_label(label);
            imp.message_label.set_visible(true);

            self.add_css_class("with-label");
        }

        self.update_indicators_position();
    }

    pub(crate) fn set_formatted_text(&self, text: tdlib::types::FormattedText) {
        let imp = self.imp();
        self.remove_css_class("rich-message");
        if text.text.is_empty() {
            imp.message_label.set_formatted_text(text);
            imp.message_label.set_visible(false);
            self.remove_css_class("with-label");
        } else {
            imp.message_label.set_formatted_text(text);
            imp.message_label.set_visible(true);
            self.add_css_class("with-label");
        }

        self.update_indicators_position();
    }

    pub(crate) fn set_rich_message(
        &self,
        message: tdlib::types::RichMessage,
        session: Option<&model::ClientStateSession>,
        source_message: Option<&model::Message>,
        chat_id: i64,
        message_id: i64,
    ) {
        let imp = self.imp();
        let has_blocks = !message.blocks.is_empty();
        imp.message_label
            .set_rich_message(message, session, source_message, chat_id, message_id);

        if has_blocks {
            imp.message_label.set_visible(true);
            self.add_css_class("with-label");
            self.add_css_class("rich-message");
        } else {
            imp.message_label.set_visible(false);
            self.remove_css_class("with-label");
            self.remove_css_class("rich-message");
        }

        self.update_indicators_position();
    }

    pub(crate) fn add_message_label_class(&self, class: &str) {
        self.imp().message_label.add_label_class(class);
    }

    pub(crate) fn set_suffix(&self, prefix: Option<&gtk::Widget>) {
        self.imp().suffix_bin.set_child(prefix);
    }

    pub(crate) fn set_indicators_in_footer(&self, in_footer: bool) {
        if self.imp().indicators_in_footer.replace(in_footer) != in_footer {
            self.update_indicators_position();
        }
    }

    fn update_sender_color(&self, sender_id: Option<i64>) {
        let imp = self.imp();

        if let Some(old_class) = imp.sender_color_class.take() {
            imp.sender_label.remove_css_class(&old_class);
        }

        let color_class = SENDER_COLOR_CLASSES[sender_id
            .map(|id| id as usize)
            .unwrap_or_else(|| hash_label(&imp.sender_label.label()) as usize)
            % SENDER_COLOR_CLASSES.len()];

        imp.sender_label.add_css_class(color_class);
        imp.sender_color_class.replace(Some(color_class.into()));
    }

    fn update_indicators_position(&self) {
        let imp = self.imp();
        let has_reactions = imp.reactions_bar.is_visible();

        if has_reactions {
            self.add_css_class("with-reactions");
        } else {
            self.remove_css_class("with-reactions");
        }

        // Detach indicators from wherever they currently live
        imp.message_label.set_indicators(None);
        if imp.indicators_bin.child().is_some() {
            imp.indicators_bin.set_child(None::<&gtk::Widget>);
        }
        // Only remove from overlay if it's currently there to avoid GTK warnings
        if imp.indicators.parent().as_ref() == Some(imp.overlay.upcast_ref()) {
            imp.overlay.remove_overlay(&*imp.indicators);
        }

        if has_reactions || imp.indicators_in_footer.get() {
            imp.indicators_bin.set_child(Some(&*imp.indicators));
            imp.indicators_bin.set_visible(true);
        } else if !imp.message_label.has_content() {
            imp.overlay.add_overlay(&*imp.indicators);
            imp.indicators_bin.set_visible(false);
        } else {
            imp.message_label
                .set_indicators(Some(imp.indicators.clone()));
            imp.indicators_bin.set_visible(false);
        }
    }
}

fn sponsor_url(sponsored_message: &model::SponsoredMessage) -> Option<String> {
    let url = sponsored_message.sponsor_url();
    let url = url.trim();
    ui::links::is_supported_uri(url).then(|| url.to_owned())
}

fn hash_label(label: &str) -> i64 {
    let mut hasher = DefaultHasher::new();
    label.hash(&mut hasher);
    hasher.finish() as i64
}
