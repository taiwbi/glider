use std::cell::Cell;
use std::cell::RefCell;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::gettext;
use glib::clone;
use gtk::glib;
use gtk::CompositeTemplate;

use crate::model;
use crate::ui;
use crate::utils;

mod imp {
    use super::*;

    #[derive(Debug, Default, CompositeTemplate)]
    #[template(
        resource = "/app/drey/paper-plane/ui/session/content/message_row/inline_keyboard.ui"
    )]
    pub(crate) struct InlineKeyboard {
        pub(super) item: RefCell<Option<glib::Object>>,
        pub(super) handlers: RefCell<Vec<(glib::Object, glib::SignalHandlerId)>>,
        pub(super) generation: Cell<u64>,
        #[template_child]
        pub(super) rows: TemplateChild<gtk::Box>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for InlineKeyboard {
        const NAME: &'static str = "PaplInlineKeyboard";
        type Type = super::InlineKeyboard;
        type ParentType = adw::Bin;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for InlineKeyboard {
        fn dispose(&self) {
            self.obj().disconnect_item();
        }
    }

    impl WidgetImpl for InlineKeyboard {
        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            if orientation == gtk::Orientation::Horizontal {
                let (minimum, natural, min_baseline, nat_baseline) =
                    self.parent_measure(orientation, for_size);
                (
                    minimum.min(400),
                    natural.min(400),
                    min_baseline,
                    nat_baseline,
                )
            } else {
                self.parent_measure(orientation, for_size.min(400))
            }
        }
    }

    impl BinImpl for InlineKeyboard {}
}

glib::wrapper! {
    pub(crate) struct InlineKeyboard(ObjectSubclass<imp::InlineKeyboard>)
        @extends gtk::Widget, adw::Bin,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl InlineKeyboard {
    pub(crate) fn set_item(&self, item: &glib::Object) {
        if self.imp().item.borrow().as_ref() == Some(item) {
            return;
        }
        self.disconnect_item();
        self.imp().item.replace(Some(item.clone()));
        self.bind_item();
    }

    fn disconnect_item(&self) {
        for (object, handler) in self.imp().handlers.take() {
            object.disconnect(handler);
        }
        self.imp().item.take();
        self.imp()
            .generation
            .set(self.imp().generation.get().wrapping_add(1));
    }

    fn messages(&self) -> Vec<model::Message> {
        match self.imp().item.borrow().as_ref() {
            Some(item) => {
                if let Some(message) = item.downcast_ref::<model::Message>() {
                    vec![message.clone()]
                } else if let Some(group) = item.downcast_ref::<model::MediaGroup>() {
                    group.messages()
                } else {
                    Vec::new()
                }
            }
            None => Vec::new(),
        }
    }

    fn bind_item(&self) {
        if let Some(group) = self
            .imp()
            .item
            .borrow()
            .as_ref()
            .and_then(|item| item.downcast_ref::<model::MediaGroup>())
        {
            let handler = group.connect_local(
                "messages-changed",
                false,
                clone!(
                    #[weak(rename_to = obj)]
                    self,
                    #[upgrade_or]
                    None,
                    move |_| {
                        let item = obj.imp().item.borrow().clone();
                        obj.disconnect_item();
                        if let Some(item) = item {
                            obj.set_item(&item);
                        }
                        None
                    }
                ),
            );
            self.imp()
                .handlers
                .borrow_mut()
                .push((group.clone().upcast(), handler));
        }
        for message in self.messages() {
            let handler = message.connect_notify_local(
                None,
                clone!(
                    #[weak(rename_to = obj)]
                    self,
                    move |_, pspec| {
                        if matches!(pspec.name(), "id" | "reply-markup") {
                            obj.refresh();
                        }
                    }
                ),
            );
            self.imp()
                .handlers
                .borrow_mut()
                .push((message.upcast(), handler));
        }
        self.refresh();
    }

    fn refresh(&self) {
        let imp = self.imp();
        let generation = imp.generation.get().wrapping_add(1);
        imp.generation.set(generation);
        while let Some(child) = imp.rows.first_child() {
            imp.rows.remove(&child);
        }
        for message in self.messages() {
            let Some(model::BoxedReplyMarkup(tdlib::enums::ReplyMarkup::InlineKeyboard(markup))) =
                message.reply_markup()
            else {
                continue;
            };
            for buttons in markup.rows {
                if buttons.is_empty() {
                    continue;
                }
                let row = gtk::Box::builder().spacing(4).homogeneous(true).build();
                for data in buttons {
                    let button = super::super::bot_keyboard::button(&data.text);
                    button.connect_clicked(clone!(
                        #[weak(rename_to = obj)]
                        self,
                        #[strong]
                        message,
                        move |button| {
                            let data = data.clone();
                            utils::spawn(clone!(
                                #[weak]
                                obj,
                                #[weak]
                                button,
                                #[strong]
                                message,
                                async move {
                                    obj.activate_button(&message, &button, data.r#type, generation)
                                        .await;
                                }
                            ));
                        }
                    ));
                    row.append(&button);
                }
                imp.rows.append(&row);
            }
        }
        self.set_visible(imp.rows.first_child().is_some());
    }

    async fn activate_button(
        &self,
        message: &model::Message,
        button: &gtk::Button,
        kind: tdlib::enums::InlineKeyboardButtonType,
        generation: u64,
    ) {
        if self.imp().generation.get() != generation || !button.is_sensitive() {
            return;
        }
        match kind {
            tdlib::enums::InlineKeyboardButtonType::Url(data) => {
                ui::links::open_link(self, &data.url);
            }
            tdlib::enums::InlineKeyboardButtonType::Callback(data) => {
                button.set_sensitive(false);
                let chat = message.chat_();
                let result = tdlib::functions::get_callback_query_answer(
                    chat.id(),
                    message.id(),
                    tdlib::enums::CallbackQueryPayload::Data(
                        tdlib::types::CallbackQueryPayloadData { data: data.data },
                    ),
                    chat.session_().client_().id(),
                )
                .await;
                if self.imp().generation.get() != generation {
                    return;
                }
                button.set_sensitive(true);
                if self.root().is_none() {
                    return;
                }
                match result {
                    Ok(tdlib::enums::CallbackQueryAnswer::CallbackQueryAnswer(answer)) => {
                        if !answer.text.is_empty() {
                            if answer.show_alert {
                                let dialog = adw::AlertDialog::builder().body(&answer.text).build();
                                dialog.add_response("ok", &gettext("OK"));
                                dialog.set_close_response("ok");
                                dialog.present(Some(self));
                            } else {
                                super::super::bot_keyboard::notice(self, answer.text);
                            }
                        }
                        if !answer.url.is_empty() {
                            ui::links::open_link(self, &answer.url);
                        }
                    }
                    Err(error) => super::super::bot_keyboard::notice(self, error.message),
                }
            }
            _ => super::super::bot_keyboard::unsupported(self),
        }
    }
}
