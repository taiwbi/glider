use crate::model;

const MAX_UNANCHORED_UNREAD_SCAN: i64 = 100;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UnreadOpenTarget {
    AfterMessageId(i64),
    OldestUnread(i64),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) enum ChatHistoryScope {
    #[default]
    Chat,
    DirectMessages(i64),
    Forum(model::ForumTopic),
    Thread(model::MessageThread),
}

impl ChatHistoryScope {
    pub(crate) fn topic(&self) -> Option<tdlib::enums::MessageTopic> {
        match self {
            Self::Chat => None,
            Self::DirectMessages(id) => Some(model::direct_messages_message_topic(*id)),
            Self::Forum(topic) => Some(topic.topic()),
            Self::Thread(thread) => Some(tdlib::enums::MessageTopic::Thread(
                tdlib::types::MessageTopicThread {
                    message_thread_id: thread.id(),
                },
            )),
        }
    }

    pub(crate) fn contains(&self, message: &model::Message) -> bool {
        match self {
            Self::Forum(topic) => {
                message.chat_() == topic.chat_()
                    && topic_matches(&self.topic(), &message.topic_id().map(|topic| topic.0))
            }
            Self::Thread(thread) => {
                message.chat_() == thread.chat()
                    && !thread.is_root(message.id())
                    && topic_matches(&self.topic(), &message.topic_id().map(|topic| topic.0))
            }
            Self::DirectMessages(id) => message.belongs_to_direct_messages_topic(*id),
            Self::Chat => true,
        }
    }

    pub(crate) fn unread_open_target(&self, chat: &model::Chat) -> Option<UnreadOpenTarget> {
        match self {
            Self::Chat => unread_target_from_counts(
                i64::from(chat.unread_count()),
                chat.last_read_inbox_message_id(),
                chat.last_message().map(|message| message.id()),
            ),
            Self::Forum(topic) => unread_target_from_counts(
                i64::from(topic.unread_count()),
                topic.last_read_inbox_message_id(),
                topic.last_message().map(|message| message.id()),
            ),
            Self::DirectMessages(topic_id) => {
                chat.direct_messages_topic(*topic_id).and_then(|topic| {
                    unread_target_from_counts(
                        topic.unread_count(),
                        topic.last_read_inbox_message_id(),
                        topic.last_message().map(|message| message.id()),
                    )
                })
            }
            Self::Thread(thread) => {
                let read_id = thread.last_read_message_id();
                let last_id = thread.last_message_id();
                if last_id > read_id {
                    let anchor = if read_id == 0 { thread.id() } else { read_id };
                    (anchor > 0).then_some(UnreadOpenTarget::AfterMessageId(anchor))
                } else {
                    None
                }
            }
        }
    }
}

fn unread_target_from_counts(
    unread_count: i64,
    last_read_inbox_message_id: i64,
    last_message_id: Option<i64>,
) -> Option<UnreadOpenTarget> {
    if unread_count <= 0 {
        return None;
    }
    if last_message_id.is_some_and(|last_id| last_id <= last_read_inbox_message_id) {
        return None;
    }
    if last_read_inbox_message_id > 0 {
        Some(UnreadOpenTarget::AfterMessageId(last_read_inbox_message_id))
    } else if unread_count <= MAX_UNANCHORED_UNREAD_SCAN {
        Some(UnreadOpenTarget::OldestUnread(unread_count))
    } else {
        None
    }
}

fn topic_matches(
    scope: &Option<tdlib::enums::MessageTopic>,
    topic: &Option<tdlib::enums::MessageTopic>,
) -> bool {
    scope
        .as_ref()
        .is_none_or(|scope| Some(scope) == topic.as_ref())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn general_and_other_forum_topics_have_exact_scope_membership() {
        let chat = model::chat::tests::chat();
        let general = model::forum_topic::tests::topic(&chat, 1);
        let other = model::forum_topic::tests::topic(&chat, 12);
        let scope = ChatHistoryScope::Forum(general.clone());
        assert_eq!(scope.topic(), Some(general.topic()));
        let mut snapshot = model::chat::tests::td_message(1);
        snapshot.topic_id = Some(general.topic());
        let message = chat.cache_message(snapshot);
        assert!(scope.contains(&message));
        assert!(!ChatHistoryScope::Forum(other.clone()).contains(&message));
        message.set_topic_id(Some(model::BoxedMessageTopic(other.topic())));
        assert!(!scope.contains(&message));
        message.set_topic_id(None);
        assert!(!scope.contains(&message));
        message.set_topic_id(Some(model::BoxedMessageTopic(
            model::direct_messages_message_topic(1),
        )));
        assert!(!scope.contains(&message));
    }

    fn thread(id: i64) -> Option<tdlib::enums::MessageTopic> {
        Some(tdlib::enums::MessageTopic::Thread(
            tdlib::types::MessageTopicThread {
                message_thread_id: id,
            },
        ))
    }

    #[test]
    fn threads_are_isolated() {
        assert!(topic_matches(&thread(10), &thread(10)));
        assert!(!topic_matches(&thread(10), &thread(20)));
        assert!(!topic_matches(&thread(10), &None));
        assert!(!topic_matches(
            &thread(10),
            &Some(model::direct_messages_message_topic(10))
        ));
        assert!(topic_matches(&None, &thread(10)));
    }

    #[test]
    fn direct_messages_destination_stays_distinct() {
        let scope = ChatHistoryScope::DirectMessages(12);
        assert_eq!(
            scope.topic(),
            Some(model::direct_messages_message_topic(12))
        );
        assert_eq!(ChatHistoryScope::Chat.topic(), None);
    }

    #[test]
    fn unread_open_target_uses_last_read_anchor_or_bounded_scan() {
        assert_eq!(unread_target_from_counts(0, 500, Some(1000)), None);
        assert_eq!(unread_target_from_counts(5, 1000, Some(1000)), None);
        assert_eq!(
            unread_target_from_counts(500, 500, Some(1000)),
            Some(UnreadOpenTarget::AfterMessageId(500))
        );
        assert_eq!(
            unread_target_from_counts(12, 0, Some(12)),
            Some(UnreadOpenTarget::OldestUnread(12))
        );
        assert_eq!(unread_target_from_counts(500, 0, Some(500)), None);
    }
}
