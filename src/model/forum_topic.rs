use std::cell::Cell;
use std::cell::OnceCell;
use std::cell::RefCell;

use glib::Properties;
use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;

use crate::model;

mod imp {
    use super::*;

    #[derive(Debug, Default, Properties)]
    #[properties(wrapper_type = super::ForumTopic)]
    pub(crate) struct ForumTopic {
        #[property(get, set, construct_only)]
        pub(super) chat: glib::WeakRef<model::Chat>,
        #[property(get, set, construct_only)]
        pub(super) id: OnceCell<i32>,
        #[property(get)]
        pub(super) name: RefCell<String>,
        #[property(get)]
        pub(super) icon_color: Cell<i32>,
        #[property(get)]
        pub(super) custom_emoji_id: Cell<i64>,
        #[property(get)]
        pub(super) is_general: Cell<bool>,
        #[property(get)]
        pub(super) is_closed: Cell<bool>,
        #[property(get)]
        pub(super) is_hidden: Cell<bool>,
        #[property(get)]
        pub(super) is_outgoing: Cell<bool>,
        #[property(get)]
        pub(super) is_pinned: Cell<bool>,
        #[property(get)]
        pub(super) order: Cell<i64>,
        #[property(get)]
        pub(super) unread_count: Cell<i32>,
        #[property(get)]
        pub(super) unread_mention_count: Cell<i32>,
        #[property(get)]
        pub(super) last_read_inbox_message_id: Cell<i64>,
        #[property(get)]
        pub(super) last_read_outbox_message_id: Cell<i64>,
        #[property(get)]
        pub(super) last_message: RefCell<Option<model::Message>>,
        #[property(get)]
        pub(super) draft_message: RefCell<Option<model::BoxedDraftMessage>>,
        #[property(get)]
        pub(super) notification_settings: RefCell<model::BoxedChatNotificationSettings>,
        pub(super) last_message_handler: RefCell<Option<glib::SignalHandlerId>>,
        pub(super) draft_generation: Cell<u64>,
        pub(super) draft_dirty: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for ForumTopic {
        const NAME: &'static str = "ForumTopic";
        type Type = super::ForumTopic;
    }

    #[glib::derived_properties]
    impl ObjectImpl for ForumTopic {
        fn dispose(&self) {
            if let Some(message) = self.last_message.take() {
                if let Some(handler) = self.last_message_handler.take() {
                    message.disconnect(handler);
                }
            }
        }
    }
}

glib::wrapper! {
    pub(crate) struct ForumTopic(ObjectSubclass<imp::ForumTopic>);
}

impl ForumTopic {
    pub(crate) fn new(chat: &model::Chat, info: tdlib::types::ForumTopicInfo) -> Self {
        let obj: Self = glib::Object::builder()
            .property("chat", chat)
            .property("id", info.forum_topic_id)
            .build();
        obj.update_info(info);
        obj
    }

    pub(crate) fn chat_(&self) -> model::Chat {
        self.chat().unwrap()
    }

    pub(crate) fn topic(&self) -> tdlib::enums::MessageTopic {
        tdlib::enums::MessageTopic::Forum(tdlib::types::MessageTopicForum {
            forum_topic_id: self.id(),
        })
    }

    pub(crate) fn update_info(&self, info: tdlib::types::ForumTopicInfo) {
        let _freeze = self.freeze_notify();
        self.replace_property("name", &self.imp().name, info.name);
        self.replace_cell("icon-color", &self.imp().icon_color, info.icon.color);
        self.replace_cell(
            "custom-emoji-id",
            &self.imp().custom_emoji_id,
            info.icon.custom_emoji_id,
        );
        self.replace_cell("is-general", &self.imp().is_general, info.is_general);
        self.replace_cell("is-closed", &self.imp().is_closed, info.is_closed);
        self.replace_cell("is-hidden", &self.imp().is_hidden, info.is_hidden);
        self.replace_cell("is-outgoing", &self.imp().is_outgoing, info.is_outgoing);
    }

    pub(crate) fn update(&self, topic: tdlib::types::ForumTopic) {
        let _freeze = self.freeze_notify();
        self.update_info(topic.info);
        self.replace_cell("order", &self.imp().order, topic.order);
        self.replace_cell("unread-count", &self.imp().unread_count, topic.unread_count);
        self.update_state(
            topic.is_pinned,
            topic.last_read_inbox_message_id,
            topic.last_read_outbox_message_id,
            topic.unread_mention_count,
            topic.notification_settings,
            topic.draft_message,
        );
        self.set_last_message(
            topic
                .last_message
                .map(|message| self.chat_().cache_message(message)),
        );
    }

