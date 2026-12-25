mod bot_controls;

use std::cell::Cell;
use std::cell::OnceCell;
use std::cell::RefCell;
use std::sync::OnceLock;

use adw::prelude::*;
use gettextrs::gettext;
use glib::clone;
use gtk::glib;
use gtk::subclass::prelude::*;
use gtk::CompositeTemplate;

use crate::expressions;
use crate::i18n::gettext_f;
use crate::model;
use crate::strings;
use crate::types::MessageId;
use crate::ui;
use crate::utils;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum ChatActionBarState {
    #[default]
    Composing,
    Replying(i64),
    Editing(i64),
}
impl ChatActionBarState {
    fn replying(&self) -> i64 {
        match self {
            Self::Replying(message_id) => *message_id,
            _ => 0,
        }
    }
}

mod imp {
    use super::*;

    #[derive(Debug, Default, CompositeTemplate)]
    #[template(resource = "/app/drey/paper-plane/ui/session/content/chat_action_bar.ui")]
    pub(crate) struct ChatActionBar {
        pub(super) chat: glib::WeakRef<model::Chat>,
        pub(super) scope: RefCell<model::ChatHistoryScope>,
        pub(super) sending: Cell<bool>,
        pub(super) is_direct_messages_chat: Cell<bool>,
        pub(super) chat_action_in_cooldown: Cell<bool>,
        pub(super) state: Cell<ChatActionBarState>,
        pub(super) saving_edit: Cell<bool>,
        pub(super) edit_generation: Cell<u64>,
        pub(super) saved_composition:
            RefCell<Option<(ChatActionBarState, Option<model::BoxedFormattedText>)>>,
        pub(super) media_picker: RefCell<Option<ui::MediaPicker>>,
        pub(super) picker_composition: RefCell<Option<model::BoxedFormattedText>>,
        pub(super) chat_signal_group: OnceCell<glib::SignalGroup>,
        pub(super) basic_group_signal_group: OnceCell<glib::SignalGroup>,
        pub(super) supergroup_signal_group: OnceCell<glib::SignalGroup>,
        pub(super) forum_signal_group: OnceCell<glib::SignalGroup>,
        pub(super) bindings: RefCell<Vec<gtk::ExpressionWatch>>,
        pub(super) user_signal_group: OnceCell<glib::SignalGroup>,
        pub(super) keyboard_generation: Cell<u64>,
        pub(super) keyboard_message: RefCell<Option<model::Message>>,
        pub(super) keyboard_handler: RefCell<Option<glib::SignalHandlerId>>,
        pub(super) keyboard_visibility: RefCell<super::super::bot_keyboard::KeyboardVisibility>,
        pub(super) keyboard_failed: Cell<bool>,
        pub(super) starting_bot: Cell<bool>,
        pub(super) start_sent: Cell<bool>,
        #[template_child]
        pub(super) keyboard_toggle: TemplateChild<gtk::ToggleButton>,
        #[template_child]
        pub(super) keyboard_revealer: TemplateChild<gtk::Revealer>,
        #[template_child]
        pub(super) keyboard_rows: TemplateChild<gtk::Box>,
        #[template_child]
        pub(super) top_bar_revealer: TemplateChild<gtk::Revealer>,
        #[template_child]
        pub(super) top_bar_image: TemplateChild<gtk::Image>,
        #[template_child]
        pub(super) top_bar_title_label: TemplateChild<gtk::Inscription>,
        #[template_child]
        pub(super) top_bar_message_label: TemplateChild<gtk::Inscription>,
        #[template_child]
        pub(super) message_entry: TemplateChild<ui::MessageEntry>,
        #[template_child]
        pub(super) send_message_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub(super) select_file_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub(super) restriction_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub(super) mute_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub(super) join_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub(super) action_bar_stack: TemplateChild<gtk::Stack>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for ChatActionBar {
        const NAME: &'static str = "PaplChatActionBar";
        type Type = super::ChatActionBar;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();

            klass.install_action("chat-action-bar.toggle-keyboard", None, |widget, _, _| {
                widget.toggle_keyboard();
            });
            klass.install_action_async(
                "chat-action-bar.start-bot",
                None,
                |widget, _, _| async move {
                    widget.start_bot().await;
                },
            );

            klass.install_action(
                "chat-action-bar.cancel-action",
                None,
                move |widget, _, _| {
                    widget.cancel_action();
                },
            );
            klass.install_action_async(
                "chat-action-bar.select-file",
                None,
                |widget, _, _| async move {
                    widget.select_file().await;
                },
            );
            klass.install_action_async(
                "chat-action-bar.send-message",
                None,
                |widget, _, _| async move {
                    if let ChatActionBarState::Editing(_) = widget.imp().state.get() {
                        widget.edit_message().await;
                    } else {
                        widget.send_text_message().await;
                    }
                },
            );
            klass.install_action_async(
                "chat-action-bar.join-chat",
                None,
                |widget, _, _| async move {
                    let chat = widget.chat().unwrap();
                    match tdlib::functions::join_chat(chat.id(), chat.session_().client_().id())
                        .await
                    {
                        Ok(tdlib::enums::ChatJoinResult::Success(_)) => {
                            if matches!(
                                widget.scope(),
                                model::ChatHistoryScope::Thread(_)
                                    | model::ChatHistoryScope::Forum(_)
                            ) {
                                widget.update_stack_page();
                            } else {
                                let session = utils::ancestor::<_, ui::Session>(&widget);
                                session.sidebar().set_selected_chat(Some(&chat));
                            }
                        }
                        Ok(tdlib::enums::ChatJoinResult::RequestSent) => {
                            utils::show_toast(
                                &widget,
                                gettext("Your request to join has been sent."),
                            );
                        }
                        Ok(tdlib::enums::ChatJoinResult::GuardBotApprovalRequired(_)) => {
                            utils::show_toast(
                                &widget,
                                gettext("Additional approval is required to join this chat."),
                            );
                        }
                        Ok(tdlib::enums::ChatJoinResult::Declined) => {
                            utils::show_toast(
                                &widget,
                                gettext("Your request to join was declined."),
                            );
                        }
                        Err(e) if e.message == "INVITE_REQUEST_SENT" => {
                            utils::show_toast(
                                &widget,
                                gettext("Your request to join has been sent."),
                            );
                        }
                        Err(e) => {
                            log::warn!("Failed to join chat: {e:?}");
                            utils::show_toast(
                                &widget,
                                gettext_f("Failed to join chat: {error}", &[("error", &e.message)]),
                            );
                        }
                    }
                },
            );
            klass.install_action_async(
                "chat-action-bar.toggle-mute",
                None,
                |widget, _, _| async move {
                    widget.toggle_mute().await;
                },
            );
            klass.install_action_async(
                "chat-action-bar.unblock-chat",
                None,
                |widget, _, _| async move {
                    let chat = widget.chat().unwrap();
                    if let model::ChatType::Private(user) = chat.chat_type() {
                        let message_sender =
                            tdlib::enums::MessageSender::User(tdlib::types::MessageSenderUser {
                                user_id: user.id(),
                            });
                        let result = tdlib::functions::set_message_sender_block_list(
                            message_sender,
                            None,
                            chat.session_().client_().id(),
                        )
                        .await;
                        if let Err(e) = result {
                            log::warn!("Failed to unblock user: {:?}", e);
                        }
                    }
                },
            )
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for ChatActionBar {
        fn properties() -> &'static [glib::ParamSpec] {
            static PROPERTIES: OnceLock<Vec<glib::ParamSpec>> = OnceLock::new();
            PROPERTIES.get_or_init(|| {
                vec![glib::ParamSpecObject::builder::<model::Chat>("chat")
                    .explicit_notify()
                    .build()]
            })
        }

        fn set_property(&self, _id: usize, value: &glib::Value, pspec: &glib::ParamSpec) {
            match pspec.name() {
                "chat" => self.obj().set_chat(value.get().unwrap()),
                _ => unimplemented!(),
            }
        }

        fn property(&self, _id: usize, pspec: &glib::ParamSpec) -> glib::Value {
            match pspec.name() {
                "chat" => self.obj().chat().to_value(),
                _ => unimplemented!(),
            }
        }

        fn constructed(&self) {
            self.parent_constructed();

            let obj = self.obj();

            obj.layout_manager()
                .and_then(|l| l.downcast::<gtk::BoxLayout>().ok())
                .unwrap()
                .set_orientation(gtk::Orientation::Vertical);

            self.message_entry.connect_formatted_text_notify(clone!(
                #[weak]
                obj,
                move |_, _| {
                    obj.update_send_enabled();

                    // Send typing action
                    utils::spawn(clone!(
                        #[weak]
                        obj,
                        async move {
                            obj.send_chat_action(tdlib::enums::ChatAction::Typing).await;
                        }
                    ));
                }
            ));

            self.message_entry.connect_paste_clipboard(clone!(
                #[weak]
                obj,
                move |_| {
                    obj.handle_paste_action();
                }
            ));

            self.message_entry.connect_emoji_button_press(clone!(
                #[weak]
                obj,
                move |_, button| {
                    obj.show_media_picker(&button);
                }
            ));

            // The message entry is always empty at this point, so disable the
            // send-message action
            obj.action_set_enabled("chat-action-bar.send-message", false);

            self.message_entry.connect_activate(clone!(
                #[weak]
                obj,
                move |_| {
                    obj.activate_action("chat-action-bar.send-message", None)
                        .unwrap()
                }
            ));

            obj.create_signal_groups();
        }

        fn dispose(&self) {
            self.obj().clear_bot_keyboard();
            self.forum_signal_group
                .get()
                .unwrap()
                .set_target(None::<&model::ForumTopic>);
            self.top_bar_revealer.unparent();
            self.action_bar_stack.unparent();
            self.keyboard_revealer.unparent();
            if let Some(media_picker) = self.media_picker.take() {
                media_picker.unparent();
            }
        }
    }

