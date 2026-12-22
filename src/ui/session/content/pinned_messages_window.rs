use std::cell::OnceCell;
use std::cell::RefCell;

use adw::prelude::*;
use adw::subclass::prelude::*;
use glib::clone;
use gtk::gio;
use gtk::glib;
use gtk::CompositeTemplate;

use crate::expressions;
use crate::model;
use crate::strings;
use crate::ui;
use crate::utils;

mod imp {
    use super::*;

    #[derive(Debug, Default, CompositeTemplate)]
    #[template(resource = "/app/drey/paper-plane/ui/session/content/pinned_messages_window.ui")]
    pub(crate) struct PinnedMessagesWindow {
        pub(super) chat: OnceCell<model::Chat>,
        pub(super) chat_history: glib::WeakRef<ui::ChatHistory>,
        pub(super) list_store: RefCell<Option<gio::ListStore>>,
        pub(super) topic: RefCell<Option<tdlib::enums::MessageTopic>>,

        #[template_child]
        pub(super) list_view: TemplateChild<gtk::ListView>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for PinnedMessagesWindow {
        const NAME: &'static str = "PaplPinnedMessagesWindow";
        type Type = super::PinnedMessagesWindow;
        type ParentType = adw::Window;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();

            klass.install_action(
                "pinned-window.unpin",
                Some(glib::VariantTy::INT64),
                move |widget, _, variant| {
                    let message_id = variant.and_then(|v| v.get::<i64>()).unwrap();
                    widget.unpin_message(message_id);
                },
            );
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for PinnedMessagesWindow {
        fn constructed(&self) {
            self.parent_constructed();
        }
    }

    impl WidgetImpl for PinnedMessagesWindow {}
    impl WindowImpl for PinnedMessagesWindow {}
    impl AdwWindowImpl for PinnedMessagesWindow {}
}

glib::wrapper! {
    pub(crate) struct PinnedMessagesWindow(ObjectSubclass<imp::PinnedMessagesWindow>)
        @extends gtk::Widget, gtk::Window, adw::Window,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::Native, gtk::Root, gtk::ShortcutManager, gio::ActionGroup, gio::ActionMap;
}

impl PinnedMessagesWindow {
    pub(crate) fn new(
        parent: &impl IsA<gtk::Window>,
        chat: &model::Chat,
        chat_history: &ui::ChatHistory,
    ) -> Self {
        let obj: Self = glib::Object::new();
        obj.set_transient_for(Some(parent));
        obj.imp().chat.set(chat.clone()).unwrap();
        obj.imp().chat_history.set(Some(chat_history));
        obj.imp()
            .topic
            .replace(chat_history.forum_topic().map(|topic| topic.topic()));
        obj.setup();
        obj
    }

    fn chat(&self) -> model::Chat {
        self.imp().chat.get().unwrap().clone()
    }

