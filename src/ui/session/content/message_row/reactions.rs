use std::cell::Cell;
use std::cell::OnceCell;
use std::cell::RefCell;

use adw::prelude::*;
use adw::subclass::prelude::*;
use glib::clone;
use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::CompositeTemplate;

use crate::model;
use crate::ui;
use crate::utils;

// ==========================================
// MessageReactionPill Subclass
// ==========================================

mod imp_pill {
    use super::*;

    #[derive(Debug, Default, CompositeTemplate)]
    #[template(resource = "/app/drey/paper-plane/ui/session/content/message_row/reaction_pill.ui")]
    pub(crate) struct MessageReactionPill {
        pub(super) reaction: RefCell<Option<tdlib::types::MessageReaction>>,
        pub(super) message: RefCell<Option<model::Message>>,
        pub(super) is_chosen: Cell<bool>,

        #[template_child]
        pub(super) button_: TemplateChild<gtk::Button>,
        #[template_child]
        pub(super) emoji_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub(super) sticker: TemplateChild<ui::Sticker>,
        #[template_child]
        pub(super) count_label: TemplateChild<gtk::Label>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for MessageReactionPill {
        const NAME: &'static str = "PaplMessageReactionPill";
        type Type = super::MessageReactionPill;
        type ParentType = adw::Bin;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for MessageReactionPill {
        fn constructed(&self) {
            self.parent_constructed();

            self.button_.connect_clicked(clone!(
                #[weak(rename_to = obj)]
                self,
                move |_| {
                    obj.obj().on_clicked();
                }
            ));
        }
    }

    impl WidgetImpl for MessageReactionPill {}
    impl BinImpl for MessageReactionPill {}
}

glib::wrapper! {
    pub(crate) struct MessageReactionPill(ObjectSubclass<imp_pill::MessageReactionPill>)
        @extends gtk::Widget, adw::Bin,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl MessageReactionPill {
    pub(crate) fn new() -> Self {
        glib::Object::new()
    }

    pub(crate) fn set_reaction(
        &self,
        reaction: tdlib::types::MessageReaction,
        message: &model::Message,
    ) {
        let imp = self.imp();

        let is_chosen = reaction.is_chosen;
        imp.reaction.replace(Some(reaction.clone()));
        imp.message.replace(Some(message.clone()));
        imp.is_chosen.set(is_chosen);

        if is_chosen {
            imp.button_.add_css_class("chosen");
        } else {
            imp.button_.remove_css_class("chosen");
        }

        imp.count_label.set_label(&reaction.total_count.to_string());

        let session = message.chat_().session_();

        match reaction.r#type {
            tdlib::enums::ReactionType::Emoji(ref emoji_data) => {
                imp.emoji_label.set_label(&emoji_data.emoji);
                imp.emoji_label.set_visible(true);
                imp.sticker.set_visible(false);
            }
            tdlib::enums::ReactionType::CustomEmoji(ref custom_data) => {
                imp.emoji_label.set_visible(false);
                imp.sticker.set_visible(true);
                self.load_custom_emoji(custom_data.custom_emoji_id, &session);
            }
            tdlib::enums::ReactionType::Paid => {
                imp.emoji_label.set_label("⭐");
                imp.emoji_label.set_visible(true);
                imp.sticker.set_visible(false);
            }
        }
    }

    fn load_custom_emoji(&self, custom_emoji_id: i64, session: &model::ClientStateSession) {
        let client_id = session.client_().id();

        utils::spawn(clone!(
            #[weak(rename_to = obj)]
            self,
            #[strong]
            session,
            async move {
                match tdlib::functions::get_custom_emoji_stickers(vec![custom_emoji_id], client_id)
                    .await
                {
                    Ok(stickers) => {
                        let tdlib::enums::Stickers::Stickers(s) = stickers;
                        if let Some(sticker) = s.stickers.into_iter().next() {
                            let imp = obj.imp();
                            let still_same = imp.reaction.borrow().as_ref().map_or(false, |r| {
                            matches!(&r.r#type, tdlib::enums::ReactionType::CustomEmoji(cur) if cur.custom_emoji_id == custom_emoji_id)
                        });
                            if still_same {
                                imp.sticker.update_sticker_thumbnail(sticker, session);
                            }
                        }
                    }
                    Err(e) => log::warn!("Failed to load custom emoji: {:?}", e),
                }
            }
        ));
    }

    fn on_clicked(&self) {
        let reaction = match &*self.imp().reaction.borrow() {
            Some(r) => r.clone(),
            None => return,
        };
        let message = match &*self.imp().message.borrow() {
            Some(m) => m.clone(),
            None => return,
        };

        let reaction_type = reaction.r#type.clone();
        let is_chosen = reaction.is_chosen;

        utils::spawn(async move {
            if is_chosen {
                if let Err(e) = message.remove_reaction(reaction_type).await {
                    log::warn!("Failed to remove reaction: {:?}", e);
                }
            } else if let Err(e) = message.add_reaction(reaction_type, false).await {
                log::warn!("Failed to add reaction: {:?}", e);
            }
        });
    }
}

// ==========================================
// MessageReactions (Bar) Subclass
// ==========================================

mod imp_bar {
    use super::*;

    #[derive(Debug, Default, CompositeTemplate)]
    #[template(resource = "/app/drey/paper-plane/ui/session/content/message_row/reactions_bar.ui")]
    pub(crate) struct MessageReactions {
        pub(super) message: RefCell<Option<model::Message>>,
        pub(super) interaction_info_signal_group: OnceCell<glib::SignalGroup>,
        #[template_child]
        pub(super) flowbox_: TemplateChild<gtk::FlowBox>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for MessageReactions {
        const NAME: &'static str = "PaplMessageReactions";
        type Type = super::MessageReactions;
        type ParentType = adw::Bin;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for MessageReactions {
        fn constructed(&self) {
            self.parent_constructed();
            self.obj().create_signal_groups();
        }
    }

    impl WidgetImpl for MessageReactions {}
    impl BinImpl for MessageReactions {}
}

glib::wrapper! {
    pub(crate) struct MessageReactions(ObjectSubclass<imp_bar::MessageReactions>)
        @extends gtk::Widget, adw::Bin,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl MessageReactions {
    pub(crate) fn new() -> Self {
        glib::Object::new()
    }

    fn create_signal_groups(&self) {
        let imp = self.imp();
        let sig_group = glib::SignalGroup::new::<model::MessageInteractionInfo>();
        sig_group.connect_notify_local(
            Some("reactions-count"),
            clone!(
                #[weak(rename_to = obj)]
                self,
                move |_, _| {
                    obj.update_reactions();
                }
            ),
        );
        imp.interaction_info_signal_group.set(sig_group).unwrap();
    }

    pub(crate) fn set_message(&self, message: Option<&model::Message>) {
        let imp = self.imp();

        if let Some(message) = message {
            imp.message.replace(Some(message.clone()));
            imp.interaction_info_signal_group
                .get()
                .unwrap()
                .set_target(Some(&message.interaction_info()));
        } else {
            imp.message.replace(None);
            imp.interaction_info_signal_group
                .get()
                .unwrap()
                .set_target(None::<&model::MessageInteractionInfo>);
        }

        self.update_reactions();
    }

    fn update_reactions(&self) {
        let flowbox = &*self.imp().flowbox_;
        while let Some(child) = flowbox.first_child() {
            flowbox.remove(&child);
        }

        let message = match self.imp().message.borrow().as_ref() {
            Some(m) => m.clone(),
            None => {
                self.set_visible(false);
                return;
            }
        };

        let reactions = message.interaction_info().reactions();
        if reactions.is_empty() {
            self.set_visible(false);
            return;
        }

        self.set_visible(true);

        for reaction in reactions {
            let pill = MessageReactionPill::new();
            pill.set_reaction(reaction, &message);
            flowbox.append(&pill);
        }
    }
}

// ==========================================
// MessageReactionsMenu Subclass
// ==========================================

mod imp_menu {
    use super::*;

    #[derive(Debug, Default, CompositeTemplate)]
    #[template(resource = "/app/drey/paper-plane/ui/session/content/message_row/reactions_menu.ui")]
    pub(crate) struct MessageReactionsMenu {
        pub(super) message: RefCell<Option<model::Message>>,
        #[template_child]
        pub(super) reactions_box: TemplateChild<gtk::Box>,
        #[template_child]
        pub(super) expand_button: TemplateChild<gtk::Button>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for MessageReactionsMenu {
        const NAME: &'static str = "PaplMessageReactionsMenu";
        type Type = super::MessageReactionsMenu;
        type ParentType = adw::Bin;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for MessageReactionsMenu {
        fn constructed(&self) {
            self.parent_constructed();

            let obj = self.obj();
            self.expand_button.connect_clicked(clone!(
                #[weak]
                obj,
                move |_btn| {
                    if let Some(popover) = obj.ancestor(gtk::PopoverMenu::static_type()) {
                        popover
                            .downcast::<gtk::PopoverMenu>()
                            .unwrap()
                            .set_visible_submenu(Some("all_reactions"));
                    }
                }
            ));
        }
    }

    impl WidgetImpl for MessageReactionsMenu {}
    impl BinImpl for MessageReactionsMenu {}
}

glib::wrapper! {
    pub(crate) struct MessageReactionsMenu(ObjectSubclass<imp_menu::MessageReactionsMenu>)
        @extends gtk::Widget, adw::Bin,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl MessageReactionsMenu {
    pub(crate) fn new() -> Self {
        glib::Object::new()
    }

    pub(crate) fn set_message(&self, message: &model::Message) {
        self.imp().message.replace(Some(message.clone()));
        self.load_available_reactions();
    }

    pub(crate) fn clear_message(&self) {
        self.imp().message.take();
        self.clear();
        self.set_visible(false);
    }

    fn load_available_reactions(&self) {
        let message = match self.imp().message.borrow().as_ref() {
            Some(m) => m.clone(),
            None => return,
        };
        let chat = message.chat_();
        let session = chat.session_();
        let client_id = session.client_().id();

        self.clear();
        self.set_visible(false);

        utils::spawn(clone!(
            #[weak(rename_to = obj)]
            self,
            #[strong]
            message,
            #[strong]
            chat,
            #[strong]
            session,
            async move {
                match tdlib::functions::get_message_available_reactions(
                    chat.id(),
                    message.id(),
                    5,
                    client_id,
                )
                .await
                {
                    Ok(available) => {
                        if obj.imp().message.borrow().as_ref() == Some(&message) {
                            obj.populate(available, &message, &session);
                        }
                    }
                    Err(e) => log::warn!("Failed to load available reactions: {:?}", e),
                }
            }
        ));
    }

    fn clear(&self) {
        let imp = self.imp();
        let row = &*imp.reactions_box;
        while let Some(child) = row.first_child() {
            row.remove(&child);
        }
        imp.expand_button.set_visible(false);
    }

    fn make_button(
        &self,
        reaction: &tdlib::types::AvailableReaction,
        chosen: &[tdlib::types::MessageReaction],
        message: &model::Message,
        session: &model::ClientStateSession,
    ) -> gtk::Button {
        let button = gtk::Button::new();
        button.add_css_class("flat");
        button.add_css_class("reaction-menu-pill");
        button.set_focus_on_click(false);

        if chosen
            .iter()
            .any(|r| r.is_chosen && reactions_match(&r.r#type, &reaction.r#type))
        {
            button.add_css_class("chosen");
        }

        match &reaction.r#type {
            tdlib::enums::ReactionType::Emoji(e) => {
                let label = gtk::Label::new(Some(&e.emoji));
                label.add_css_class("reaction-menu-emoji");
                button.set_child(Some(&label));
            }
            tdlib::enums::ReactionType::CustomEmoji(c) => {
                let sticker: ui::Sticker = glib::Object::new();
                sticker.set_longer_side_size(28);
                button.set_child(Some(&sticker));
                self.load_custom_emoji_sticker(c.custom_emoji_id, &sticker, session);
            }
            tdlib::enums::ReactionType::Paid => {
                let label = gtk::Label::new(Some("⭐"));
                label.add_css_class("reaction-menu-emoji");
                button.set_child(Some(&label));
            }
        }

        let reaction_type = reaction.r#type.clone();
        button.connect_clicked(clone!(
            #[weak(rename_to = obj)]
            self,
            #[strong]
            message,
            #[strong]
            reaction_type,
            move |_| {
                let reaction_type = reaction_type.clone();
                let message = message.clone();

                let is_chosen = message
                    .interaction_info()
                    .reactions()
                    .iter()
                    .any(|r| reactions_match(&r.r#type, &reaction_type));

                utils::spawn(async move {
                    if is_chosen {
                        if let Err(e) = message.remove_reaction(reaction_type).await {
                            log::warn!("Failed to remove reaction: {:?}", e);
                        }
                    } else if let Err(e) = message.add_reaction(reaction_type, false).await {
                        log::warn!("Failed to add reaction: {:?}", e);
                    }
                });

                // Close the ancestor popover menu after reacting
                if let Some(popover) = obj.ancestor(gtk::PopoverMenu::static_type()) {
                    popover.downcast::<gtk::PopoverMenu>().unwrap().popdown();
                }
            }
        ));

        button
    }

    fn populate(
        &self,
        available: tdlib::enums::AvailableReactions,
        message: &model::Message,
        session: &model::ClientStateSession,
    ) {
        self.clear();

        let tdlib::enums::AvailableReactions::AvailableReactions(avail) = available;

        // Top 5 from top_reactions in the fixed row
        let top: Vec<tdlib::types::AvailableReaction> = avail
            .top_reactions
            .into_iter()
            .chain(avail.recent_reactions)
            .chain(avail.popular_reactions)
            .fold(Vec::new(), |mut acc, r| {
                if !acc.iter().any(|e| reactions_match(&e.r#type, &r.r#type)) {
                    acc.push(r);
                }
                acc
            });

        if top.is_empty() {
            self.set_visible(false);
            return;
        }

        self.set_visible(true);

        let chosen = message.interaction_info().reactions();
        let reactions_box = &*self.imp().reactions_box;

        for reaction in top.iter().take(5) {
            reactions_box.append(&self.make_button(reaction, &chosen, message, session));
        }

        // Show expand button if there are remaining reactions
        if top.len() > 5 {
            self.imp().expand_button.set_visible(true);
        }
    }

    fn load_custom_emoji_sticker(
        &self,
        custom_emoji_id: i64,
        sticker_widget: &ui::Sticker,
        session: &model::ClientStateSession,
    ) {
        let client_id = session.client_().id();
        let sticker_widget = sticker_widget.downgrade();
        utils::spawn(clone!(
            #[strong]
            session,
            async move {
                match tdlib::functions::get_custom_emoji_stickers(vec![custom_emoji_id], client_id)
                    .await
                {
                    Ok(stickers) => {
                        let tdlib::enums::Stickers::Stickers(s) = stickers;
                        if let (Some(sticker_widget), Some(sticker)) =
                            (sticker_widget.upgrade(), s.stickers.into_iter().next())
                        {
                            sticker_widget.update_sticker_thumbnail(sticker, session);
                        }
                    }
                    Err(e) => log::warn!("Failed to load custom emoji sticker: {:?}", e),
                }
            }
        ));
    }
}

// ==========================================
// MessageAllReactionsMenu Subclass
// ==========================================

mod imp_all_menu {
    use super::*;

    #[derive(Debug, Default, CompositeTemplate)]
    #[template(
        resource = "/app/drey/paper-plane/ui/session/content/message_row/all_reactions_menu.ui"
    )]
    pub(crate) struct MessageAllReactionsMenu {
        pub(super) message: RefCell<Option<model::Message>>,
        #[template_child]
        pub(super) back_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub(super) grid_flowbox: TemplateChild<gtk::FlowBox>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for MessageAllReactionsMenu {
        const NAME: &'static str = "PaplMessageAllReactionsMenu";
        type Type = super::MessageAllReactionsMenu;
        type ParentType = adw::Bin;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for MessageAllReactionsMenu {
        fn constructed(&self) {
            self.parent_constructed();

            let obj = self.obj();
            self.back_button.connect_clicked(clone!(
                #[weak]
                obj,
                move |_btn| {
                    if let Some(popover) = obj.ancestor(gtk::PopoverMenu::static_type()) {
                        popover
                            .downcast::<gtk::PopoverMenu>()
                            .unwrap()
                            .set_visible_submenu(Some("main"));
                    }
                }
            ));
        }
    }

    impl WidgetImpl for MessageAllReactionsMenu {}
    impl BinImpl for MessageAllReactionsMenu {}
}

glib::wrapper! {
    pub(crate) struct MessageAllReactionsMenu(ObjectSubclass<imp_all_menu::MessageAllReactionsMenu>)
        @extends gtk::Widget, adw::Bin,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl MessageAllReactionsMenu {
    pub(crate) fn new() -> Self {
        glib::Object::new()
    }

    pub(crate) fn set_message(&self, message: &model::Message) {
        self.imp().message.replace(Some(message.clone()));
        self.load_available_reactions();
    }

    pub(crate) fn clear_message(&self) {
        self.imp().message.take();
        self.clear();
        self.set_visible(false);
    }

    fn load_available_reactions(&self) {
        let message = match self.imp().message.borrow().as_ref() {
            Some(m) => m.clone(),
            None => return,
        };
        let chat = message.chat_();
        let session = chat.session_();
        let client_id = session.client_().id();

        self.clear();
        self.set_visible(false);

        utils::spawn(clone!(
            #[weak(rename_to = obj)]
            self,
            #[strong]
            message,
            #[strong]
            chat,
            #[strong]
            session,
            async move {
                match tdlib::functions::get_message_available_reactions(
                    chat.id(),
                    message.id(),
                    5,
                    client_id,
                )
                .await
                {
                    Ok(available) => {
                        if obj.imp().message.borrow().as_ref() == Some(&message) {
                            obj.populate(available, &message, &session);
                        }
                    }
                    Err(e) => log::warn!("Failed to load available reactions: {:?}", e),
                }
            }
        ));
    }

    fn clear(&self) {
        let imp = self.imp();
        let grid = &*imp.grid_flowbox;
        while let Some(child) = grid.first_child() {
            grid.remove(&child);
        }
    }

    fn make_button(
        &self,
        reaction: &tdlib::types::AvailableReaction,
        chosen: &[tdlib::types::MessageReaction],
        message: &model::Message,
        session: &model::ClientStateSession,
    ) -> gtk::Button {
        let button = gtk::Button::new();
        button.add_css_class("flat");
        button.add_css_class("reaction-menu-pill");
        button.set_focus_on_click(false);

        if chosen
            .iter()
            .any(|r| r.is_chosen && reactions_match(&r.r#type, &reaction.r#type))
        {
            button.add_css_class("chosen");
        }

        match &reaction.r#type {
            tdlib::enums::ReactionType::Emoji(e) => {
                let label = gtk::Label::new(Some(&e.emoji));
                label.add_css_class("reaction-menu-emoji");
                button.set_child(Some(&label));
            }
            tdlib::enums::ReactionType::CustomEmoji(c) => {
                let sticker: ui::Sticker = glib::Object::new();
                sticker.set_longer_side_size(28);
                button.set_child(Some(&sticker));
                self.load_custom_emoji_sticker(c.custom_emoji_id, &sticker, session);
            }
            tdlib::enums::ReactionType::Paid => {
                let label = gtk::Label::new(Some("⭐"));
                label.add_css_class("reaction-menu-emoji");
                button.set_child(Some(&label));
            }
        }

        let reaction_type = reaction.r#type.clone();
        button.connect_clicked(clone!(
            #[weak(rename_to = obj)]
            self,
            #[strong]
            message,
            #[strong]
            reaction_type,
            move |_| {
                let reaction_type = reaction_type.clone();
                let message = message.clone();

                let is_chosen = message
                    .interaction_info()
                    .reactions()
                    .iter()
                    .any(|r| reactions_match(&r.r#type, &reaction_type));

                utils::spawn(async move {
                    if is_chosen {
                        if let Err(e) = message.remove_reaction(reaction_type).await {
                            log::warn!("Failed to remove reaction: {:?}", e);
                        }
                    } else if let Err(e) = message.add_reaction(reaction_type, false).await {
                        log::warn!("Failed to add reaction: {:?}", e);
                    }
                });

                // Close the ancestor popover menu after reacting
                if let Some(popover) = obj.ancestor(gtk::PopoverMenu::static_type()) {
                    popover.downcast::<gtk::PopoverMenu>().unwrap().popdown();
                }
            }
        ));

        button
    }

    fn populate(
        &self,
        available: tdlib::enums::AvailableReactions,
        message: &model::Message,
        session: &model::ClientStateSession,
    ) {
        self.clear();

        let tdlib::enums::AvailableReactions::AvailableReactions(avail) = available;

        // Collect all reactions deduplicated, in priority order
        let mut all: Vec<tdlib::types::AvailableReaction> = Vec::new();
        for r in avail
            .top_reactions
            .into_iter()
            .chain(avail.recent_reactions)
            .chain(avail.popular_reactions)
        {
            if !all.iter().any(|e| reactions_match(&e.r#type, &r.r#type)) {
                all.push(r);
            }
        }

        if all.is_empty() {
            self.set_visible(false);
            return;
        }

        self.set_visible(true);

        let chosen = message.interaction_info().reactions();
        let grid = &*self.imp().grid_flowbox;

        for reaction in all.iter() {
            grid.append(&self.make_button(reaction, &chosen, message, session));
        }
    }

    fn load_custom_emoji_sticker(
        &self,
        custom_emoji_id: i64,
        sticker_widget: &ui::Sticker,
        session: &model::ClientStateSession,
    ) {
        let client_id = session.client_().id();
        let sticker_widget = sticker_widget.downgrade();
        utils::spawn(clone!(
            #[strong]
            session,
            async move {
                match tdlib::functions::get_custom_emoji_stickers(vec![custom_emoji_id], client_id)
                    .await
                {
                    Ok(stickers) => {
                        let tdlib::enums::Stickers::Stickers(s) = stickers;
                        if let (Some(sticker_widget), Some(sticker)) =
                            (sticker_widget.upgrade(), s.stickers.into_iter().next())
                        {
                            sticker_widget.update_sticker_thumbnail(sticker, session);
                        }
                    }
                    Err(e) => log::warn!("Failed to load custom emoji sticker: {:?}", e),
                }
            }
        ));
    }
}

fn reactions_match(a: &tdlib::enums::ReactionType, b: &tdlib::enums::ReactionType) -> bool {
    match (a, b) {
        (tdlib::enums::ReactionType::Emoji(e1), tdlib::enums::ReactionType::Emoji(e2)) => {
            e1.emoji == e2.emoji
        }
        (
            tdlib::enums::ReactionType::CustomEmoji(c1),
            tdlib::enums::ReactionType::CustomEmoji(c2),
        ) => c1.custom_emoji_id == c2.custom_emoji_id,
        _ => false,
    }
}
