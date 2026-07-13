use std::cell::OnceCell;
use std::cell::RefCell;
use std::collections::HashMap;
use std::collections::HashSet;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::gettext;
use glib::clone;
use gtk::gio;
use gtk::glib;
use gtk::CompositeTemplate;

use crate::expressions;
use crate::model;
use crate::ui;
use crate::utils;

mod imp {
    use super::*;

    #[derive(Debug, Default, CompositeTemplate)]
    #[template(resource = "/app/drey/paper-plane/ui/session/content/forward_window.ui")]
    pub(crate) struct ForwardWindow {
        pub(super) session: OnceCell<model::ClientStateSession>,
        /// The messages to forward. For an album this holds every one of its
        /// messages, ordered oldest first.
        pub(super) messages: OnceCell<Vec<model::Message>>,
        
        pub(super) selected_chats: RefCell<HashSet<i64>>,
        pub(super) check_buttons: RefCell<HashMap<i64, gtk::CheckButton>>,

        #[template_child]
        pub(super) list_view: TemplateChild<gtk::ListView>,
        
        #[template_child]
        pub(super) options_revealer: TemplateChild<gtk::Revealer>,
        #[template_child]
        pub(super) hide_sender_row: TemplateChild<adw::ActionRow>,
        #[template_child]
        pub(super) hide_sender_switch: TemplateChild<gtk::Switch>,
        #[template_child]
        pub(super) remove_caption_row: TemplateChild<adw::ActionRow>,
        #[template_child]
        pub(super) remove_caption_switch: TemplateChild<gtk::Switch>,
        
        #[template_child]
        pub(super) forward_button: TemplateChild<gtk::Button>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for ForwardWindow {
        const NAME: &'static str = "PaplForwardWindow";
        type Type = super::ForwardWindow;
        type ParentType = adw::Window;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();

            klass.install_action_async(
                "forward-window.forward",
                None,
                |widget, _, _| async move {
                    widget.forward_messages().await;
                },
            );
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for ForwardWindow {
        fn constructed(&self) {
            self.parent_constructed();
            self.forward_button.set_sensitive(false);
        }
    }

    impl WidgetImpl for ForwardWindow {}
    impl WindowImpl for ForwardWindow {}
    impl AdwWindowImpl for ForwardWindow {}
}

glib::wrapper! {
    pub(crate) struct ForwardWindow(ObjectSubclass<imp::ForwardWindow>)
        @extends gtk::Widget, gtk::Window, adw::Window,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::Native, gtk::Root, gtk::ShortcutManager, gio::ActionGroup, gio::ActionMap;
}

impl ForwardWindow {
    pub(crate) fn new(
        parent: &impl IsA<gtk::Window>,
        session: &model::ClientStateSession,
        messages: &[model::Message],
    ) -> Self {
        let obj: Self = glib::Object::new();
        obj.set_transient_for(Some(parent));
        obj.imp().session.set(session.clone()).unwrap();
        obj.imp().messages.set(messages.to_vec()).unwrap();
        obj.setup();

        let key_controller = gtk::EventControllerKey::new();
        key_controller.connect_key_pressed(clone!(#[weak(rename_to = obj)] obj, #[upgrade_or] glib::Propagation::Proceed, move |_, key, _, _| {
            if key == gtk::gdk::Key::Escape {
                obj.close();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        }));
        obj.add_controller(key_controller);

        obj
    }

    fn setup(&self) {
        let imp = self.imp();
        let session = imp.session.get().unwrap();

        let filter = gtk::CustomFilter::new(|item| {
            if let Some(item) = item.downcast_ref::<model::ChatListItem>() {
                if let Some(chat) = item.chat() {
                    return can_send_messages_in_chat(&chat);
                }
            }
            false
        });

        let filter_model = gtk::FilterListModel::new(Some(session.main_chat_list()), Some(filter));
        let selection_model = gtk::NoSelection::new(Some(filter_model));
        imp.list_view.set_model(Some(&selection_model));

        imp.list_view.connect_activate(clone!(#[weak(rename_to = obj)] self, move |list_view, position| {
            let model = list_view.model().unwrap();
            if let Some(item) = model.item(position).and_downcast::<model::ChatListItem>() {
                if let Some(chat) = item.chat() {
                    obj.toggle_chat(chat.id());
                }
            }
        }));

        let factory = gtk::SignalListItemFactory::new();
        factory.connect_setup(|_, list_item| {
            let box_ = gtk::Box::new(gtk::Orientation::Horizontal, 12);
            box_.set_margin_start(12);
            box_.set_margin_end(12);
            box_.set_margin_top(8);
            box_.set_margin_bottom(8);

            let avatar = ui::Avatar::new();
            avatar.set_size(40);
            box_.append(&avatar);

            let label = gtk::Label::new(None);
            label.set_hexpand(true);
            label.set_halign(gtk::Align::Start);
            label.set_ellipsize(gtk::pango::EllipsizeMode::End);
            box_.append(&label);

            let check_button = gtk::CheckButton::new();
            check_button.set_valign(gtk::Align::Center);
            check_button.set_can_focus(false);
            check_button.set_can_target(false); // Let the row handle clicks
            box_.append(&check_button);

            list_item.downcast_ref::<gtk::ListItem>().unwrap().set_child(Some(&box_));
        });