    impl WidgetImpl for ChatActionBar {
        fn unmap(&self) {
            self.obj().save_draft();
            self.parent_unmap();
        }

        fn map(&self) {
            self.parent_map();
            self.obj().focus_entry();
        }
    }
}

glib::wrapper! {
    pub(crate) struct ChatActionBar(ObjectSubclass<imp::ChatActionBar>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for ChatActionBar {
    fn default() -> Self {
        Self::new()
    }
}

impl ChatActionBar {
    pub(crate) fn focus_entry(&self) {
        let chat = self.chat();
        let scope = self.scope();
        glib::idle_add_local_once(clone!(
            #[weak(rename_to = obj)]
            self,
            move || {
                if chat.is_none() || obj.chat() != chat || obj.scope() != scope || !obj.is_mapped()
                {
                    return;
                }
                let imp = obj.imp();
                if imp.action_bar_stack.visible_child_name().as_deref() != Some("entry")
                    || !imp.message_entry.is_sensitive()
                {
                    return;
                }
                if let Some(content) = obj
                    .ancestor(ui::Content::static_type())
                    .and_downcast::<ui::Content>()
                {
                    let history = obj
                        .ancestor(ui::ChatHistory::static_type())
                        .and_downcast::<ui::ChatHistory>();
                    if content.top_chat_history() != history {
                        return;
                    }
                }
                if let Some(window) = obj.root().and_downcast::<ui::Window>() {
                    if window.visible_dialog().is_some() || window.media_viewer().is_visible() {
                        return;
                    }
                }
                imp.message_entry.grab_focus();
            }
        ));
    }

    fn update_send_enabled(&self) {
        let imp = self.imp();
        let has_text = imp
            .message_entry
            .formatted_text()
            .is_some_and(|text| text.0.text.contains(|c: char| !c.is_whitespace()));
        let editing_caption = if let ChatActionBarState::Editing(id) = imp.state.get() {
            self.chat()
                .and_then(|chat| chat.message(id))
                .is_some_and(|message| {
                    matches!(
                        message.content().0,
                        tdlib::enums::MessageContent::MessagePhoto(_)
                            | tdlib::enums::MessageContent::MessageVideo(_)
                    )
                })
        } else {
            false
        };
        let can_compose = imp.action_bar_stack.visible_child_name().as_deref() == Some("entry");
        self.action_set_enabled("chat-action-bar.select-file", can_compose);
        self.action_set_enabled(
            "chat-action-bar.send-message",
            (!imp.saving_edit.get() || !matches!(imp.state.get(), ChatActionBarState::Editing(_)))
                && !imp.sending.get()
                && can_compose
                && (has_text || editing_caption),
        );
        self.update_bot_controls();
    }

    pub(crate) fn new() -> Self {
        glib::Object::new()
    }

    fn create_signal_groups(&self) {
        let imp = self.imp();

        let forum_signal_group = glib::SignalGroup::new::<model::ForumTopic>();
        forum_signal_group.connect_notify_local(
            Some("is-closed"),
            clone!(
                #[weak(rename_to = obj)]
                self,
                move |_, _| obj.update_stack_page()
            ),
        );
        imp.forum_signal_group.set(forum_signal_group).unwrap();

        let chat_signal_group = glib::SignalGroup::new::<model::Chat>();
        chat_signal_group.connect_notify_local(
            Some("notification-settings"),
            clone!(
                #[weak(rename_to = obj)]
                self,
                move |_, _| {
                    obj.update_stack_page();
                }
            ),
        );
        chat_signal_group.connect_notify_local(
            Some("block-list"),
            clone!(
                #[weak(rename_to = obj)]
                self,
                move |_, _| {
                    obj.update_stack_page();
                }
            ),
        );
        chat_signal_group.connect_notify_local(
            Some("permissions"),
            clone!(
                #[weak(rename_to = obj)]
                self,
                move |_, _| obj.update_stack_page()
            ),
        );
        imp.chat_signal_group.set(chat_signal_group).unwrap();

        imp.chat_signal_group.get().unwrap().connect_notify_local(
            Some("last-message"),
            clone!(
                #[weak(rename_to = obj)]
                self,
                move |_, _| {
                    if obj.chat().is_some_and(|chat| chat.last_message().is_some()) {
                        obj.imp().start_sent.set(false);
                    }
                    obj.update_stack_page();
                }
            ),
        );
        imp.chat_signal_group.get().unwrap().connect_notify_local(
            Some("reply-markup-message-id"),
            clone!(
                #[weak(rename_to = obj)]
                self,
                move |_, _| obj.load_bot_keyboard()
            ),
        );
        let user_signal_group = glib::SignalGroup::new::<model::User>();
        user_signal_group.connect_notify_local(
            Some("user-type"),
            clone!(
                #[weak(rename_to = obj)]
                self,
                move |_, _| obj.update_stack_page()
            ),
        );
        imp.user_signal_group.set(user_signal_group).unwrap();

        let basic_group_signal_group = glib::SignalGroup::new::<model::BasicGroup>();
        basic_group_signal_group.connect_notify_local(
            Some("status"),
            clone!(
                #[weak(rename_to = obj)]
                self,
                move |_, _| {
                    obj.update_stack_page();
                }
            ),
        );
        imp.basic_group_signal_group
            .set(basic_group_signal_group)
            .unwrap();

        let supergroup_signal_group = glib::SignalGroup::new::<model::Supergroup>();
        supergroup_signal_group.connect_notify_local(
            None,
            clone!(
                #[weak(rename_to = obj)]
                self,
                move |_, _| {
                    obj.update_stack_page();
                }
            ),
        );
        imp.supergroup_signal_group
            .set(supergroup_signal_group)
            .unwrap();
    }

    fn cancel_action(&self) {
        use ChatActionBarState::*;

        if let Editing(_) = self.imp().state.get() {
            self.imp().message_entry.set_sensitive(true);
            if let Some((state, text)) = self.imp().saved_composition.take() {
                self.set_state(state);
                self.imp().message_entry.set_formatted_text(text);
                return;
            }
            // If we were editing, go back to the previous state by loading the
            // draft message if we have one, otherwise just reset everything
            // and go back to the "Composing" state.
            if let Some(draft_message) = self.draft() {
                self.load_draft_message(draft_message);
            } else {
                self.reset();
            }
        } else {
            // We were probably replying, so just go back to "Composing" state
            self.set_state(Composing);
        }
    }

    fn set_state(&self, state: ChatActionBarState) {
        if let ChatActionBarState::Replying(id) = state {
            if self
                .chat()
                .and_then(|chat| chat.message(chat.resolve_message_id(id)))
                .is_some_and(|message| !message.can_reply())
            {
                return;
            }
        }
        let imp = self.imp();
        if imp.state.get() == state {
            return;
        }

        // If we were editing, reset the message entry
        if let ChatActionBarState::Editing(_) = imp.state.get() {
            self.imp().message_entry.set_formatted_text(None);
        }

        // If the new state is "Editing", save the current
        // message composition state as draft message first
        if matches!(state, ChatActionBarState::Editing(_))
            && !matches!(imp.state.get(), ChatActionBarState::Editing(_))
        {
            imp.saved_composition
                .replace(Some((imp.state.get(), imp.message_entry.formatted_text())));
            utils::spawn(self.save_message_as_draft());
        }

        imp.state.set(state);
        imp.edit_generation
            .set(imp.edit_generation.get().wrapping_add(1));

        self.update_top_bar();
        self.update_send_button();

        if let ChatActionBarState::Editing(message_id) = state {
            self.load_message_to_edit(message_id);
        }
        self.update_send_enabled();
    }

    pub(crate) fn reconcile_sent_message(&self, old_id: i64, new_id: i64) {
        let remap = |state| match state {
            ChatActionBarState::Replying(id) if id == old_id => {
                ChatActionBarState::Replying(new_id)
            }
            ChatActionBarState::Editing(id) if id == old_id => ChatActionBarState::Editing(new_id),
            state => state,
        };
        let imp = self.imp();
        imp.state.set(remap(imp.state.get()));
        if let Some((state, _)) = imp.saved_composition.borrow_mut().as_mut() {
            *state = remap(*state);
        }
        if let Some(picker) = imp.media_picker.borrow().as_ref() {
            if picker.reply_to_message_id() == old_id {
                picker.set_reply_to_message_id(new_id);
            }
        }
        self.update_top_bar();
    }

    fn update_top_bar(&self) {
        use ChatActionBarState::*;
        let imp = self.imp();

        match imp.state.get() {
            Composing => {
                imp.top_bar_title_label.set_text(None);
                imp.top_bar_message_label.set_text(None);
                imp.top_bar_revealer.set_reveal_child(false);
            }
            Replying(message_id) => {
                // TODO: Use TDLib to retrieve the message if we don't have it locally
                if let Some(message) = self.chat().and_then(|c| c.message(message_id)) {
                    // TODO: Make these labels auto update
                    imp.top_bar_title_label
                        .set_text(Some(&strings::message_sender(&message.sender(), true)));
                    imp.top_bar_message_label
                        .set_text(Some(&strings::message_content(&message)));
                } else {
                    imp.top_bar_title_label.set_text(Some(&gettext("Unknown")));
                    imp.top_bar_message_label
                        .set_text(Some(&gettext("Deleted Message")));
                }

                imp.top_bar_image
                    .set_icon_name(Some("mail-reply-sender-symbolic"));
                imp.top_bar_revealer.set_reveal_child(true);
            }
            Editing(message_id) => {
                // TODO: Use TDLib to retrieve the message if we don't have it locally
                if let Some(message) = self.chat().and_then(|c| c.message(message_id)) {
                    imp.top_bar_title_label
                        .set_text(Some(&gettext("Edit Message")));
                    imp.top_bar_message_label
                        .set_text(Some(&strings::message_content(&message)));
                } else {
                    imp.top_bar_title_label.set_text(Some(&gettext("Unknown")));
                    imp.top_bar_message_label
                        .set_text(Some(&gettext("Deleted Message")));
                }

                imp.top_bar_image.set_icon_name(Some("edit-symbolic"));
                imp.top_bar_revealer.set_reveal_child(true);
            }
        }
    }

    fn update_send_button(&self) {
        use ChatActionBarState::*;
        let imp = self.imp();

        match imp.state.get() {
            Editing(_) => {
                imp.send_message_button.set_icon_name("done-symbolic");
            }
            _ => {
                imp.send_message_button.set_icon_name("go-up-symbolic");
            }
        }
    }

    fn load_message_to_edit(&self, id: MessageId) {
        if let Some(chat) = self.chat() {
            let client_id = chat.session_().client_().id();

            if let Some(message) = chat.message(id) {
                if let Some(text) = message.editable_text() {
                    utils::spawn(clone!(
                        #[weak(rename_to = obj)]
                        self,
                        #[weak]
                        chat,
                        async move {
                            let markdown_text =
                                match tdlib::functions::get_markdown_text(text.clone(), client_id)
                                    .await
                                {
                                    Ok(tdlib::enums::FormattedText::FormattedText(text)) => text,
                                    Err(e) => {
                                        log::warn!("Error preparing message for editing: {e:?}");
                                        text
                                    }
                                };
                            if obj.imp().state.get() != ChatActionBarState::Editing(id)
                                || obj.chat().as_ref() != Some(&chat)
                            {
                                return;
                            }
                            obj.imp()
                                .message_entry
                                .set_formatted_text(Some(model::BoxedFormattedText(markdown_text)));
                        }
                    ));
                }
            }
        }
    }

    fn reset(&self) {
        self.set_state(ChatActionBarState::Composing);
        self.imp().message_entry.set_formatted_text(None);
    }

    async fn compose_text_message(&self) -> Option<tdlib::enums::InputMessageContent> {
        if let Some(formatted_text) = self.imp().message_entry.as_markdown().await {
            let content = tdlib::types::InputMessageText {
                text: formatted_text,
                link_preview_options: None,
                clear_draft: true,
            };

            Some(tdlib::enums::InputMessageContent::InputMessageText(content))
        } else {
            None
        }
    }

    fn show_media_picker(&self, parent: &impl IsA<gtk::Widget>) {
        if self.imp().action_bar_stack.visible_child_name().as_deref() != Some("entry") {
            return;
        }
        let imp = self.imp();
        let mut media_picker = imp.media_picker.borrow_mut();
        if media_picker.is_none() {
            let picker = ui::MediaPicker::new();
            picker.set_parent(parent);
            picker.connect_emoji_picked(clone!(
                #[weak(rename_to = obj)]
                self,
                move |_, emoji| {
                    obj.imp().message_entry.insert_at_cursor(emoji);
                }
            ));
            picker.connect_message_sent(clone!(
                #[weak(rename_to = obj)]
                self,
                move |picker| {
                    if obj.chat() == picker.chat()
                        && obj.scope().topic() == picker.topic()
                        && obj.imp().state.get().replying() == picker.reply_to_message_id()
                        && obj.imp().message_entry.formatted_text()
                            == *obj.imp().picker_composition.borrow()
                    {
                        obj.reset();
                    }
                }
            ));
            picker.connect_hide(clone!(
                #[weak(rename_to = obj)]
                self,
                move |_| {
                    obj.imp().message_entry.grab_focus();
                }
            ));
            *media_picker = Some(picker);
        }

        let picker = media_picker.as_ref().unwrap();
        imp.picker_composition
            .replace(imp.message_entry.formatted_text());
        picker.set_chat(self.chat());
        picker.set_topic(self.scope().topic());
        picker.set_reply_to_message_id(self.imp().state.get().replying());
        picker.popup();
    }

    async fn select_file(&self) {
        let Some(chat) = self.chat() else { return };
        let topic = self.scope().topic();
        let reply_id = self.imp().state.get().replying();
        let parent = self.root().and_downcast::<gtk::Window>().unwrap();
        if let Some(paths) = ui::SendMediaWindow::choose_files(&parent).await {
            ui::SendMediaWindow::new(&parent, &chat, paths, reply_id, topic).present();
        }
    }

    async fn edit_message(&self) {
        let Some(chat) = self.chat() else { return };
        let ChatActionBarState::Editing(message_id) = self.imp().state.get() else {
            return;
        };
        let Some(message) = chat.message(message_id) else {
            return;
        };
        if !message.can_be_edited() || self.imp().saving_edit.replace(true) {
            return;
        }

        let imp = self.imp();
        let generation = imp.edit_generation.get();
        imp.message_entry.set_sensitive(false);
        self.update_send_enabled();
        let caption_position = match message.content().0 {
            tdlib::enums::MessageContent::MessagePhoto(data) => Some(data.show_caption_above_media),
            tdlib::enums::MessageContent::MessageVideo(data) => Some(data.show_caption_above_media),
            _ => None,
        };
        let client_id = chat.session_().client_().id();
        let result = if let Some(above_media) = caption_position {
            let caption = imp.message_entry.as_markdown().await;
            tdlib::functions::edit_message_caption(
                chat.id(),
                message_id,
                caption,
                above_media,
                client_id,
            )
            .await
        } else if let Some(content) = self.compose_text_message().await {
            tdlib::functions::edit_message_text(chat.id(), message_id, content, client_id).await
        } else {
            imp.saving_edit.set(false);
            imp.message_entry.set_sensitive(true);
            self.update_send_enabled();
            return;
        };

        imp.saving_edit.set(false);
        imp.message_entry.set_sensitive(true);
        if self.chat().as_ref() == Some(&chat)
            && imp.state.get() == ChatActionBarState::Editing(message_id)
            && imp.edit_generation.get() == generation
        {
            match result {
                Ok(_) => self.cancel_action(),
                Err(e) if e.message == "MESSAGE_NOT_MODIFIED" => self.cancel_action(),
                Err(e) => {
                    log::warn!("Error editing message: {e:?}");
                    if let Some(window) = self.root().and_downcast::<ui::Window>() {
                        window
                            .show_toast(&gettext("Could not save the message. Please try again."));
                    }
                }
            }
            self.focus_entry();
        }
        self.update_send_enabled();
    }

    async fn send_text_message(&self) {
        let Some(chat) = self.chat() else { return };
        let Some(composition) = self.imp().message_entry.formatted_text() else {
            return;
        };
        if self.imp().sending.replace(true) {
            return;
        }
        let scope = self.scope();
        let state = self.imp().state.get();
        let client_id = chat.session_().client_().id();
        self.update_send_enabled();
        let text = match tdlib::functions::parse_markdown(composition.0.clone(), client_id).await {
            Ok(tdlib::enums::FormattedText::FormattedText(text)) => text,
            Err(_) => composition.0.clone(),
        };
        let message_id = state.replying();
        let reply_to = (message_id != 0).then(|| {
            tdlib::enums::InputMessageReplyTo::Message(tdlib::types::InputMessageReplyToMessage {
                message_id,
                quote: None,
                checklist_task_id: 0,
                poll_option_id: String::new(),
            })
        });
        let result = tdlib::functions::send_message(
            chat.id(),
            scope.topic(),
            reply_to.clone(),
            None,
            tdlib::enums::InputMessageContent::InputMessageText(tdlib::types::InputMessageText {
                text,
                link_preview_options: None,
                clear_draft: true,
            }),
            client_id,
        )
        .await;
        self.imp().sending.set(false);
        match result {
            Ok(_) => {
                if self.chat().as_ref() == Some(&chat)
                    && self.scope() == scope
                    && self.imp().state.get() == state
                    && self.imp().message_entry.formatted_text().as_ref() == Some(&composition)
                {
                    self.reset();
                    if matches!(
                        scope,
                        model::ChatHistoryScope::Thread(_) | model::ChatHistoryScope::Forum(_)
                    ) {
                        self.save_draft();
                    }
                } else if self.chat().as_ref() == Some(&chat) && self.scope() == scope {
                    self.save_draft();
                } else if let model::ChatHistoryScope::Forum(topic) = &scope {
                    if let Some(generation) = topic.clear_matching_draft(&composition.0, &reply_to)
                    {
                        let topic = topic.clone();
                        utils::spawn(async move {
                            if topic.draft_generation() != generation {
                                return;
                            }
                            match tdlib::functions::set_chat_draft_message(
                                chat.id(),
                                Some(topic.topic()),
                                None,
                                client_id,
                            )
                            .await
                            {
                                Ok(_) => topic.draft_saved(generation),
                                Err(error) => {
                                    log::warn!("Failed to clear sent topic draft: {error:?}")
                                }
                            }
                        });
                    }
                }
            }
            Err(e) => {
                log::warn!("Error sending a message: {e:?}");
                utils::show_toast(self, e.message);
            }
        }
        self.update_send_enabled();
    }

    fn is_chat_muted(&self) -> bool {
        let chat = self.chat().unwrap();
        let notifications = chat.notification_settings().0;
        if notifications.use_default_mute_for {
            chat.session_()
                .channel_chats_notification_settings()
                .0
                .mute_for
                != 0
        } else {
            notifications.mute_for != 0
        }
    }

    async fn toggle_mute(&self) {
        let chat = self.chat().unwrap();
        let mut notifications = chat.clone().notification_settings().0;
        let default = chat.session_().channel_chats_notification_settings().0;
        if default.mute_for == notifications.mute_for {
            notifications.use_default_mute_for = false;
            if notifications.mute_for == 0 {
                let now = glib::DateTime::now_utc().unwrap().to_unix() as i32;
                notifications.mute_for = i32::MAX - now
            } else {
                notifications.mute_for = 0
            }
        } else {
            notifications.use_default_mute_for = true;
        }

        let result = tdlib::functions::set_chat_notification_settings(
            chat.id(),
            notifications.clone(),
            chat.session_().client_().id(),
        )
        .await;
        if let Err(e) = result {
            log::warn!("Failed to unmute/mute chat: {:?}", e);
        }
    }

    fn save_message_as_draft(&self) -> impl std::future::Future<Output = ()> + 'static {
        let chat = self
            .chat()
            .filter(|_| !matches!(self.imp().state.get(), ChatActionBarState::Editing(_)));
        let scope = self.scope();
        let reply_id = self.imp().state.get().replying();
        let mut draft =
            self.imp()
                .message_entry
                .formatted_text()
                .map(|text| tdlib::types::DraftMessage {
                    reply_to: (reply_id != 0).then(|| {
                        tdlib::enums::InputMessageReplyTo::Message(
                            tdlib::types::InputMessageReplyToMessage {
                                message_id: reply_id,
                                quote: None,
                                checklist_task_id: 0,
                                poll_option_id: String::new(),
                            },
                        )
                    }),
                    date: glib::DateTime::now_local().unwrap().to_unix() as i32,
                    content: tdlib::enums::DraftMessageContent::Text(
                        tdlib::types::DraftMessageContentText {
                            text: text.0,
                            link_preview_options: None,
                        },
                    ),
                    effect_id: 0,
                    suggested_post_info: None,
                });
        let generation = match &scope {
            model::ChatHistoryScope::Forum(topic) if chat.is_some() => {
                topic.set_draft(draft.clone().map(model::BoxedDraftMessage))
            }
            model::ChatHistoryScope::Thread(thread) if chat.is_some() => {
                thread.set_draft(draft.clone().map(model::BoxedDraftMessage));
                thread.draft_generation()
            }
            _ => 0,
        };
        async move {
            let Some(chat) = chat else { return };
            let client_id = chat.session_().client_().id();
            if let Some(draft) = &mut draft {
                if let tdlib::enums::DraftMessageContent::Text(content) = &mut draft.content {
                    if let Ok(tdlib::enums::FormattedText::FormattedText(text)) =
                        tdlib::functions::parse_markdown(content.text.clone(), client_id).await
                    {
                        content.text = text;
                    }
                }
            }
            if let model::ChatHistoryScope::Thread(thread) = &scope {
                if thread.draft_generation() != generation {
                    return;
                }
            }
            if let model::ChatHistoryScope::Forum(topic) = &scope {
                if topic.draft_generation() != generation {
                    return;
                }
            }
            match tdlib::functions::set_chat_draft_message(
                chat.id(),
                scope.topic(),
                draft,
                client_id,
            )
            .await
            {
                Ok(_) => {
                    if let model::ChatHistoryScope::Forum(topic) = &scope {
                        topic.draft_saved(generation);
                    }
                    if let model::ChatHistoryScope::Thread(thread) = &scope {
                        thread.draft_saved(generation);
                    }
                }
                Err(e) => log::warn!("Error setting a draft message: {e:?}"),
            }
        }
    }

    fn load_draft_message(&self, message: model::BoxedDraftMessage) {
        let imp = self.imp();

        match message.0.reply_to {
            Some(tdlib::enums::InputMessageReplyTo::Message(reply_to)) => {
                self.set_state(ChatActionBarState::Replying(reply_to.message_id));
            }
            _ => self.set_state(ChatActionBarState::Composing),
        }

        if let tdlib::enums::DraftMessageContent::Text(content) = message.0.content {
            imp.message_entry
                .set_formatted_text(Some(model::BoxedFormattedText(content.text)));
        } else {
            log::warn!("Unexpected draft message type: {:?}", message.0.content);
            imp.message_entry.set_formatted_text(None);
        }
    }

    async fn send_chat_action(&self, action: tdlib::enums::ChatAction) {
        let imp = self.imp();
        if imp.chat_action_in_cooldown.get() {
            return;
        }

        if let Some(chat) = self.chat() {
            let client_id = chat.session_().client_().id();
            let chat_id = chat.id();

            // Enable chat action cooldown right away
            imp.chat_action_in_cooldown.set(true);

            // Send typing action
            let result = tdlib::functions::send_chat_action(
                chat_id,
                self.scope().topic(),
                Some(action),
                client_id,
            )
            .await;
            if result.is_ok() {
                glib::timeout_add_seconds_local_once(
                    5,
                    clone!(
                        #[weak(rename_to = obj)]
                        self,
                        move || {
                            obj.imp().chat_action_in_cooldown.set(false);
                        }
                    ),
                );
            } else {
                imp.chat_action_in_cooldown.set(false);
            }
        }
    }

    pub(crate) fn handle_paste_action(&self) {
        if self.imp().action_bar_stack.visible_child_name().as_deref() != Some("entry") {
            return;
        }
        if let Some(chat) = self.chat() {
            let topic = self.scope().topic();
            let reply_id = self.imp().state.get().replying();
            utils::spawn(clone!(
                #[weak(rename_to = obj)]
                self,
                async move {
                    if let Err(e) = obj.handle_image_clipboard(chat, topic, reply_id).await {
                        log::warn!("Error on pasting an image: {e:?}");
                    }
                }
            ));
        }
    }

    async fn handle_image_clipboard(
        &self,
        chat: model::Chat,
        topic: Option<tdlib::enums::MessageTopic>,
        reply_id: i64,
    ) -> Result<(), anyhow::Error> {
        let Some(parent) = self.root().and_downcast::<gtk::Window>() else {
            return Ok(());
        };
        if let Some(path) = ui::SendMediaWindow::save_clipboard_image(&self.clipboard()).await? {
            if self.chat().as_ref() != Some(&chat)
                || self.scope().topic() != topic
                || !self.is_mapped()
            {
                return Ok(());
            }
            ui::SendMediaWindow::new(&parent, &chat, vec![path], reply_id, topic).present();
        }

        Ok(())
    }

    pub(crate) fn chat(&self) -> Option<model::Chat> {
        self.imp().chat.upgrade()
    }

    pub(crate) fn scope(&self) -> model::ChatHistoryScope {
        self.imp().scope.borrow().clone()
    }

    pub(crate) fn set_scope(&self, scope: model::ChatHistoryScope) {
        let changed = self.scope() != scope;
        let comments = matches!(&scope, model::ChatHistoryScope::Thread(_));
        self.imp().scope.replace(scope);
        self.imp()
            .message_entry
            .set_placeholder_text(Some(&if comments {
                gettext("Comment")
            } else {
                gettext("Message")
            }));
        if changed {
            let topic = match self.scope() {
                model::ChatHistoryScope::Forum(topic) => Some(topic),
                _ => None,
            };
            self.imp()
                .forum_signal_group
                .get()
                .unwrap()
                .set_target(topic.as_ref());
            self.clear_bot_keyboard();
            self.load_bot_keyboard();
            self.update_stack_page();
        }
    }

    pub(crate) fn save_draft(&self) {
        utils::spawn(self.save_message_as_draft());
    }

    fn draft(&self) -> Option<model::BoxedDraftMessage> {
        let chat = self.chat()?;
        match self.scope() {
            model::ChatHistoryScope::Forum(topic) => topic.draft_message(),
            model::ChatHistoryScope::Thread(thread) => thread.draft(),
            model::ChatHistoryScope::DirectMessages(id) => chat
                .direct_messages_topic(id)
                .and_then(|topic| topic.draft_message()),
            model::ChatHistoryScope::Chat => chat.draft_message(),
        }
    }

    pub(crate) fn set_direct_messages_chat(&self, is_direct_messages_chat: bool) {
        self.imp()
            .is_direct_messages_chat
            .set(is_direct_messages_chat);
        self.update_stack_page();
    }

    fn set_chat(&self, chat: Option<&model::Chat>) {
        if self.chat().as_ref() == chat {
            return;
        }

        utils::spawn(self.save_message_as_draft());

        let imp = self.imp();
        imp.saved_composition.take();
        imp.edit_generation
            .set(imp.edit_generation.get().wrapping_add(1));
        imp.message_entry.set_sensitive(true);
        imp.chat.set(chat);
        self.clear_bot_keyboard();
        *imp.keyboard_visibility.borrow_mut() = Default::default();
        imp.start_sent.set(false);
        let mut bindings = imp.bindings.borrow_mut();
        while let Some(binding) = bindings.pop() {
            binding.unwatch();
        }

        if let Some(chat) = chat {
            let draft_message = self.draft();

            if let Some(draft_message) = draft_message {
                self.load_draft_message(draft_message);
            } else {
                self.reset();
            }

            imp.chat_action_in_cooldown.set(false);

            // Handle restriction_label caption
            let restriction_label_binding = expressions::restriction_expression(chat).bind(
                &*imp.restriction_label,
                "label",
                Some(chat),
            );

            bindings.push(restriction_label_binding);
        }

        self.update_stack_page();
        self.update_signal_groups();
        self.load_bot_keyboard();

        self.notify("chat");
        self.update_send_enabled();
        self.focus_entry();
    }

    pub(crate) fn reply_to_message_id(&self, id: MessageId) {
        let Some(message) = self
            .chat()
            .and_then(|chat| chat.message(chat.resolve_message_id(id)))
            .filter(model::Message::can_reply)
        else {
            return;
        };
        let id = message.id();
        self.set_state(ChatActionBarState::Replying(id));
        utils::ancestor::<_, ui::ChatHistory>(self).focus_entry();
    }

    pub(crate) fn edit_message_id(&self, id: MessageId) {
        self.set_state(ChatActionBarState::Editing(id));
        utils::ancestor::<_, ui::ChatHistory>(self).focus_entry();
    }

    fn update_stack_page(&self) {
        if let Some(chat) = self.chat() {
            let imp = self.imp();

            if let model::ChatHistoryScope::Forum(topic) = self.scope() {
                if let model::ChatType::Supergroup(group) = chat.chat_type() {
                    if matches!(group.status().0, tdlib::enums::ChatMemberStatus::Left) {
                        imp.join_button.set_label(&if group.join_by_request() {
                            gettext("Request to Join")
                        } else {
                            gettext("Join")
                        });
                        imp.action_bar_stack.set_visible_child_name("join");
                    } else if !topic.can_send() {
                        imp.restriction_label.set_label(&if topic.is_closed() {
                            gettext("This topic is closed.")
                        } else {
                            gettext("You cannot send messages in this topic.")
                        });
                        imp.action_bar_stack.set_visible_child_name("restricted");
                    } else {
                        imp.action_bar_stack.set_visible_child_name("entry");
                    }
                    self.update_send_enabled();
                    return;
                }
            }

            if matches!(self.scope(), model::ChatHistoryScope::Thread(_)) {
                if let model::ChatType::Supergroup(group) = chat.chat_type() {
                    let (page, request) = match group.status().0 {
                        tdlib::enums::ChatMemberStatus::Left if group.join_to_send_messages() => {
                            ("join", group.join_by_request())
                        }
                        tdlib::enums::ChatMemberStatus::Banned(_) => ("restricted", false),
                        tdlib::enums::ChatMemberStatus::Restricted(status)
                            if !status.permissions.can_send_basic_messages
                                || !chat.permissions().0.can_send_basic_messages =>
                        {
                            ("restricted", false)
                        }
                        tdlib::enums::ChatMemberStatus::Restricted(status)
                            if !status.is_member && group.join_to_send_messages() =>
                        {
                            ("join", group.join_by_request())
                        }
                        tdlib::enums::ChatMemberStatus::Creator(_)
                        | tdlib::enums::ChatMemberStatus::Administrator(_) => ("entry", false),
                        _ if !chat.permissions().0.can_send_basic_messages => ("restricted", false),
                        _ => ("entry", false),
                    };
                    imp.join_button.set_label(&if request {
                        gettext("Request to Join")
                    } else {
                        gettext("Join")
                    });
                    if page == "restricted" && imp.restriction_label.label().is_empty() {
                        imp.restriction_label
                            .set_label(&gettext("You cannot comment in this discussion."));
                    }
                    imp.action_bar_stack.set_visible_child_name(page);
                    self.update_send_enabled();
                    return;
                }
            }

            if imp.is_direct_messages_chat.get() {
                imp.action_bar_stack.set_visible_child_name("entry");
                self.update_send_enabled();
                return;
            }

            match chat.chat_type() {
                model::ChatType::Private(user) => {
                    let is_deleted = matches!(user.user_type().0, tdlib::enums::UserType::Deleted);
                    let is_blocked = chat.is_blocked();
                    if is_deleted {
                        // TODO: Add delete chat button
                        imp.action_bar_stack.set_visible_child_name("entry");
                    } else if is_blocked {
                        imp.action_bar_stack.set_visible_child_name("unblock");
                    } else if super::bot_keyboard::needs_start(
                        matches!(user.user_type().0, tdlib::enums::UserType::Bot(_)),
                        chat.last_message().is_none() && !imp.start_sent.get(),
                        is_blocked,
                        matches!(self.scope(), model::ChatHistoryScope::Chat),
                    ) {
                        imp.action_bar_stack.set_visible_child_name("start");
                    } else {
                        imp.action_bar_stack.set_visible_child_name("entry");
                    }
                }
                model::ChatType::Secret(secret) => {
                    let is_closed = matches!(secret.state(), model::SecretChatState::Closed);
                    let is_blocked = chat.is_blocked();
                    if is_closed {
                        // TODO: Add delete chat button
                        imp.action_bar_stack.set_visible_child_name("entry");
                    } else if is_blocked {
                        imp.action_bar_stack.set_visible_child_name("unblock");
                    } else {
                        imp.action_bar_stack.set_visible_child_name("entry");
                    }
                }
                model::ChatType::Supergroup(data) if data.is_channel() => match data.status().0 {
                    tdlib::enums::ChatMemberStatus::Creator(_)
                    | tdlib::enums::ChatMemberStatus::Administrator(_) => {
                        imp.action_bar_stack.set_visible_child_name("entry");
                    }
                    tdlib::enums::ChatMemberStatus::Left => {
                        imp.action_bar_stack.set_visible_child_name("join");
                    }
                    _ => {
                        imp.action_bar_stack.set_visible_child_name("mute");

                        if self.is_chat_muted() {
                            imp.mute_button.set_label(&gettext("Unmute"));
                        } else {
                            imp.mute_button.set_label(&gettext("Mute"));
                        }
                    }
                },
                model::ChatType::Supergroup(data) => match data.status().0 {
                    tdlib::enums::ChatMemberStatus::Restricted(data)
                        if !data.permissions.can_send_basic_messages =>
                    {
                        imp.action_bar_stack.set_visible_child_name("restricted");
                    }
                    tdlib::enums::ChatMemberStatus::Left => {
                        imp.action_bar_stack.set_visible_child_name("join");
                    }
                    _ => {
                        imp.action_bar_stack.set_visible_child_name("entry");
                    }
                },
                model::ChatType::BasicGroup(data) => match data.status().0 {
                    tdlib::enums::ChatMemberStatus::Restricted(_) => {
                        imp.action_bar_stack.set_visible_child_name("restricted");
                    }
                    tdlib::enums::ChatMemberStatus::Left => {
                        imp.action_bar_stack.set_visible_child_name("join");
                    }
                    _ => {
                        imp.action_bar_stack.set_visible_child_name("entry");
                    }
                },
            }
        } else {
            self.imp()
                .action_bar_stack
                .set_visible_child_name("restricted");
        }
        self.update_send_enabled();
    }

    fn update_signal_groups(&self) {
        let imp = self.imp();

        let chat = self.chat();
        imp.chat_signal_group
            .get()
            .unwrap()
            .set_target(chat.as_ref());

        let user = chat.as_ref().and_then(|chat| chat.chat_type().user());
        imp.user_signal_group
            .get()
            .unwrap()
            .set_target(user.as_ref());

        let basic_group = chat
            .as_ref()
            .and_then(|c| c.chat_type().basic_group().cloned());
        imp.basic_group_signal_group
            .get()
            .unwrap()
            .set_target(basic_group.as_ref());

        let supergroup = chat.and_then(|c| c.chat_type().supergroup().cloned());
        imp.supergroup_signal_group
            .get()
            .unwrap()
            .set_target(supergroup.as_ref());
    }
}
