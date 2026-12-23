use super::super::bot_keyboard;
use super::*;

impl ChatActionBar {
    pub(super) fn clear_bot_keyboard(&self) {
        let imp = self.imp();
        imp.keyboard_generation
            .set(imp.keyboard_generation.get().wrapping_add(1));
        if let Some(message) = imp.keyboard_message.take() {
            if let Some(handler) = imp.keyboard_handler.take() {
                message.disconnect(handler);
            }
        }
        imp.keyboard_failed.set(false);
    }

    pub(super) fn load_bot_keyboard(&self) {
        self.clear_bot_keyboard();
        let imp = self.imp();
        let chat = self.chat();
        let message_id = chat
            .as_ref()
            .map_or(0, |chat| chat.reply_markup_message_id());
        imp.keyboard_visibility.borrow_mut().select(message_id);
        self.rebuild_bot_keyboard();
        let Some(chat) = chat.filter(|_| message_id != 0) else {
            return;
        };
        let scope = self.scope();
        let generation = imp.keyboard_generation.get();
        utils::spawn(clone!(
            #[weak(rename_to = obj)]
            self,
            async move {
                let result = chat.fetch_message(message_id).await;
                if obj.imp().keyboard_generation.get() != generation
                    || obj.chat().as_ref() != Some(&chat)
                    || obj.scope() != scope
                    || chat.reply_markup_message_id() != message_id
                {
                    return;
                }
                let imp = obj.imp();
                match result {
                    Ok(message) => {
                        let handler = message.connect_reply_markup_notify(clone!(
                            #[weak]
                            obj,
                            move |_| {
                                let imp = obj.imp();
                                imp.keyboard_generation
                                    .set(imp.keyboard_generation.get().wrapping_add(1));
                                obj.rebuild_bot_keyboard();
                            }
                        ));
                        imp.keyboard_handler.replace(Some(handler));
                        imp.keyboard_message.replace(Some(message));
                    }
                    Err(error) => {
                        log::warn!("Failed to load bot keyboard: {error:?}");
                        imp.keyboard_failed.set(true);
                    }
                }
                obj.rebuild_bot_keyboard();
            }
        ));
    }

    fn reply_keyboard(&self) -> Option<(model::Message, tdlib::types::ReplyMarkupShowKeyboard)> {
        let message = self.imp().keyboard_message.borrow().clone()?;
        if !bot_keyboard::applicable_topic(
            &self.scope().topic(),
            &message.topic_id().map(|topic| topic.0),
        ) {
            return None;
        }
        match message.reply_markup()?.0 {
            tdlib::enums::ReplyMarkup::ShowKeyboard(markup) => Some((message, markup)),
            _ => None,
        }
    }

    fn rebuild_bot_keyboard(&self) {
        let imp = self.imp();
        while let Some(child) = imp.keyboard_rows.first_child() {
            imp.keyboard_rows.remove(&child);
        }
        if imp.keyboard_failed.get() {
            let label = gtk::Label::new(Some(&gettext("Failed to load bot keyboard.")));
            label.set_wrap(true);
            imp.keyboard_rows.append(&label);
            let retry = gtk::Button::with_label(&gettext("Try again"));
            retry.connect_clicked(clone!(
                #[weak(rename_to = obj)]
                self,
                move |_| obj.load_bot_keyboard()
            ));
            imp.keyboard_rows.append(&retry);
        } else if let Some((_, markup)) = self.reply_keyboard() {
            for buttons in markup.rows {
                if buttons.is_empty() {
                    continue;
                }
                let row = gtk::Box::builder().spacing(4).homogeneous(true).build();
                for data in buttons {
                    let button = bot_keyboard::button(&data.text);
                    let generation = imp.keyboard_generation.get();
                    button.connect_clicked(clone!(
                        #[weak(rename_to = obj)]
                        self,
                        move |_| {
                            let data = data.clone();
                            utils::spawn(clone!(
                                #[weak]
                                obj,
                                async move {
                                    obj.send_keyboard_button(data, generation).await;
                                }
                            ));
                        }
                    ));
                    row.append(&button);
                }
                imp.keyboard_rows.append(&row);
            }
        }
        self.update_bot_controls();
    }

    pub(super) fn update_bot_controls(&self) {
        let imp = self.imp();
        let composing = imp.action_bar_stack.visible_child_name().as_deref() == Some("entry")
            && !matches!(imp.state.get(), ChatActionBarState::Editing(_));
        let keyboard = self.reply_keyboard();
        let available = composing
            && !imp.keyboard_visibility.borrow().dismissed
            && (imp.keyboard_failed.get()
                || keyboard
                    .as_ref()
                    .is_some_and(|(_, markup)| markup.rows.iter().any(|row| !row.is_empty())));
        let expanded = available && imp.keyboard_visibility.borrow().expanded;
        imp.top_bar_revealer.set_reveal_child(
            imp.action_bar_stack.visible_child_name().as_deref() == Some("entry")
                && !matches!(imp.state.get(), ChatActionBarState::Composing),
        );
        imp.keyboard_toggle.set_visible(available);
        imp.keyboard_toggle.set_active(expanded);
        imp.keyboard_rows.set_sensitive(!imp.sending.get());
        imp.keyboard_revealer.set_reveal_child(expanded);
        self.action_set_enabled("chat-action-bar.toggle-keyboard", available);
        self.action_set_enabled(
            "chat-action-bar.start-bot",
            imp.action_bar_stack.visible_child_name().as_deref() == Some("start")
                && !imp.starting_bot.get()
                && !imp.sending.get(),
        );
        let placeholder = keyboard
            .as_ref()
            .filter(|_| expanded)
            .map(|(_, markup)| markup.input_field_placeholder.as_str())
            .filter(|text| !text.is_empty());
        let default_placeholder = if matches!(self.scope(), model::ChatHistoryScope::Thread(_)) {
            gettext("Comment")
        } else {
            gettext("Message")
        };
        imp.message_entry
            .set_placeholder_text(Some(placeholder.unwrap_or(&default_placeholder)));
    }

