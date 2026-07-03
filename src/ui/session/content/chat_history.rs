use std::cell::Cell;
use std::cell::OnceCell;
use std::cell::RefCell;
use std::collections::HashSet;
use std::sync::OnceLock;

use adw::prelude::*;
use adw::subclass::prelude::*;
use futures::Future;
use gettextrs::gettext;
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
    #[template(resource = "/app/drey/paper-plane/ui/session/content/chat_history.ui")]
    pub(crate) struct ChatHistory {
        pub(super) chat: glib::WeakRef<model::Chat>,
        pub(super) chat_handler: RefCell<Option<glib::SignalHandlerId>>,
        pub(super) chat_pinned_handler: RefCell<Option<glib::SignalHandlerId>>,
        pub(super) model: RefCell<Option<model::ChatHistoryModel>>,
        pub(super) message_menu: OnceCell<gtk::PopoverMenu>,
        pub(super) is_auto_scrolling: Cell<bool>,
        pub(super) is_loading_messages: Cell<bool>,
        pub(super) sticky: Cell<bool>,
        pub(super) viewed_message_ids: RefCell<HashSet<i64>>,
        pub(super) viewed_message_ids_changed: Cell<bool>,
        pub(super) target_highlight_message_id: RefCell<Option<i64>>,
        #[template_child]
        pub(super) window_title: TemplateChild<adw::WindowTitle>,
        #[template_child]
        pub(super) background: TemplateChild<ui::Background>,
        #[template_child]
        pub(super) scrolled_window: TemplateChild<gtk::ScrolledWindow>,
        #[template_child]
        pub(super) list_view: TemplateChild<gtk::ListView>,
        #[template_child]
        pub(super) chat_action_bar: TemplateChild<ui::ChatActionBar>,
        #[template_child]
        pub(super) pinned_bar_revealer: TemplateChild<gtk::Revealer>,
        #[template_child]
        pub(super) pinned_title_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub(super) pinned_preview_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub(super) pinned_msg_button: TemplateChild<gtk::Box>,
        #[template_child]
        pub(super) show_all_pinned_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub(super) unpin_message_button: TemplateChild<gtk::Button>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for ChatHistory {
        const NAME: &'static str = "PaplChatHistory";
        type Type = super::ChatHistory;
        type ParentType = adw::Bin;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();

            klass.install_action("chat-history.view-info", None, move |widget, _, _| {
                widget.open_info_dialog();
            });
            klass.install_action("chat-history.scroll-down", None, move |widget, _, _| {
                widget.scroll_down();
            });
            klass.install_action(
                "chat-history.reply",
                Some(glib::VariantTy::INT64),
                move |widget, _, variant| {
                    let message_id = variant.and_then(|v| v.get()).unwrap();
                    widget.imp().chat_action_bar.reply_to_message_id(message_id);
                },
            );
            klass.install_action(
                "chat-history.scroll-to-message",
                Some(glib::VariantTy::INT64),
                move |widget, _, variant| {
                    let message_id = variant.and_then(|v| v.get()).unwrap();
                    widget.scroll_to_message(message_id);
                },
            );
            klass.install_action(
                "chat-history.forward",
                Some(glib::VariantTy::INT64),
                move |widget, _, variant| {
                    let message_id = variant.and_then(|v| v.get()).unwrap();
                    if let Some(chat) = widget.chat() {
                        if let Some(message) = chat.message(message_id) {
                            let parent = widget.root().and_downcast::<gtk::Window>().unwrap();
                            ui::ForwardWindow::new(&parent, &chat.session_(), &message).present();
                        }
                    }
                },
            );
            klass.install_action(
                "chat-history.edit",
                Some(glib::VariantTy::INT64),
                move |widget, _, variant| {
                    let message_id = variant.and_then(|v| v.get()).unwrap();
                    widget.imp().chat_action_bar.edit_message_id(message_id);
                },
            );
            klass.install_action_async(
                "chat-history.leave-chat",
                None,
                |widget, _, _| async move {
                    widget.show_leave_chat_dialog().await;
                },
            );
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for ChatHistory {
        fn properties() -> &'static [glib::ParamSpec] {
            static PROPERTIES: OnceLock<Vec<glib::ParamSpec>> = OnceLock::new();
            PROPERTIES.get_or_init(|| {
                vec![
                    glib::ParamSpecObject::builder::<model::Chat>("chat")
                        .explicit_notify()
                        .build(),
                    glib::ParamSpecBoolean::builder("sticky")
                        .read_only()
                        .build(),
                ]
            })
        }

        fn set_property(&self, _id: usize, value: &glib::Value, pspec: &glib::ParamSpec) {
            let obj = self.obj();

            match pspec.name() {
                "chat" => {
                    let chat = value.get().unwrap();
                    obj.set_chat(chat);
                }
                "sticky" => obj.set_sticky(value.get().unwrap()),
                _ => unimplemented!(),
            }
        }

        fn property(&self, _id: usize, pspec: &glib::ParamSpec) -> glib::Value {
            let obj = self.obj();

            match pspec.name() {
                "chat" => obj.chat().to_value(),
                "sticky" => obj.sticky().to_value(),
                _ => unimplemented!(),
            }
        }

        fn constructed(&self) {
            self.parent_constructed();

            let obj = self.obj();

            obj.setup_expressions();

            let adj = self.list_view.vadjustment().unwrap();
            adj.connect_value_changed(clone!(#[weak] obj, move |adj| {
                obj.view_messages();

                let imp = obj.imp();

                if imp.is_loading_messages.get() {
                    return;
                }

                if imp.is_auto_scrolling.get() {
                    if adj.value() + adj.page_size() + 5.0 >= adj.upper() {
                        imp.is_auto_scrolling.set(false);
                        obj.set_sticky(true);
                    }
                } else {
                    obj.set_sticky(adj.value() + adj.page_size() + 5.0 >= adj.upper());

                    if adj.value() >= adj.page_size() * 2.0 && adj.upper() > adj.page_size() * 2.0 {
                        return;
                    }

                    if let Some(model) = imp.model.borrow().as_ref() {
                        imp.is_loading_messages.set(true);

                        utils::spawn(clone!(#[weak] obj, #[weak] model, async move {
                            obj.imp().is_loading_messages.set(false);

                            if let Err(model::ChatHistoryError::Tdlib(e)) =
                                model.load_older_messages(2).await
                            {
                                log::warn!("Couldn't load more chat messages: {:?}", e);
                            }
                        }));
                    }
                }
            }));

            adj.connect_upper_notify(clone!(#[weak] obj, move |_| {
                if obj.sticky() || obj.imp().is_auto_scrolling.get() {
                    obj.scroll_down();
                }
            }));

            let click_gesture = gtk::GestureClick::new();
            click_gesture.connect_released(clone!(#[weak] obj, move |_, _, _, _| {
                if let Some(chat) = obj.chat() {
                    let pinned_message_id = chat.pinned_message_id();
                    if pinned_message_id > 0 {
                        obj.activate_action("chat-history.scroll-to-message", Some(&pinned_message_id.to_variant())).unwrap();
                    }
                }
            }));
            self.pinned_msg_button.add_controller(click_gesture);

            self.unpin_message_button.connect_clicked(clone!(#[weak] obj, move |_| {
                if let Some(chat) = obj.chat() {
                    let pinned_message_id = chat.pinned_message_id();
                    if pinned_message_id > 0 {
                        utils::spawn(clone!(#[weak] chat, async move {
                            let client_id = chat.session_().client_().id();
                            if let Err(e) = tdlib::functions::unpin_chat_message(
                                chat.id(),
                                pinned_message_id,
                                client_id,
                            ).await {
                                log::warn!("Failed to unpin message: {:?}", e);
                            }
                        }));
                    }
                }
            }));

            self.show_all_pinned_button.connect_clicked(clone!(#[weak] obj, move |_| {
                obj.open_pinned_messages_window();
            }));
        }

        fn dispose(&self) {
            if let Some(chat) = self.obj().chat() {
                perform_chat_action(&chat, tdlib::functions::close_chat);
            }
        }
    }

    impl WidgetImpl for ChatHistory {
        fn direction_changed(&self, previous_direction: gtk::TextDirection) {
            let obj = self.obj();

            if obj.direction() == previous_direction {
                return;
            }

            if let Some(menu) = self.message_menu.get() {
                menu.set_halign(if obj.direction() == gtk::TextDirection::Rtl {
                    gtk::Align::End
                } else {
                    gtk::Align::Start
                });
            }
        }
    }

    impl BinImpl for ChatHistory {}
}

