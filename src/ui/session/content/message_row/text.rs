use std::cell::RefCell;
use std::sync::OnceLock;

use gettextrs::gettext;
use glib::closure;
use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::CompositeTemplate;

use crate::model;
use crate::ui;
use crate::ui::MessageBaseExt;

mod imp {
    use super::*;

    #[derive(Debug, Default, CompositeTemplate)]
    #[template(resource = "/app/drey/paper-plane/ui/session/content/message_row/text.ui")]
    pub(crate) struct MessageText {
        pub(super) bindings: RefCell<Vec<gtk::ExpressionWatch>>,
        pub(super) content_handler: RefCell<Option<(model::Message, glib::SignalHandlerId)>>,
        pub(super) message: glib::WeakRef<glib::Object>,
        #[template_child]
        pub(super) message_bubble: TemplateChild<ui::MessageBubble>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for MessageText {
        const NAME: &'static str = "PaplMessageText";
        type Type = super::MessageText;
        type ParentType = ui::MessageBase;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for MessageText {
        fn properties() -> &'static [glib::ParamSpec] {
            static PROPERTIES: OnceLock<Vec<glib::ParamSpec>> = OnceLock::new();
            PROPERTIES.get_or_init(|| {
                vec![glib::ParamSpecObject::builder::<glib::Object>("message")
                    .explicit_notify()
                    .build()]
            })
        }

        fn set_property(&self, _id: usize, value: &glib::Value, pspec: &glib::ParamSpec) {
            let obj = self.obj();

            match pspec.name() {
                "message" => obj.set_message(value.get().unwrap()),
                _ => unimplemented!(),
            }
        }

        fn property(&self, _id: usize, pspec: &glib::ParamSpec) -> glib::Value {
            match pspec.name() {
                "message" => self.message.upgrade().to_value(),
                _ => unimplemented!(),
            }
        }

        fn dispose(&self) {
            for binding in self.bindings.borrow_mut().drain(..) {
                binding.unwatch();
            }
            if let Some((message, handler)) = self.content_handler.take() {
                message.disconnect(handler);
            }
        }
    }