    fn setup(&self) {
        let imp = self.imp();
        let chat = self.chat();

        imp.list_view.connect_activate(clone!(
            #[weak(rename_to = obj)]
            self,
            move |list_view, position| {
                let model = list_view.model().unwrap();
                if let Some(item) = model.item(position).and_downcast::<model::Message>() {
                    if let Some(chat_history) = obj.imp().chat_history.upgrade() {
                        utils::ancestor::<_, ui::Session>(&chat_history)
                            .show_message(item.chat_().id(), item.id());
                    }
                    obj.close();
                }
            }
        ));

        let factory = gtk::SignalListItemFactory::new();
        factory.connect_setup(|_, list_item| {
            let box_ = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(12)
                .margin_start(12)
                .margin_end(12)
                .margin_top(8)
                .margin_bottom(8)
                .build();

            let avatar = ui::Avatar::new();
            avatar.set_size(32);
            box_.append(&avatar);

            let vbox = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .hexpand(true)
                .valign(gtk::Align::Center)
                .build();

            let name_label = gtk::Label::builder()
                .halign(gtk::Align::Start)
                .css_classes(vec!["bold".to_string(), "caption".to_string()])
                .build();
            vbox.append(&name_label);

            let text_label = gtk::Label::builder()
                .halign(gtk::Align::Start)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .css_classes(vec!["caption".to_string(), "dim-label".to_string()])
                .build();
            vbox.append(&text_label);

            box_.append(&vbox);

            let unpin_btn = gtk::Button::builder()
                .icon_name("window-close-symbolic")
                .valign(gtk::Align::Center)
                .css_classes(vec!["flat".to_string()])
                .build();
            box_.append(&unpin_btn);

            list_item
                .downcast_ref::<gtk::ListItem>()
                .unwrap()
                .set_child(Some(&box_));
        });

        factory.connect_bind(clone!(
            #[weak]
            chat,
            move |_, list_item| {
                let list_item = list_item.downcast_ref::<gtk::ListItem>().unwrap();
                let message = list_item.item().and_downcast::<model::Message>().unwrap();

                let box_ = list_item.child().and_downcast::<gtk::Box>().unwrap();
                let avatar = box_.first_child().and_downcast::<ui::Avatar>().unwrap();
                let vbox = avatar.next_sibling().and_downcast::<gtk::Box>().unwrap();
                let name_label = vbox.first_child().and_downcast::<gtk::Label>().unwrap();
                let text_label = name_label
                    .next_sibling()
                    .and_downcast::<gtk::Label>()
                    .unwrap();
                let unpin_btn = vbox.next_sibling().and_downcast::<gtk::Button>().unwrap();

                avatar.set_item(Some(
                    message
                        .sender()
                        .as_user()
                        .map(|u| u.clone().upcast())
                        .unwrap_or_else(|| chat.clone().upcast()),
                ));

                let sender_expression = message.sender_display_name_expression();
                sender_expression.bind(&name_label, "label", Some(&name_label));

                text_label.set_label(&strings::message_content(&message));

                unpin_btn.set_action_name(Some("pinned-window.unpin"));
                unpin_btn.set_action_target_value(Some(&message.id().to_variant()));
                unpin_btn.set_visible(message.can_be_pinned());
            }
        ));

        imp.list_view.set_factory(Some(&factory));

        let topic = imp.topic.borrow().clone();
        utils::spawn(clone!(
            #[weak(rename_to = obj)]
            self,
            #[weak]
            chat,
            async move {
                let result = if topic.is_some() {
                    chat.get_pinned_messages_in_topic(topic).await
                } else {
                    chat.get_pinned_messages().await
                };
                match result {
                    Ok(messages) => {
                        let list_store = gio::ListStore::new::<model::Message>();
                        for msg in messages {
                            list_store.append(&msg);
                        }
                        obj.imp().list_store.replace(Some(list_store.clone()));
                        let selection_model = gtk::NoSelection::new(Some(list_store));
                        obj.imp().list_view.set_model(Some(&selection_model));
                    }
                    Err(e) => {
                        log::warn!("Failed to load pinned messages: {:?}", e);
                    }
                }
            }
        ));
    }

    fn unpin_message(&self, message_id: i64) {
        let chat = self.chat();
        let client_id = chat.session_().client_().id();
        utils::spawn(clone!(
            #[weak(rename_to = obj)]
            self,
            async move {
                match tdlib::functions::unpin_chat_message(chat.id(), message_id, client_id).await {
                    Ok(_) => {
                        if let Some(store) = obj.imp().list_store.borrow().as_ref() {
                            let n = store.n_items();
                            for i in 0..n {
                                if let Some(item) = store.item(i).and_downcast::<model::Message>() {
                                    if item.id() == message_id {
                                        store.remove(i);
                                        break;
                                    }
                                }
                            }
                        }
                    }
                    Err(e) => {
                        log::warn!("Failed to unpin message: {:?}", e);
                    }
                }
            }
        ));
    }
}