glib::wrapper! {
    pub(crate) struct ChatHistory(ObjectSubclass<imp::ChatHistory>)
        @extends gtk::Widget, adw::Bin,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for ChatHistory {
    fn default() -> Self {
        Self::new()
    }
}

impl ChatHistory {
    pub(crate) fn new() -> Self {
        glib::Object::new()
    }

    fn setup_expressions(&self) {
        let chat_expression = Self::this_expression("chat");

        // Chat title
        expressions::chat_display_name(&chat_expression).bind(
            &*self.imp().window_title,
            "title",
            Some(self),
        );
    }

    fn open_info_dialog(&self) {
        if let Some(chat) = self.chat() {
            ui::ChatInfoWindow::new(&self.parent_window(), &chat).present();
        }
    }

    async fn show_leave_chat_dialog(&self) {
        if let Some(chat) = self.chat() {
            let dialog = adw::MessageDialog::new(
                Some(&self.parent_window().unwrap()),
                Some(&gettext("Leave chat?")),
                Some(&gettext("Do you want to leave this chat?")),
            );
            dialog.add_responses(&[("no", &gettext("_No")), ("yes", &gettext("_Yes"))]);
            dialog.set_default_response(Some("no"));
            dialog.set_close_response("no");
            dialog.set_response_appearance("yes", adw::ResponseAppearance::Destructive);

            if dialog.choose_future().await == "yes" {
                match tdlib::functions::leave_chat(chat.id(), chat.session_().client_().id()).await
                {
                    Ok(_) => {
                        // Unselect recently left chat
                        utils::ancestor::<_, ui::Sidebar>(self)
                            .set_selected_chat(Option::<model::Chat>::None);
                    }
                    Err(e) => log::warn!("Failed to leave chat: {:?}", e),
                }
            }
        }
    }

    fn parent_window(&self) -> Option<gtk::Window> {
        self.root()?.downcast().ok()
    }

    fn request_sponsored_message(&self, chat: &model::Chat, list: &gio::ListStore) {
        utils::spawn(clone!(#[weak] chat, #[weak] list, async move {
            match model::SponsoredMessage::request(&chat).await {
                Ok(sponsored_message) => {
                    if let Some(sponsored_message) = sponsored_message {
                        list.append(&sponsored_message);
                    }
                }
                Err(e) => {
                    if e.code != 404 {
                        log::warn!("Failed to request a SponsoredMessage: {:?}", e);
                    }
                }
            }
        }));
    }

    pub(crate) fn add_to_viewed_message_ids(&self, message_id: i64) {
        let imp = self.imp();
        if imp.viewed_message_ids.borrow_mut().insert(message_id) {
            imp.viewed_message_ids_changed.set(true);
        }
    }

    pub(crate) fn remove_from_viewed_message_ids(&self, message_id: i64) {
        let imp = self.imp();
        if imp.viewed_message_ids.borrow_mut().remove(&message_id) {
            imp.viewed_message_ids_changed.set(true);
        }
    }

    pub(crate) fn message_menu(&self) -> &gtk::PopoverMenu {
        self.imp().message_menu.get_or_init(|| {
            let builder = gtk::Builder::from_resource(
                "/app/drey/paper-plane/ui/session/content/message_menu.ui",
            );
            
            let menu = builder.object::<gtk::PopoverMenu>("menu").unwrap();
            let all_reactions_menu = builder.object::<ui::MessageAllReactionsMenu>("all_reactions_menu").unwrap();

            if let Some(stack) = find_stack(menu.upcast_ref::<gtk::Widget>()) {
                stack.add_named(&all_reactions_menu, Some("all_reactions"));
            } else {
                log::warn!("Could not find GtkStack inside PopoverMenu");
            }

            menu.set_halign(if self.direction() == gtk::TextDirection::Rtl {
                gtk::Align::End
            } else {
                gtk::Align::Start
            });

            menu
        })
    }

    pub(crate) fn handle_paste_action(&self) {
        self.imp().chat_action_bar.handle_paste_action();
    }

    pub(crate) fn chat(&self) -> Option<model::Chat> {
        self.imp().chat.upgrade()
    }

    pub(crate) fn set_chat(&self, chat: Option<&model::Chat>) {
        let old_chat = self.chat();
        if chat == old_chat.as_ref() {
            return;
        }

        let imp = self.imp();

        if let Some(chat) = old_chat {
            chat.disconnect(imp.chat_handler.replace(None).unwrap());
            if let Some(handler) = imp.chat_pinned_handler.replace(None) {
                chat.disconnect(handler);
            }
            perform_chat_action(chat.as_ref(), tdlib::functions::close_chat);
        }

        if let Some(chat) = chat {
            self.action_set_enabled(
                "chat-history.leave-chat",
                match chat.chat_type() {
                    model::ChatType::BasicGroup(data) => {
                        data.status().0 != tdlib::enums::ChatMemberStatus::Left
                    }
                    model::ChatType::Supergroup(data) => {
                        data.status().0 != tdlib::enums::ChatMemberStatus::Left
                    }
                    _ => false,
                },
            );

            let model = model::ChatHistoryModel::new(chat);

            // Request sponsored message, if needed
            let list_view_model: gio::ListModel = if matches!(chat.chat_type(), model::ChatType::Supergroup(supergroup) if supergroup.is_channel())
            {
                let list = gio::ListStore::new::<gio::ListModel>();

                // We need to create a list here so that we can append the sponsored message
                // to the chat history in the GtkListView using a GtkFlattenListModel
                let sponsored_message_list = gio::ListStore::new::<model::SponsoredMessage>();
                list.append(&sponsored_message_list);
                self.request_sponsored_message(chat, &sponsored_message_list);

                list.append(&model);

                gtk::FlattenListModel::new(Some(list)).upcast()
            } else {
                model.clone().upcast()
            };

            utils::spawn(clone!(#[weak(rename_to = obj)] self, #[weak] model, async move {
                let imp = obj.imp();

                imp.is_loading_messages.set(true);

                let scrollbar = imp.scrolled_window.vscrollbar();
                scrollbar.set_visible(false);

                let adj = imp.list_view.vadjustment().unwrap();
                adj.set_value(0.0);

                while adj.value() == 0.0 {
                    match model.load_older_messages(2).await {
                        Ok(can_load_more) => if !can_load_more {
                            break;
                        }
                        Err(e) => {
                            log::warn!("Couldn't load initial history messages: {}", e);
                            break;
                        }
                    }
                }

                scrollbar.set_visible(true);

                imp.is_loading_messages.set(false);
                obj.set_sticky(true);

                obj.view_messages();
            }));

            let handler = chat.connect_new_message(clone!(#[weak(rename_to = obj)] self, move |_, msg| {
                if msg.is_outgoing() {
                    obj.imp().background.animate();
                    obj.set_sticky(true);
                    obj.scroll_down();
                }
            }));
            imp.chat_handler.replace(Some(handler));

            let pinned_handler = chat.connect_pinned_message_id_notify(clone!(#[weak(rename_to = obj)] self, move |chat| {
                obj.update_pinned_bar(chat);
            }));
            imp.chat_pinned_handler.replace(Some(pinned_handler));

            self.update_pinned_bar(chat);

            let selection = gtk::NoSelection::new(Some(list_view_model));
            imp.list_view.set_model(Some(&selection));

            imp.model.replace(Some(model));

            perform_chat_action(chat, tdlib::functions::open_chat);
        } else {
            imp.pinned_bar_revealer.set_reveal_child(false);
        }

        imp.chat.set(chat);
        self.notify("chat");
    }

    pub(crate) fn sticky(&self) -> bool {
        self.imp().sticky.get()
    }

    fn set_sticky(&self, sticky: bool) {
        if self.sticky() == sticky {
            return;
        }

        self.imp().sticky.set(sticky);
        self.notify("sticky");
    }

    fn scroll_down(&self) {
        let imp = self.imp();

        imp.is_auto_scrolling.set(true);

        glib::idle_add_local_once(clone!(#[weak(rename_to = obj)] self, move || {
            let imp = obj.imp();
            let adj = imp.list_view.vadjustment().unwrap();
            adj.set_value(adj.upper() - adj.page_size());
        }));
    }

    pub(crate) fn view_messages(&self) {
        let imp = self.imp();

        if imp.viewed_message_ids_changed.get() {
            imp.viewed_message_ids_changed.set(false);

            let chat = self.chat().unwrap();
            let chat_id = chat.id();
            let client_id = chat.session_().client_().id();
            let viewed_message_ids =
                Vec::from_iter(imp.viewed_message_ids.borrow().iter().copied());

            utils::spawn(async move {
                tdlib::functions::view_messages(chat_id, viewed_message_ids, None, true, client_id)
                    .await
                    .unwrap();
            });
        }
    }

    pub(crate) fn scroll_to_message(&self, message_id: i64) {
        let obj = self.clone();
        utils::spawn(async move {
            obj.scroll_to_message_inner(message_id).await;
        });
    }

    async fn scroll_to_message_inner(&self, target_message_id: i64) {
        let imp = self.imp();
        imp.target_highlight_message_id.replace(Some(target_message_id));

        for _ in 0..50 {
            let model = match imp.model.borrow().clone() {
                Some(model) => model,
                None => return,
            };

            let n_items = model.n_items();
            let mut found_position = None;
            for i in 0..n_items {
                if let Some(item_obj) = model.item(i) {
                    if let Ok(item) = item_obj.downcast::<model::ChatHistoryItem>() {
                        if let Some(msg) = item.message() {
                            if msg.id() == target_message_id {
                                found_position = Some(i);
                                break;
                            }
                        }
                    }
                }
            }

            if let Some(_pos) = found_position {
                let actual_model = match imp.list_view.model() {
                    Some(m) => m,
                    None => return,
                };

                let mut found_actual_index = None;
                for i in 0..actual_model.n_items() {
                    if let Some(item_obj) = actual_model.item(i) {
                        if let Ok(item) = item_obj.downcast::<model::ChatHistoryItem>() {
                            if let Some(msg) = item.message() {
                                if msg.id() == target_message_id {
                                    found_actual_index = Some(i);
                                    break;
                                }
                            }
                        }
                    }
                }

                if let Some(i) = found_actual_index {
                    self.set_sticky(false);

                    let scroll_info = gtk::ScrollInfo::new();
                    scroll_info.set_enable_vertical(true);
                    imp.list_view.scroll_to(i, gtk::ListScrollFlags::empty(), Some(scroll_info));

                    glib::timeout_add_local_once(
                        std::time::Duration::from_millis(150),
                        clone!(#[weak(rename_to = chat_history)] self, move || {
                            let imp = chat_history.imp();
                            if let Some(row) = chat_history.find_row_by_message_id(target_message_id) {
                                row.highlight();
                                imp.target_highlight_message_id.replace(None);
                            }
                        }),
                    );
                }
                return;
            }

            // Target not found in current model. Check if it's older than the oldest loaded message.
            let mut oldest_message_id = None;
            for i in (0..n_items).rev() {
                if let Some(item_obj) = model.item(i) {
                    if let Ok(item) = item_obj.downcast::<model::ChatHistoryItem>() {
                        if let Some(msg) = item.message() {
                            oldest_message_id = Some(msg.id());
                            break;
                        }
                    }
                }
            }

            if let Some(oldest_id) = oldest_message_id {
                if target_message_id < oldest_id {
                    // Try to load older messages
                    imp.is_loading_messages.set(true);
                    let load_result = model.load_older_messages(20).await;
                    imp.is_loading_messages.set(false);

                    match load_result {
                        Ok(can_load_more) => {
                            if !can_load_more {
                                break;
                            }
                        }
                        Err(_) => break,
                    }
                } else {
                    break;
                }
            } else {
                break;
            }
        }
    }

    pub(crate) fn check_and_highlight(&self, row: &ui::ChatHistoryRow) {
        let Some(target_id) = *self.imp().target_highlight_message_id.borrow() else {
            return;
        };

        if let Some(item) = row.item() {
            if let Some(history_item) = item.downcast_ref::<model::ChatHistoryItem>() {
                if let Some(msg) = history_item.message() {
                    if msg.id() == target_id {
                        self.imp().target_highlight_message_id.replace(None);
                        row.highlight();
                    }
                }
            }
        }
    }

    fn find_row_by_message_id(&self, target_message_id: i64) -> Option<ui::ChatHistoryRow> {
        let mut next_child = self.imp().list_view.first_child();
        while let Some(child) = next_child {
            next_child = child.next_sibling();
            if let Some(row) = find_row_in_widget(&child, target_message_id) {
                return Some(row);
            }
        }
        None
    }

    fn update_pinned_bar(&self, chat: &model::Chat) {
        let pinned_message_id = chat.pinned_message_id();
        if pinned_message_id > 0 {
            utils::spawn(clone!(#[weak(rename_to = obj)] self, #[weak] chat, async move {
                match chat.fetch_message(pinned_message_id).await {
                    Ok(message) => {
                        // Check if the chat is still the selected one when request finishes
                        if Some(chat) == obj.chat() {
                            let sender_name = strings::message_sender(&message.sender(), false);
                            let content_text = strings::message_content(&message)
                                .split_whitespace()
                                .collect::<Vec<_>>()
                                .join(" ");
                            obj.imp().pinned_title_label.set_label(&format!("Pinned Message from {}", sender_name));
                            obj.imp().pinned_preview_label.set_label(&content_text);
                            obj.imp().pinned_bar_revealer.set_reveal_child(true);
                            obj.imp().unpin_message_button.set_visible(message.can_be_pinned());
                        }
                    }
                    Err(e) => {
                        log::warn!("Failed to fetch pinned message {}: {:?}", pinned_message_id, e);
                        if Some(chat) == obj.chat() {
                            obj.imp().pinned_bar_revealer.set_reveal_child(false);
                        }
                    }
                }
            }));
        } else {
            self.imp().pinned_bar_revealer.set_reveal_child(false);
        }
    }

    fn open_pinned_messages_window(&self) {
        if let Some(chat) = self.chat() {
            let parent = self.root().and_downcast::<gtk::Window>().unwrap();
            let window = ui::PinnedMessagesWindow::new(&parent, &chat, self);
            window.present();
        }
    }
}

