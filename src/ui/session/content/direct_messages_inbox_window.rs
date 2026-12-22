use std::cell::OnceCell;
use std::sync::OnceLock;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::gettext;
use gtk::glib;
use gtk::CompositeTemplate;

use crate::model;
use crate::strings;
use crate::ui;
use crate::utils;

mod imp {
    use super::*;

    #[derive(Debug, Default, CompositeTemplate)]
    #[template(
        resource = "/app/drey/paper-plane/ui/session/content/direct_messages_inbox_window.ui"
    )]
    pub(crate) struct DirectMessagesInboxWindow {
        pub(super) chat: glib::WeakRef<model::Chat>,
        pub(super) parent_window: OnceCell<gtk::Window>,
        #[template_child]
        pub(super) toast_overlay: TemplateChild<adw::ToastOverlay>,
        #[template_child]
        pub(super) title_widget: TemplateChild<adw::WindowTitle>,
        #[template_child]
        pub(super) topics_list: TemplateChild<gtk::ListBox>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for DirectMessagesInboxWindow {
        const NAME: &'static str = "PaplDirectMessagesInboxWindow";
        type Type = super::DirectMessagesInboxWindow;
        type ParentType = adw::Dialog;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for DirectMessagesInboxWindow {
        fn properties() -> &'static [glib::ParamSpec] {
            static PROPERTIES: OnceLock<Vec<glib::ParamSpec>> = OnceLock::new();
            PROPERTIES.get_or_init(|| {
                vec![glib::ParamSpecObject::builder::<model::Chat>("chat")
                    .construct_only()
                    .build()]
            })
        }

        fn set_property(&self, _id: usize, value: &glib::Value, pspec: &glib::ParamSpec) {
            match pspec.name() {
                "chat" => self.chat.set(value.get().unwrap()),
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
            let chat = obj.chat().unwrap();
            self.title_widget.set_subtitle(&chat.title());

            let weak_window = obj.downgrade();
            self.topics_list
                .bind_model(Some(&chat.direct_messages_topics()), move |item| {
                    let topic = item
                        .downcast_ref::<model::DirectMessagesChatTopic>()
                        .unwrap()
                        .clone();

                    let row = adw::ActionRow::new();
                    row.set_title(&strings::message_sender(&topic.sender(), true));
                    row.set_subtitle(
                        &topic
                            .last_message()
                            .map(|message| strings::message_content(&message))
                            .unwrap_or_else(|| gettext("No messages yet")),
                    );
                    row.set_activatable(true);

                    if topic.unread_count() > 0 || topic.is_marked_as_unread() {
                        let unread =
                            gtk::Label::new(Some(&topic.unread_count().max(1).to_string()));
                        unread.add_css_class("unread-count");
                        row.add_suffix(&unread);
                    }

                    let weak_window = weak_window.clone();
                    row.connect_activated(move |_| {
                        if let Some(window) = weak_window.upgrade() {
                            window.open_topic(topic.id());
                        }
                    });
                    row.upcast()
                });

            utils::spawn(glib::clone!(
                #[weak]
                obj,
                #[weak]
                chat,
                async move {
                    if let Err(e) = chat.load_direct_messages_chat_topics(100).await {
                        obj.imp().toast_overlay.add_toast(
                            adw::Toast::builder()
                                .title(e.message)
                                .timeout(4)
                                .priority(adw::ToastPriority::High)
                                .build(),
                        );
                    }
                }
            ));
        }
    }

    impl WidgetImpl for DirectMessagesInboxWindow {}
    impl AdwDialogImpl for DirectMessagesInboxWindow {}
}

glib::wrapper! {
    pub(crate) struct DirectMessagesInboxWindow(ObjectSubclass<imp::DirectMessagesInboxWindow>)
        @extends gtk::Widget, adw::Dialog,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::ShortcutManager;
}

impl DirectMessagesInboxWindow {
    pub(crate) fn new(parent: &gtk::Window, chat: &model::Chat) -> Self {
        let obj: Self = glib::Object::builder().property("chat", chat).build();
        obj.imp().parent_window.set(parent.clone()).unwrap();
        obj
    }

    fn chat(&self) -> Option<model::Chat> {
        self.imp().chat.upgrade()
    }

    fn open_topic(&self, topic_id: i64) {
        if let (Some(window), Some(chat)) = (
            self.imp()
                .parent_window
                .get()
                .and_then(|window| window.clone().downcast::<ui::Window>().ok()),
            self.chat(),
        ) {
            window.push_direct_messages_topic(chat.session_().client_().id(), chat.id(), topic_id);
        }

        self.close();
    }
}
