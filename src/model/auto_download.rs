use crate::model;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AutoDownloadScope {
    Private,
    Group,
    Channel,
}

impl AutoDownloadScope {
    pub(crate) fn for_chat(chat: &model::Chat) -> Self {
        match chat.chat_type() {
            model::ChatType::Private(_) | model::ChatType::Secret(_) => Self::Private,
            model::ChatType::Supergroup(group) if group.is_channel() => Self::Channel,
            _ => Self::Group,
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Private => "private",
            Self::Group => "group",
            Self::Channel => "channel",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AutoDownloadKind {
    VoiceAndVideoMessages,
    Photo,
    Animation,
    Video,
    Audio,
    Document,
}

impl AutoDownloadKind {
    pub(crate) const ALL: [Self; 6] = [
        Self::VoiceAndVideoMessages,
        Self::Photo,
        Self::Animation,
        Self::Video,
        Self::Audio,
        Self::Document,
    ];

    pub(crate) fn for_content(content: &tdlib::enums::MessageContent) -> Option<Self> {
        use tdlib::enums::MessageContent::*;

        Some(match content {
            MessageVoiceNote(_) | MessageVideoNote(_) => Self::VoiceAndVideoMessages,
            MessagePhoto(_) => Self::Photo,
            MessageAnimation(_) => Self::Animation,
            MessageVideo(_) => Self::Video,
            MessageAudio(_) => Self::Audio,
            MessageDocument(_) => Self::Document,
            _ => return None,
        })
    }

    pub(crate) fn enabled_key(self, scope: AutoDownloadScope) -> String {
        format!("auto-download-{}-{}", scope.key(), self.key())
    }

    pub(crate) fn limit_key(self, scope: AutoDownloadScope) -> String {
        format!("{}-max-size", self.enabled_key(scope))
    }

    fn key(self) -> &'static str {
        match self {
            Self::VoiceAndVideoMessages => "voice-video",
            Self::Photo => "photo",
            Self::Animation => "animation",
            Self::Video => "video",
            Self::Audio => "audio",
            Self::Document => "document",
        }
    }
}

pub(crate) fn within_size_limit(size: u64, limit_mb: u32) -> bool {
    size > 0 && size <= u64::from(limit_mb) * 1_000_000
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_include_the_boundary_but_skip_unknown_sizes() {
        assert!(!within_size_limit(0, 10));
        assert!(within_size_limit(1, 10));
        assert!(within_size_limit(10_000_000, 10));
        assert!(!within_size_limit(10_000_001, 10));
        assert!(!within_size_limit(1, 0));
        assert!(within_size_limit(4_000_000_000, 4000));
    }

    #[test]
    fn scopes_and_media_kinds_have_independent_keys() {
        let schema = include_str!("../../data/app.drey.PaperPlane.gschema.xml.in");
        let keys: std::collections::HashSet<_> = [
            AutoDownloadScope::Private,
            AutoDownloadScope::Group,
            AutoDownloadScope::Channel,
        ]
        .into_iter()
        .flat_map(|scope| {
            AutoDownloadKind::ALL
                .into_iter()
                .flat_map(move |kind| [kind.enabled_key(scope), kind.limit_key(scope)])
        })
        .collect();
        assert_eq!(keys.len(), 36);
        for key in keys {
            let value_type = if key.ends_with("-max-size") { "u" } else { "b" };
            assert!(schema.contains(&format!("<key name=\"{key}\" type=\"{value_type}\">")));
        }
    }
}