    pub(crate) fn update_state(
        &self,
        is_pinned: bool,
        last_read_inbox_message_id: i64,
        last_read_outbox_message_id: i64,
        unread_mention_count: i32,
        settings: tdlib::types::ChatNotificationSettings,
        draft: Option<tdlib::types::DraftMessage>,
    ) {
        let _freeze = self.freeze_notify();
        self.replace_cell("is-pinned", &self.imp().is_pinned, is_pinned);
        self.replace_cell(
            "last-read-inbox-message-id",
            &self.imp().last_read_inbox_message_id,
            last_read_inbox_message_id,
        );
        self.replace_cell(
            "last-read-outbox-message-id",
            &self.imp().last_read_outbox_message_id,
            last_read_outbox_message_id,
        );
        self.replace_cell(
            "unread-mention-count",
            &self.imp().unread_mention_count,
            unread_mention_count,
        );
        self.replace_property(
            "notification-settings",
            &self.imp().notification_settings,
            model::BoxedChatNotificationSettings(settings),
        );
        if !self.imp().draft_dirty.get() {
            self.replace_property(
                "draft-message",
                &self.imp().draft_message,
                draft.map(model::BoxedDraftMessage),
            );
        }
    }

    fn replace_cell<T: Copy + PartialEq>(&self, name: &str, cell: &Cell<T>, value: T) {
        if cell.replace(value) != value {
            self.notify(name);
        }
    }

    fn replace_property<T: PartialEq>(&self, name: &str, cell: &RefCell<T>, value: T) {
        if *cell.borrow() != value {
            cell.replace(value);
            self.notify(name);
        }
    }

    pub(crate) fn set_last_message(&self, message: Option<model::Message>) {
        if self.imp().last_message.borrow().as_ref() == message.as_ref() {
            return;
        }
        if let Some(old) = self.imp().last_message.take() {
            if let Some(handler) = self.imp().last_message_handler.take() {
                old.disconnect(handler);
            }
        }
        if let Some(message) = &message {
            let handler = message.connect_notify_local(
                None,
                glib::clone!(
                    #[weak(rename_to = obj)]
                    self,
                    move |_, _| obj.notify_last_message()
                ),
            );
            self.imp().last_message_handler.replace(Some(handler));
        }
        self.imp().last_message.replace(message);
        self.notify_last_message();
    }

    pub(crate) fn can_send(&self) -> bool {
        let chat = self.chat_();
        let model::ChatType::Supergroup(group) = chat.chat_type() else {
            return false;
        };
        let allowed = match group.status().0 {
            tdlib::enums::ChatMemberStatus::Creator(_) => true,
            tdlib::enums::ChatMemberStatus::Administrator(_) => true,
            tdlib::enums::ChatMemberStatus::Member(_) => {
                chat.permissions().0.can_send_basic_messages
            }
            tdlib::enums::ChatMemberStatus::Restricted(status) => {
                status.is_member
                    && status.permissions.can_send_basic_messages
                    && chat.permissions().0.can_send_basic_messages
            }
            _ => false,
        };
        allowed
            && (!self.is_closed()
                || self.is_outgoing()
                || match group.status().0 {
                    tdlib::enums::ChatMemberStatus::Creator(_) => true,
                    tdlib::enums::ChatMemberStatus::Administrator(status) => {
                        status.rights.can_manage_topics
                    }
                    _ => false,
                })
    }

    pub(crate) fn set_draft(&self, draft: Option<model::BoxedDraftMessage>) -> u64 {
        self.imp().draft_dirty.set(true);
        let generation = self.imp().draft_generation.get().wrapping_add(1);
        self.imp().draft_generation.set(generation);
        self.replace_property("draft-message", &self.imp().draft_message, draft);
        generation
    }

    pub(crate) fn draft_generation(&self) -> u64 {
        self.imp().draft_generation.get()
    }

    pub(crate) fn clear_matching_draft(
        &self,
        text: &tdlib::types::FormattedText,
        reply: &Option<tdlib::enums::InputMessageReplyTo>,
    ) -> Option<u64> {
        let draft = self.draft_message()?;
        let tdlib::enums::DraftMessageContent::Text(content) = &draft.0.content else {
            return None;
        };
        (content.text == *text && draft.0.reply_to == *reply).then(|| self.set_draft(None))
    }