fn find_row_in_widget(widget: &gtk::Widget, target_message_id: i64) -> Option<ui::ChatHistoryRow> {
    if let Ok(row) = widget.clone().downcast::<ui::ChatHistoryRow>() {
        if let Some(item) = row.item() {
            if let Some(history_item) = item.downcast_ref::<model::ChatHistoryItem>() {
                if let Some(msg) = history_item.message() {
                    if msg.id() == target_message_id {
                        return Some(row);
                    }
                }
            }
        }
    }

    let mut next_child = widget.first_child();
    while let Some(child) = next_child {
        if let Some(row) = find_row_in_widget(&child, target_message_id) {
            return Some(row);
        }
        next_child = child.next_sibling();
    }
    None
}

fn perform_chat_action<F, Fut>(chat: &model::Chat, op: F)
where
    F: Fn(i64, i32) -> Fut + 'static,
    Fut: Future<Output = Result<(), tdlib::types::Error>>,
{
    utils::spawn(clone!(#[weak] chat, async move  {
        op(
            chat.id(),
            chat.session_().client_().id(),
        )
        .await
        .unwrap();
    }));
}

fn find_stack(widget: &gtk::Widget) -> Option<gtk::Stack> {
    if let Ok(stack) = widget.clone().downcast::<gtk::Stack>() {
        return Some(stack);
    }
    let mut child = widget.first_child();
    while let Some(c) = child {
        if let Some(stack) = find_stack(&c) {
            return Some(stack);
        }
        child = c.next_sibling();
    }
    None
}
