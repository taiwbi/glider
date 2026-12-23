use std::cell::Cell;
use std::cell::OnceCell;
use std::cell::RefCell;

use adw::subclass::prelude::*;
use gettextrs::gettext;
use gtk::glib;
use gtk::prelude::*;
use gtk::CompositeTemplate;

use crate::model;
use crate::strings;
use crate::ui;

mod imp {
    use super::*;

    #[derive(Debug, Default, CompositeTemplate)]
    #[template(resource = "/app/drey/paper-plane/ui/session/sidebar/forum_topic_row.ui")]
    pub(crate) struct ForumTopicRow {
        pub(super) topic: RefCell<Option<model::ForumTopic>>,
        pub(super) signals: OnceCell<glib::SignalGroup>,
        pub(super) icon_css: OnceCell<gtk::CssProvider>,
        pub(super) emoji_id: Cell<i64>,
        pub(super) generation: Cell<u64>,
        #[template_child]
        pub(super) title_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub(super) preview_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub(super) timestamp_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub(super) unread_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub(super) mention_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub(super) closed_icon: TemplateChild<gtk::Image>,
        #[template_child]
        pub(super) pin_icon: TemplateChild<gtk::Image>,
        #[template_child]
        pub(super) status_icon: TemplateChild<gtk::Image>,
        #[template_child]
        pub(super) icon_stack: TemplateChild<gtk::Stack>,
        #[template_child]
        pub(super) fallback_icon: TemplateChild<gtk::Label>,
        #[template_child]
        pub(super) emoji_icon: TemplateChild<ui::Sticker>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for ForumTopicRow {
        const NAME: &'static str = "PaplForumTopicRow";
        type Type = super::ForumTopicRow;
        type ParentType = adw::Bin;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
        }
        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for ForumTopicRow {
        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();
            let signals = glib::SignalGroup::new::<model::ForumTopic>();
            signals.connect_notify_local(
                None,
                glib::clone!(
                    #[weak]
                    obj,
                    move |_, _| obj.update()
                ),
            );
            self.signals.set(signals).unwrap();
            let provider = gtk::CssProvider::new();
            self.fallback_icon
                .style_context()
                .add_provider(&provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
            self.icon_css.set(provider).unwrap();
        }

        fn dispose(&self) {
            self.signals
                .get()
                .unwrap()
                .set_target(None::<&model::ForumTopic>);
            self.topic.take();
            self.generation.set(self.generation.get().wrapping_add(1));
        }
    }
    impl WidgetImpl for ForumTopicRow {}
    impl BinImpl for ForumTopicRow {}
}

glib::wrapper! {
    pub(crate) struct ForumTopicRow(ObjectSubclass<imp::ForumTopicRow>)
        @extends gtk::Widget, adw::Bin,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl ForumTopicRow {
    pub(crate) fn new() -> Self {
        glib::Object::new()
    }

    pub(crate) fn set_topic(&self, topic: Option<&model::ForumTopic>) {
        let imp = self.imp();
        imp.generation.set(imp.generation.get().wrapping_add(1));
        imp.emoji_id.set(0);
        imp.icon_stack.set_visible_child(&*imp.fallback_icon);
        imp.topic.replace(topic.cloned());
        imp.signals.get().unwrap().set_target(topic);
        self.update();
    }

    fn update(&self) {
        let imp = self.imp();
        let Some(topic) = imp.topic.borrow().clone() else {
            return;
        };
        imp.title_label.set_label(&topic.name());
        imp.closed_icon.set_visible(topic.is_closed());
        imp.pin_icon.set_visible(topic.is_pinned());
        imp.unread_label
            .set_label(&topic.unread_count().to_string());
        imp.unread_label.set_visible(topic.unread_count() > 0);
        imp.mention_label
            .set_visible(topic.unread_mention_count() > 0);
        let settings = topic.notification_settings().0;
        let settings = if settings.use_default_mute_for {
            topic.chat_().notification_settings().0
        } else {
            settings
        };
        let muted = if settings.use_default_mute_for {
            topic
                .chat_()
                .session_()
                .group_chats_notification_settings()
                .0
                .mute_for
                > 0
        } else {
            settings.mute_for > 0
        };
        imp.unread_label.set_css_classes(&[
            "unread-count",
            if muted {
                "unread-count-muted"
            } else {
                "unread-count-unmuted"
            },
        ]);
        let last = topic.last_message();
        let draft = topic.draft_message();
        let preview = if let Some(draft) = &draft {
            match &draft.0.content {
                tdlib::enums::DraftMessageContent::Text(text) => {
                    format!("{} {}", gettext("Draft:"), text.text.text)
                }
                tdlib::enums::DraftMessageContent::RichMessage(data) => format!(
                    "{} {}",
                    gettext("Draft:"),
                    strings::rich_message_preview(&data.message)
                ),
                tdlib::enums::DraftMessageContent::InputRichMessage(_) => gettext("Draft:"),
                _ => String::new(),
            }
        } else if let Some(message) = &last {
            format!(
                "{}: {}",
                strings::message_sender(&message.sender(), false),
                strings::message_content(message)
            )
        } else {
            String::new()
        };
        imp.preview_label.set_label(&preview);
        let date = draft
            .as_ref()
            .map(|draft| draft.0.date)
            .or_else(|| last.as_ref().map(|message| message.date()));
        imp.timestamp_label.set_label(
            &date
                .map(|date| super::row::timestamp_text(date as i64).to_string())
                .unwrap_or_default(),
        );
        let status = last
            .filter(|message| message.is_outgoing() && draft.is_none())
            .map(
                |message| match message.sending_state().map(|state| state.0) {
                    Some(tdlib::enums::MessageSendingState::Pending(_)) => {
                        "message-pending-symbolic"
                    }
                    Some(tdlib::enums::MessageSendingState::Failed(_)) => "message-failed-symbolic",
                    None if message.id() <= topic.last_read_outbox_message_id() => {
                        "message-read-symbolic"
                    }
                    None => "message-unread-right-symbolic",
                },
            );
        imp.status_icon.set_icon_name(status);
        imp.status_icon.set_visible(status.is_some());
        imp.icon_css.get().unwrap().load_from_string(&format!(
            ".forum-topic-icon {{ background-color: #{:06x}; color: white; border-radius: 9999px; }}",
            topic.icon_color() as u32 & 0xffffff));
        let emoji_id = topic.custom_emoji_id();
        if imp.emoji_id.replace(emoji_id) == emoji_id {
            return;
        }
        imp.icon_stack.set_visible_child(&*imp.fallback_icon);
        let generation = imp.generation.get().wrapping_add(1);
        imp.generation.set(generation);
        if emoji_id == 0 {
            return;
        }
        glib::spawn_future_local(glib::clone!(
            #[weak(rename_to = obj)]
            self,
            async move {
                let session = topic.chat_().session_();
                if let Ok(tdlib::enums::Stickers::Stickers(data)) =
                    tdlib::functions::get_custom_emoji_stickers(
                        vec![emoji_id],
                        session.client_().id(),
                    )
                    .await
                {
                    if obj.imp().generation.get() != generation {
                        return;
                    }
                    if let Some(sticker) = data.stickers.into_iter().next() {
                        obj.imp()
                            .emoji_icon
                            .update_sticker_thumbnail(sticker, session);
                        obj.imp()
                            .icon_stack
                            .set_visible_child(&*obj.imp().emoji_icon);
                    }
                }
            }
        ));
    }
}