    pub(crate) fn draft_saved(&self, generation: u64) {
        if self.draft_generation() == generation {
            self.imp().draft_dirty.set(false);
        }
    }

    pub(crate) async fn history(
        &self,
        from_id: i64,
        offset: i32,
        limit: i32,
    ) -> Result<Vec<model::Message>, tdlib::types::Error> {
        let chat = self.chat_();
        let tdlib::enums::Messages::Messages(data) = tdlib::functions::get_forum_topic_history(
            chat.id(),
            self.id(),
            from_id,
            offset,
            limit,
            chat.session_().client_().id(),
        )
        .await?;
        let messages = data.messages.into_iter().flatten().collect::<Vec<_>>();
        chat.session_().resolve_message_senders(&messages).await?;
        Ok(messages
            .into_iter()
            .map(|message| chat.cache_message(message))
            .collect())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn topic(chat: &model::Chat, id: i32) -> ForumTopic {
        ForumTopic::new(chat, info(chat.id(), id))
    }

    pub(crate) fn info(chat_id: i64, id: i32) -> tdlib::types::ForumTopicInfo {
        tdlib::types::ForumTopicInfo {
            chat_id,
            forum_topic_id: id,
            name: format!("Topic {id}"),
            icon: tdlib::types::ForumTopicIcon {
                color: 0x6fb9f0,
                custom_emoji_id: 0,
            },
            creation_date: 1_700_000_000,
            creator_id: tdlib::enums::MessageSender::User(tdlib::types::MessageSenderUser {
                user_id: 1,
            }),
            is_general: id == 1,
            is_outgoing: false,
            is_closed: false,
            is_hidden: false,
            is_name_implicit: false,
        }
    }

    fn draft(text: &str) -> Option<model::BoxedDraftMessage> {
        Some(model::BoxedDraftMessage(tdlib::types::DraftMessage {
            reply_to: None,
            date: 1_700_000_000,
            content: tdlib::enums::DraftMessageContent::Text(
                tdlib::types::DraftMessageContentText {
                    text: tdlib::types::FormattedText {
                        text: text.into(),
                        entities: vec![],
                    },
                    link_preview_options: None,
                },
            ),
            effect_id: 0,
            suggested_post_info: None,
        }))
    }

    #[test]
    fn draft_refreshes_cannot_replace_unsaved_edits_or_acknowledge_a_newer_save() {
        let chat = model::chat::tests::chat();
        let topic = topic(&chat, 12);
        let first = topic.set_draft(draft("first"));
        let second = topic.set_draft(draft("second"));
        topic.draft_saved(first);
        topic.update_state(
            false,
            0,
            0,
            0,
            model::BoxedChatNotificationSettings::default().0,
            draft("old server draft").map(|draft| draft.0),
        );
        assert_eq!(topic.draft_message(), draft("second"));
        topic.draft_saved(second);
        topic.update_state(
            false,
            0,
            0,
            0,
            model::BoxedChatNotificationSettings::default().0,
            draft("remote edit").map(|draft| draft.0),
        );
        assert_eq!(topic.draft_message(), draft("remote edit"));
    }

    #[test]
    fn clearing_one_topic_draft_keeps_another_topic_draft() {
        let chat = model::chat::tests::chat();
        let general = topic(&chat, 1);
        let other = topic(&chat, 12);
        general.set_draft(draft("general"));
        other.set_draft(draft("other"));
        general.set_draft(None);
        assert_eq!(general.draft_message(), None);
        assert_eq!(other.draft_message(), draft("other"));
    }

    #[test]
    fn send_completion_clears_only_the_matching_cached_composition() {
        let chat = model::chat::tests::chat();
        let topic = topic(&chat, 12);
        let sent = tdlib::types::FormattedText {
            text: "sent".into(),
            entities: vec![],
        };
        topic.set_draft(draft("newer edit"));
        assert_eq!(topic.clear_matching_draft(&sent, &None), None);
        assert_eq!(topic.draft_message(), draft("newer edit"));
        topic.set_draft(draft("sent"));
        assert!(topic.clear_matching_draft(&sent, &None).is_some());
        assert_eq!(topic.draft_message(), None);
    }
}
