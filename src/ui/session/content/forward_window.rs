use std::cell::Cell;
use std::cell::OnceCell;
use std::cell::RefCell;
use std::collections::HashMap;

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

        pub(super) selected_chats: RefCell<HashMap<i64, Option<i32>>>,
        pub(super) check_buttons: RefCell<HashMap<i64, gtk::CheckButton>>,
        pub(super) topic_labels: RefCell<HashMap<i64, gtk::Label>>,
        pub(super) change_buttons: RefCell<HashMap<i64, gtk::Button>>,
        pub(super) forwarding: Cell<bool>,
        #[template_child]
        pub(super) nav_view: TemplateChild<adw::NavigationView>,
        #[template_child]
        pub(super) toast_overlay: TemplateChild<adw::ToastOverlay>,

        #[template_child]
        pub(super) scrolled_window: TemplateChild<gtk::ScrolledWindow>,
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

            klass.install_action(
                "forward-window.choose-topic",
                Some(glib::VariantTy::INT64),
                |widget, _, value| {
                    if let Some(chat) = widget
                        .imp()
                        .session
                        .get()
                        .unwrap()
                        .try_chat(value.unwrap().get().unwrap())
                    {
                        widget.choose_topic(&chat);
                    }
                },
            );

            klass.install_action_async("forward-window.forward", None, |widget, _, _| async move {
                widget.forward_messages().await;
            });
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
    fn show_error(&self, title: impl Into<glib::GString>) {
        self.imp()
            .toast_overlay
            .add_toast(adw::Toast::builder().title(title).build());
    }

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
        key_controller.connect_key_pressed(clone!(
            #[weak(rename_to = obj)]
            obj,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, key, _, _| {
                if key == gtk::gdk::Key::Escape {
                    if !obj.imp().nav_view.pop() {
                        obj.close();
                    }
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            }
        ));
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

        let main_chat_list = session.main_chat_list();
        let filter_model = gtk::FilterListModel::new(Some(main_chat_list.clone()), Some(filter));
        let selection_model = gtk::NoSelection::new(Some(filter_model));
        imp.list_view.set_model(Some(&selection_model));

        imp.scrolled_window.connect_edge_reached(clone!(
            #[weak]
            main_chat_list,
            move |_, edge| {
                if edge == gtk::PositionType::Bottom
                    && !main_chat_list.is_fully_loaded()
                    && !main_chat_list.is_loading()
                {
                    utils::spawn(async move {
                        let _ = main_chat_list
                            .load_more(model::ChatList::PAGE_LOAD_LIMIT)
                            .await;
                    });
                }
            }
        ));

        imp.list_view.connect_activate(clone!(
            #[weak(rename_to = obj)]
            self,
            move |list_view, position| {
                let model = list_view.model().unwrap();
                if let Some(item) = model.item(position).and_downcast::<model::ChatListItem>() {
                    if let Some(chat) = item.chat() {
                        obj.toggle_chat(chat.id());
                    }
                }
            }
        ));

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
            let labels = gtk::Box::new(gtk::Orientation::Vertical, 3);
            labels.set_hexpand(true);
            labels.set_valign(gtk::Align::Center);
            labels.append(&label);
            let topic_label = gtk::Label::builder()
                .xalign(0.0)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .css_classes(["caption", "dim-label"])
                .build();
            labels.append(&topic_label);
            box_.append(&labels);

            let change = gtk::Button::builder()
                .label(gettext("Change Topic"))
                .valign(gtk::Align::Center)
                .css_classes(["flat"])
                .build();
            box_.append(&change);

            let check_button = gtk::CheckButton::new();
            check_button.set_valign(gtk::Align::Center);
            check_button.set_can_focus(false);
            check_button.set_can_target(false); // Let the row handle clicks
            box_.append(&check_button);

            list_item
                .downcast_ref::<gtk::ListItem>()
                .unwrap()
                .set_child(Some(&box_));
        });

        factory.connect_bind(clone!(
            #[weak(rename_to = obj)]
            self,
            move |_, list_item| {
                let list_item = list_item.downcast_ref::<gtk::ListItem>().unwrap();
                let item = list_item
                    .item()
                    .and_downcast::<model::ChatListItem>()
                    .unwrap();
                let chat = item.chat().unwrap();
                let chat_id = chat.id();

                let box_ = list_item.child().and_downcast::<gtk::Box>().unwrap();
                let avatar = box_.first_child().and_downcast::<ui::Avatar>().unwrap();
                let labels = avatar.next_sibling().and_downcast::<gtk::Box>().unwrap();
                let label = labels.first_child().and_downcast::<gtk::Label>().unwrap();
                let topic_label = label.next_sibling().and_downcast::<gtk::Label>().unwrap();
                let change = labels.next_sibling().and_downcast::<gtk::Button>().unwrap();
                let check_button = change
                    .next_sibling()
                    .and_downcast::<gtk::CheckButton>()
                    .unwrap();

                avatar.set_item(Some(chat.clone().upcast()));

                let chat_expression = gtk::ConstantExpression::new(&chat).upcast();
                expressions::chat_display_name(&chat_expression).bind(
                    &label,
                    "label",
                    Some(&label),
                );

                check_button.set_active(obj.imp().selected_chats.borrow().contains_key(&chat_id));
                obj.imp()
                    .check_buttons
                    .borrow_mut()
                    .insert(chat_id, check_button);
                obj.imp()
                    .topic_labels
                    .borrow_mut()
                    .insert(chat_id, topic_label);
                change.set_action_name(Some("forward-window.choose-topic"));
                change.set_action_target_value(Some(&chat_id.to_variant()));
                obj.imp()
                    .change_buttons
                    .borrow_mut()
                    .insert(chat_id, change);
                obj.update_destination(chat_id);
            }
        ));

        factory.connect_unbind(clone!(
            #[weak(rename_to = obj)]
            self,
            move |_, list_item| {
                let list_item = list_item.downcast_ref::<gtk::ListItem>().unwrap();
                if let Some(item) = list_item.item().and_downcast::<model::ChatListItem>() {
                    if let Some(chat) = item.chat() {
                        obj.imp().check_buttons.borrow_mut().remove(&chat.id());
                        obj.imp().topic_labels.borrow_mut().remove(&chat.id());
                        obj.imp().change_buttons.borrow_mut().remove(&chat.id());
                    }
                }
            }
        ));

        imp.remove_caption_switch.connect_active_notify(clone!(
            #[weak(rename_to = obj)]
            self,
            move |switch| {
                if switch.is_active() {
                    obj.imp().hide_sender_switch.set_active(true);
                }
            }
        ));

        imp.hide_sender_switch.connect_active_notify(clone!(
            #[weak(rename_to = obj)]
            self,
            move |switch| {
                if !switch.is_active() {
                    obj.imp().remove_caption_switch.set_active(false);
                }
            }
        ));

        imp.list_view.set_factory(Some(&factory));
    }

    fn toggle_chat(&self, chat_id: i64) {
        let imp = self.imp();
        if imp.forwarding.get() {
            return;
        }
        if !imp.selected_chats.borrow().contains_key(&chat_id) {
            if let Some(chat) = imp
                .session
                .get()
                .unwrap()
                .try_chat(chat_id)
                .filter(model::Chat::is_forum)
            {
                self.choose_topic(&chat);
                return;
            }
        }
        let mut selected = imp.selected_chats.borrow_mut();

        if selected.contains_key(&chat_id) {
            selected.remove(&chat_id);
        } else {
            selected.insert(chat_id, None);
        }

        drop(selected);
        self.update_destination(chat_id);
        self.update_selection();
    }

    fn update_selection(&self) {
        let imp = self.imp();
        let count = imp.selected_chats.borrow().len();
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

    fn update_destination(&self, chat_id: i64) {
        let destination = self.imp().selected_chats.borrow().get(&chat_id).copied();
        if let Some(button) = self.imp().check_buttons.borrow().get(&chat_id) {
            button.set_active(destination.is_some());
        }
        let topic_id = destination.flatten();
        if let Some(label) = self.imp().topic_labels.borrow().get(&chat_id) {
            let name = topic_id
                .and_then(|id| {
                    self.imp()
                        .session
                        .get()
                        .unwrap()
                        .try_chat(chat_id)?
                        .forum_topics()
                        .get(id)
                })
                .map(|topic| topic.name());
            label.set_label(name.as_deref().unwrap_or(""));
            label.set_visible(name.is_some());
        }
        if let Some(button) = self.imp().change_buttons.borrow().get(&chat_id) {
            button.set_visible(topic_id.is_some());
        }
    }

    fn choose_topic(&self, chat: &model::Chat) {
        if self.imp().forwarding.get() {
            return;
        }
        let topics = ui::ForumTopics::new();
        topics.set_chat(chat);
        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&adw::HeaderBar::new());
        toolbar.set_content(Some(&topics));
        let page = adw::NavigationPage::new(&toolbar, &chat.title());
        topics.connect_topic_activated(clone!(
            #[weak(rename_to = obj)]
            self,
            #[weak]
            page,
            move |_, topic| {
                if obj.imp().nav_view.visible_page().as_ref() != Some(&page) {
                    return;
                }
                if !topic.can_send() {
                    obj.show_error(gettext("You cannot send messages in this topic."));
                    return;
                }
                obj.imp()
                    .selected_chats
                    .borrow_mut()
                    .insert(topic.chat_().id(), Some(topic.id()));
                obj.update_destination(topic.chat_().id());
                obj.update_selection();
                obj.imp().nav_view.pop();
            }
        ));
        self.imp().nav_view.push(&page);
        topics.load(true);
    }

    async fn forward_messages(&self) {
        let imp = self.imp();
        if imp.forwarding.replace(true) {
            return;
        }
        self.action_set_enabled("forward-window.forward", false);
        imp.list_view.set_sensitive(false);
        let session = imp.session.get().unwrap();
        let messages = imp.messages.get().unwrap();

        let hide_sender = imp.hide_sender_switch.is_active();
        let remove_caption = imp.remove_caption_switch.is_active();

        let selected = imp.selected_chats.borrow().clone();

        let client_id = session.client_().id();
        let from_chat_id = messages[0].chat_().id();
        let message_ids: Vec<i64> = messages.iter().map(|message| message.id()).collect();

        for (chat_id, topic_id) in selected {
            let Some(chat) = session.try_chat(chat_id) else {
                continue;
            };
            let topic = if let Some(id) = topic_id {
                match chat.forum_topics().fetch(id).await {
                    Ok(topic) if topic.can_send() => Some(topic.topic()),
                    Ok(_) => {
                        self.show_error(gettext("You cannot send messages in this topic."));
                        continue;
                    }
                    Err(error) => {
                        self.show_error(error.message);
                        continue;
                    }
                }
            } else {
                if chat.is_forum() || !can_send_messages_in_chat(&chat) {
                    self.show_error(gettext("Choose an available destination topic."));
                    continue;
                }
                None
            };
            let result = tdlib::functions::forward_messages(
                chat_id,
                topic,
                from_chat_id,
                message_ids.clone(),
                None, // options
                hide_sender,
                remove_caption,
                client_id,
            )
            .await;

            match result {
                Ok(_) => {
                    imp.selected_chats.borrow_mut().remove(&chat_id);
                    self.update_destination(chat_id);
                }
                Err(error) => {
                    self.show_error(error.message);
                }
            }
        }

        imp.forwarding.set(false);
        self.action_set_enabled("forward-window.forward", true);
        imp.list_view.set_sensitive(true);
        self.update_selection();
        if imp.selected_chats.borrow().is_empty() {
            self.close();
        }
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
