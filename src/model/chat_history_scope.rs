use crate::model;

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
}
