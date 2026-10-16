use std::cell::Cell;
use std::cell::RefCell;

use glib::Properties;
use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;

mod imp {
    use super::*;

    #[derive(Debug, Properties, Default)]
    #[properties(wrapper_type = super::MessageInteractionInfo)]
    pub(crate) struct MessageInteractionInfo {
        #[property(get)]
        pub(super) reply_count: Cell<u32>,
        #[property(get)]
        pub(super) reply_info: RefCell<Option<crate::model::BoxedMessageReplyInfo>>,
        #[property(get)]
        pub(super) reactions_count: Cell<u32>,
        pub(super) reactions: RefCell<Vec<tdlib::types::MessageReaction>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for MessageInteractionInfo {
        const NAME: &'static str = "MessageInteractionInfo";
        type Type = super::MessageInteractionInfo;
    }

    impl ObjectImpl for MessageInteractionInfo {
        fn properties() -> &'static [glib::ParamSpec] {
            Self::derived_properties()
        }
        fn set_property(&self, id: usize, value: &glib::Value, pspec: &glib::ParamSpec) {
            self.derived_set_property(id, value, pspec);
        }
        fn property(&self, id: usize, pspec: &glib::ParamSpec) -> glib::Value {
            self.derived_property(id, pspec)
        }
    }
}

glib::wrapper! {
    pub(crate) struct MessageInteractionInfo(ObjectSubclass<imp::MessageInteractionInfo>);
}

impl From<Option<tdlib::types::MessageInteractionInfo>> for MessageInteractionInfo {
    fn from(interaction_info: Option<tdlib::types::MessageInteractionInfo>) -> Self {
        let obj: Self = glib::Object::new();
        let (reply_info, reactions) = extract_info(interaction_info);
        let reply_count = reply_info
            .as_ref()
            .map(|info| info.0.reply_count.max(0) as u32)
            .unwrap_or(0);
        let reactions_count: u32 = reactions.iter().map(|r| r.total_count as u32).sum();
        obj.imp().reply_count.set(reply_count);
        obj.imp().reply_info.replace(reply_info);
        obj.imp().reactions.replace(reactions);
        obj.imp().reactions_count.set(reactions_count);
        obj
    }
}

impl MessageInteractionInfo {
    pub(crate) fn update(&self, interaction_info: Option<tdlib::types::MessageInteractionInfo>) {
        let (reply_info, reactions) = extract_info(interaction_info);
        let reply_count = reply_info
            .as_ref()
            .map(|info| info.0.reply_count.max(0) as u32)
            .unwrap_or(0);
        if *self.imp().reply_info.borrow() != reply_info {
            self.imp().reply_info.replace(reply_info);
            self.notify_reply_info();
        }
        self.set_reply_count(reply_count);
        self.set_reactions(reactions);
    }

    pub(crate) fn reactions(&self) -> Vec<tdlib::types::MessageReaction> {
        self.imp().reactions.borrow().clone()
    }

    fn set_reply_count(&self, reply_count: u32) {
        if self.reply_count() == reply_count {
            return;
        }
        self.imp().reply_count.set(reply_count);
        self.notify_reply_count()
    }

    fn set_reactions(&self, reactions: Vec<tdlib::types::MessageReaction>) {
        let reactions_count: u32 = reactions.iter().map(|r| r.total_count as u32).sum();
        self.imp().reactions.replace(reactions);
        if self.reactions_count() == reactions_count {
            // Emitting notify anyway to make sure UI updates even if only user choice changes
            self.notify("reactions-count");
            return;
        }
        self.imp().reactions_count.set(reactions_count);
        self.notify_reactions_count()
    }
}

fn extract_info(
    interaction_info: Option<tdlib::types::MessageInteractionInfo>,
) -> (
    Option<crate::model::BoxedMessageReplyInfo>,
    Vec<tdlib::types::MessageReaction>,
) {
    match interaction_info {
        Some(info) => (
            info.reply_info.map(crate::model::BoxedMessageReplyInfo),
            info.reactions
                .map(|reactions| reactions.reactions)
                .unwrap_or_default(),
        ),
        None => (None, Vec::new()),
    }
}