    pub(super) fn toggle_keyboard(&self) {
        self.imp().keyboard_visibility.borrow_mut().toggle();
        self.update_bot_controls();
    }

    async fn send_keyboard_button(&self, button: tdlib::types::KeyboardButton, generation: u64) {
        let imp = self.imp();
        if imp.keyboard_generation.get() != generation
            || imp.action_bar_stack.visible_child_name().as_deref() != Some("entry")
            || matches!(imp.state.get(), ChatActionBarState::Editing(_))
            || imp.keyboard_visibility.borrow().dismissed
            || !imp.keyboard_visibility.borrow().expanded
        {
            return;
        }
        if !matches!(button.r#type, tdlib::enums::KeyboardButtonType::Text) {
            bot_keyboard::unsupported(self);
            return;
        }
        let Some((source, markup)) = self.reply_keyboard() else {
            return;
        };
        let Some(chat) = self.chat() else { return };
        if imp.sending.replace(true) {
            return;
        }
        let scope = self.scope();
        let client_id = chat.session_().client_().id();
        let mut reply_id = imp.state.get().replying();
        if reply_id == 0
            && matches!(
                chat.chat_type(),
                model::ChatType::BasicGroup(_) | model::ChatType::Supergroup(_)
            )
        {
            reply_id = source.id();
        }
        let reply_to = (reply_id != 0).then(|| {
            tdlib::enums::InputMessageReplyTo::Message(tdlib::types::InputMessageReplyToMessage {
                message_id: reply_id,
                quote: None,
                checklist_task_id: 0,
                poll_option_id: String::new(),
            })
        });
        self.update_send_enabled();
        let result = tdlib::functions::send_message(
            chat.id(),
            scope.topic(),
            reply_to,
            None,
            tdlib::enums::InputMessageContent::InputMessageText(tdlib::types::InputMessageText {
                text: tdlib::types::FormattedText {
                    text: button.text,
                    entities: Vec::new(),
                },
                link_preview_options: None,
                clear_draft: false,
            }),
            client_id,
        )
        .await;
        imp.sending.set(false);
        let current = self.chat().as_ref() == Some(&chat)
            && self.scope() == scope
            && imp.keyboard_generation.get() == generation;
        match result {
            Ok(_) => {
                if markup.one_time
                    && chat.reply_markup_message_id() == source.id()
                    && source.reply_markup()
                        == Some(model::BoxedReplyMarkup(
                            tdlib::enums::ReplyMarkup::ShowKeyboard(markup),
                        ))
                {
                    if current {
                        imp.keyboard_visibility.borrow_mut().dismiss();
                        self.update_bot_controls();
                    }
                    if let Err(error) = tdlib::functions::delete_chat_reply_markup(
                        chat.id(),
                        source.id(),
                        client_id,
                    )
                    .await
                    {
                        log::warn!("Failed to dismiss one-time bot keyboard: {error:?}");
                        if current && imp.keyboard_generation.get() == generation {
                            utils::show_toast(self, gettext("Failed to dismiss bot keyboard."));
                        }
                    }
                }
            }
            Err(error) => {
                if current {
                    utils::show_toast(self, error.message);
                }
            }
        }
        self.update_send_enabled();
    }

    pub(super) async fn start_bot(&self) {
        let imp = self.imp();
        if imp.action_bar_stack.visible_child_name().as_deref() != Some("start")
            || imp.sending.get()
            || imp.starting_bot.replace(true)
        {
            return;
        }
        let Some(chat) = self.chat() else {
            imp.starting_bot.set(false);
            return;
        };
        let model::ChatType::Private(user) = chat.chat_type() else {
            imp.starting_bot.set(false);
            return;
        };
        let generation = imp.edit_generation.get();
        self.update_send_enabled();
        let result = tdlib::functions::send_bot_start_message(
            user.id(),
            chat.id(),
            String::new(),
            chat.session_().client_().id(),
        )
        .await;
        imp.starting_bot.set(false);
        if self.chat().as_ref() == Some(&chat)
            && matches!(self.scope(), model::ChatHistoryScope::Chat)
            && imp.edit_generation.get() == generation
        {
            match result {
                Ok(_) => {
                    imp.start_sent.set(chat.last_message().is_none());
                    self.update_stack_page();
                    self.focus_entry();
                }
                Err(error) => utils::show_toast(self, error.message),
            }
        }
        self.update_send_enabled();
    }
}