    impl WidgetImpl for MessageText {}
    impl ui::MessageBaseImpl for MessageText {}
}

glib::wrapper! {
    pub(crate) struct MessageText(ObjectSubclass<imp::MessageText>)
        @extends gtk::Widget, ui::MessageBase,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl ui::MessageBaseExt for MessageText {
    type Message = glib::Object;

    fn set_message(&self, message: &Self::Message) {
        let imp = self.imp();

        if imp.message.upgrade().as_ref() == Some(message) {
            return;
        }

        let mut bindings = imp.bindings.borrow_mut();

        while let Some(binding) = bindings.pop() {
            binding.unwatch();
        }
        drop(bindings);
        if let Some((old_message, handler)) = imp.content_handler.take() {
            old_message.disconnect(handler);
        }

        if let Some(message) = message.downcast_ref::<model::Message>() {
            imp.message_bubble.update_from_message(message, false);
            self.update_bubble_content(message);

            let handler = message.connect_notify_local(
                Some("content"),
                glib::clone!(
                    #[weak(rename_to = obj)]
                    self,
                    move |message, _| obj.update_bubble_content(message)
                ),
            );
            imp.content_handler
                .replace(Some((message.clone(), handler)));
        } else if let Some(sponsored_message) = message.downcast_ref::<model::SponsoredMessage>() {
            imp.message_bubble
                .update_from_sponsored_message(sponsored_message);

            // Set content label expression
            let text_binding = model::SponsoredMessage::this_expression("content")
                .chain_closure::<model::BoxedFormattedText>(closure!(
                    |_: model::SponsoredMessage, content: model::BoxedMessageContent| {
                        format_message_content_text(content.0)
                    }
                ))
                .bind(
                    &*imp.message_bubble,
                    "formatted-text",
                    Some(sponsored_message),
                );
            imp.bindings.borrow_mut().push(text_binding);
        } else {
            unreachable!("Unexpected message type: {:?}", message);
        }

        imp.message.set(Some(message));
        self.notify("message");
    }
}

impl MessageText {
    fn update_bubble_content(&self, message: &model::Message) {
        let imp = self.imp();
        match message.content().0 {
            tdlib::enums::MessageContent::MessageRichMessage(content) => {
                let session = message.chat_().session_();
                imp.message_bubble.set_rich_message(
                    content.message,
                    Some(&session),
                    Some(message),
                    message.chat_().id(),
                    message.id(),
                );
            }
            content => {
                imp.message_bubble
                    .set_formatted_text(format_message_content_text(content).0);
            }
        }
    }
}

fn format_message_content_text(content: tdlib::enums::MessageContent) -> model::BoxedFormattedText {
    use tdlib::enums::MessageContent::*;

    match content {
        MessageText(content) => model::BoxedFormattedText(content.text),
        MessageChecklist(content) => model::BoxedFormattedText(format_checklist(content.list)),
        MessagePoll(content) => model::BoxedFormattedText(format_poll(content.poll)),
        MessagePaidMedia(content) if !content.caption.text.is_empty() => {
            model::BoxedFormattedText(content.caption)
        }
        MessageGame(content) => {
            let mut text = formatted_heading(content.game.title);
            append_formatted(&mut text, "\n", content.game.text);
            if !content.game.description.is_empty() {
                append_plain(&mut text, &format!("\n{}", content.game.description));
            }
            model::BoxedFormattedText(text)
        }
        MessageInvoice(content) => {
            let mut text = formatted_heading(content.product_info.title);
            append_formatted(&mut text, "\n", content.product_info.description);
            model::BoxedFormattedText(text)
        }
        MessageChecklistTasksAdded(content) => {
            let mut text = formatted_heading(gettext("Checklist tasks added"));
            for task in content.tasks {
                append_plain(&mut text, "\n☐ ");
                append_formatted(&mut text, "", task.text);
            }
            model::BoxedFormattedText(text)
        }
        MessageChecklistTasksDone(_) => {
            model::BoxedFormattedText(formatted_italic(gettext("Checklist updated")))
        }
        unsupported => {
            log::warn!("No message renderer for {unsupported:?}");
            model::BoxedFormattedText(formatted_italic(gettext("This message is unsupported")))
        }
    }
}

fn format_checklist(list: tdlib::types::Checklist) -> tdlib::types::FormattedText {
    let mut output = list.title;
    add_entity_covering_all(&mut output, tdlib::enums::TextEntityType::Bold);

    for task in list.tasks {
        append_plain(
            &mut output,
            if task.completed_by.is_some() {
                "\n☑ "
            } else {
                "\n☐ "
            },
        );
        let task_start = utf16_len(&output.text);
        let task_length = utf16_len(&task.text.text);
        append_formatted(&mut output, "", task.text);
        if task.completed_by.is_some() && task_length > 0 {
            output.entities.push(tdlib::types::TextEntity {
                offset: task_start,
                length: task_length,
                r#type: tdlib::enums::TextEntityType::Strikethrough,
            });
        }
    }

    output
}

fn format_poll(poll: tdlib::types::Poll) -> tdlib::types::FormattedText {
    let mut output = poll.question;
    add_entity_covering_all(&mut output, tdlib::enums::TextEntityType::Bold);

    for option in poll.options {
        append_plain(&mut output, if option.is_chosen { "\n◉ " } else { "\n○ " });
        append_formatted(&mut output, "", option.text);
        if option.vote_percentage > 0 {
            append_plain(&mut output, &format!("  {}%", option.vote_percentage));
        }
    }

    output
}

fn formatted_heading(text: String) -> tdlib::types::FormattedText {
    let mut output = tdlib::types::FormattedText {
        text,
        entities: Vec::new(),
    };
    add_entity_covering_all(&mut output, tdlib::enums::TextEntityType::Bold);
    output
}

fn formatted_italic(text: String) -> tdlib::types::FormattedText {
    let length = utf16_len(&text);
    tdlib::types::FormattedText {
        text,
        entities: (length > 0)
            .then(|| tdlib::types::TextEntity {
                offset: 0,
                length,
                r#type: tdlib::enums::TextEntityType::Italic,
            })
            .into_iter()
            .collect(),
    }
}

fn add_entity_covering_all(
    text: &mut tdlib::types::FormattedText,
    entity_type: tdlib::enums::TextEntityType,
) {
    let length = utf16_len(&text.text);
    if length > 0 {
        text.entities.push(tdlib::types::TextEntity {
            offset: 0,
            length,
            r#type: entity_type,
        });
    }
}

fn append_formatted(
    output: &mut tdlib::types::FormattedText,
    separator: &str,
    mut next: tdlib::types::FormattedText,
) {
    append_plain(output, separator);
    let offset = utf16_len(&output.text);
    for entity in &mut next.entities {
        entity.offset += offset;
    }
    output.text.push_str(&next.text);
    output.entities.extend(next.entities);
}

fn append_plain(output: &mut tdlib::types::FormattedText, text: &str) {
    output.text.push_str(text);
}

fn utf16_len(text: &str) -> i32 {
    text.encode_utf16().count() as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appending_formatted_text_adjusts_utf16_offsets() {
        let mut output = formatted_heading("😀".into());
        append_formatted(
            &mut output,
            "\n",
            tdlib::types::FormattedText {
                text: "item".into(),
                entities: vec![tdlib::types::TextEntity {
                    offset: 0,
                    length: 4,
                    r#type: tdlib::enums::TextEntityType::Italic,
                }],
            },
        );

        assert_eq!(output.text, "😀\nitem");
        assert_eq!(output.entities[1].offset, 3);
    }
}