        factory.connect_bind(clone!(#[weak(rename_to = obj)] self, move |_, list_item| {
            let list_item = list_item.downcast_ref::<gtk::ListItem>().unwrap();
            let item = list_item.item().and_downcast::<model::ChatListItem>().unwrap();
            let chat = item.chat().unwrap();
            let chat_id = chat.id();

            let box_ = list_item.child().and_downcast::<gtk::Box>().unwrap();
            let avatar = box_.first_child().and_downcast::<ui::Avatar>().unwrap();
            let label = avatar.next_sibling().and_downcast::<gtk::Label>().unwrap();
            let check_button = label.next_sibling().and_downcast::<gtk::CheckButton>().unwrap();

            avatar.set_item(Some(chat.clone().upcast()));

            let chat_expression = gtk::ConstantExpression::new(&chat).upcast();
            expressions::chat_display_name(&chat_expression).bind(&label, "label", Some(&label));

            check_button.set_active(obj.imp().selected_chats.borrow().contains(&chat_id));
            obj.imp().check_buttons.borrow_mut().insert(chat_id, check_button);
        }));

        factory.connect_unbind(clone!(#[weak(rename_to = obj)] self, move |_, list_item| {
            let list_item = list_item.downcast_ref::<gtk::ListItem>().unwrap();
            if let Some(item) = list_item.item().and_downcast::<model::ChatListItem>() {
                if let Some(chat) = item.chat() {
                    obj.imp().check_buttons.borrow_mut().remove(&chat.id());
                }
            }
        }));

        imp.remove_caption_switch.connect_active_notify(clone!(#[weak(rename_to = obj)] self, move |switch| {
            if switch.is_active() {
                obj.imp().hide_sender_switch.set_active(true);
            }
        }));

        imp.hide_sender_switch.connect_active_notify(clone!(#[weak(rename_to = obj)] self, move |switch| {
            if !switch.is_active() {
                obj.imp().remove_caption_switch.set_active(false);
            }
        }));

        imp.list_view.set_factory(Some(&factory));
    }

    fn toggle_chat(&self, chat_id: i64) {
        let imp = self.imp();
        let mut selected = imp.selected_chats.borrow_mut();

        if selected.contains(&chat_id) {
            selected.remove(&chat_id);
        } else {
            selected.insert(chat_id);
        }

        let is_selected = selected.contains(&chat_id);
        if let Some(btn) = imp.check_buttons.borrow().get(&chat_id) {
            btn.set_active(is_selected);
        }

        let count = selected.len();
        imp.forward_button.set_sensitive(count > 0);

        // An album carries its caption on a single one of its messages.
        let has_caption = imp.messages.get().unwrap().iter().any(has_caption);

        if count > 0 {
            imp.options_revealer.set_reveal_child(true);
            imp.remove_caption_row.set_visible(has_caption);
        } else {
            imp.options_revealer.set_reveal_child(false);
        }
    }

    async fn forward_messages(&self) {
        let imp = self.imp();
        let session = imp.session.get().unwrap();
        let messages = imp.messages.get().unwrap();

        let hide_sender = imp.hide_sender_switch.is_active();
        let remove_caption = imp.remove_caption_switch.is_active();

        let selected = imp.selected_chats.borrow().clone();

        let client_id = session.client_().id();
        let from_chat_id = messages[0].chat_().id();
        let message_ids: Vec<i64> = messages.iter().map(|message| message.id()).collect();

        for chat_id in selected {
            let result = tdlib::functions::forward_messages(
                chat_id,
                None, // topic_id
                from_chat_id,
                message_ids.clone(),
                None, // options
                hide_sender,
                remove_caption,
                client_id,
            )
            .await;

            if let Err(e) = result {
                log::warn!("Failed to forward message to {}: {:?}", chat_id, e);
            }
        }

        self.close();
    }
}

// Check if user can send messages in the given chat
fn can_send_messages_in_chat(chat: &model::Chat) -> bool {
    use tdlib::enums::ChatMemberStatus::*;
    let member_status = match chat.chat_type() {
        model::ChatType::Supergroup(supergroup) => Some(supergroup.status()),
        model::ChatType::BasicGroup(supergroup) => Some(supergroup.status()),
        _ => None,
    };
    member_status
        .map(|s| match s.0 {
            Creator(_) => true,
            Administrator(_) => true,
            Member(_) => chat.permissions().0.can_send_basic_messages,
            Restricted(data) => {
                chat.permissions().0.can_send_basic_messages
                    && data.permissions.can_send_basic_messages
            }
            Left => false,
            Banned(_) => false,
        })
        .unwrap_or(true)
}

fn has_caption(message: &model::Message) -> bool {
    let content = message.content();
    match content.0 {
        tdlib::enums::MessageContent::MessagePhoto(ref data) => data.caption.text.len() > 0,
        tdlib::enums::MessageContent::MessageVideo(ref data) => data.caption.text.len() > 0,
        tdlib::enums::MessageContent::MessageAnimation(ref data) => data.caption.text.len() > 0,
        tdlib::enums::MessageContent::MessageDocument(ref data) => data.caption.text.len() > 0,
        tdlib::enums::MessageContent::MessageAudio(ref data) => data.caption.text.len() > 0,
        tdlib::enums::MessageContent::MessageVoiceNote(ref data) => data.caption.text.len() > 0,
        _ => false,
    }
}
