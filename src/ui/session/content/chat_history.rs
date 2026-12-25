use std::cell::Cell;
use std::cell::OnceCell;
use std::cell::RefCell;
use std::collections::HashSet;
use std::sync::OnceLock;
use std::time::Duration;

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ScrollAlignment {
    Center,
    Top,
}

const UNREAD_TOP_MARGIN: f64 = 6.0;
const VIEW_MESSAGES_DEBOUNCE_MS: u64 = 120;

mod imp {
    use super::*;

    #[derive(Debug, Default, CompositeTemplate)]
    #[template(resource = "/app/drey/paper-plane/ui/session/content/chat_history.ui")]
    pub(crate) struct ChatHistory {
        pub(super) chat: glib::WeakRef<model::Chat>,
        pub(super) direct_messages_topic_id: Cell<Option<i64>>,
        pub(super) forum_topic: RefCell<Option<model::ForumTopic>>,
        pub(super) forum_handler: RefCell<Option<glib::SignalHandlerId>>,
        pub(super) pinned_generation: Cell<u64>,
        pub(super) displayed_pinned_id: Cell<i64>,
        pub(super) chat_details_handler: RefCell<Option<glib::SignalHandlerId>>,
        pub(super) thread: RefCell<Option<model::MessageThread>>,
        pub(super) thread_source: RefCell<Option<model::Message>>,
        pub(super) thread_generation: Cell<u64>,
        pub(super) thread_error: Cell<bool>,
        pub(super) saved_scroll_position: Cell<Option<f64>>,
        pub(super) title_binding: RefCell<Option<gtk::ExpressionWatch>>,
        #[template_child]
        pub(super) thread_source_bar: TemplateChild<gtk::Box>,
        #[template_child]
        pub(super) thread_source_button: TemplateChild<gtk::Box>,
        #[template_child]
        pub(super) thread_source_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub(super) thread_status: TemplateChild<gtk::Box>,
        #[template_child]
        pub(super) thread_status_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub(super) thread_spinner: TemplateChild<gtk::Spinner>,
        #[template_child]
        pub(super) thread_retry: TemplateChild<gtk::Button>,
        #[template_child]
        pub(super) unread_badge: TemplateChild<gtk::Box>,
        #[template_child]
        pub(super) unread_count_label: TemplateChild<gtk::Label>,
        pub(super) is_direct_messages_chat: Cell<bool>,
        pub(super) chat_handler: RefCell<Option<glib::SignalHandlerId>>,
        pub(super) chat_send_handler: RefCell<Option<glib::SignalHandlerId>>,
        pub(super) chat_pinned_handler: RefCell<Option<glib::SignalHandlerId>>,
        pub(super) model: RefCell<Option<model::ChatHistoryModel>>,
        pub(super) sponsored_message_list: RefCell<Option<gio::ListStore>>,
        pub(super) message_menu: OnceCell<gtk::PopoverMenu>,
        pub(super) focus_after_menu: Cell<bool>,
        pub(super) is_auto_scrolling: Cell<bool>,
        pub(super) is_initializing_history: Cell<bool>,
        pub(super) is_loading_messages: Cell<bool>,
        pub(super) sticky: Cell<bool>,
        pub(super) root_page: Cell<bool>,
        pub(super) reported_viewed_message_ids: RefCell<HashSet<i64>>,
        pub(super) view_messages_source: RefCell<Option<glib::SourceId>>,
        pub(super) target_highlight_message_id: RefCell<Option<i64>>,
        pub(super) pending_scroll_message_id: Cell<Option<i64>>,
        pub(super) centering_generation: Cell<u64>,
        pub(super) scroll_to_active: Cell<bool>,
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
            klass.install_action("chat-history.retry-comments", None, |widget, _, _| {
                widget.retry_comments()
            });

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
                Some(glib::VariantTy::new("ax").unwrap()),
                move |widget, _, variant| {
                    let message_ids: Vec<i64> = variant.and_then(|v| v.get()).unwrap();
                    if let Some(chat) = widget.chat() {
                        let messages: Vec<model::Message> = message_ids
                            .iter()
                            .filter_map(|id| chat.message(*id))
                            .collect();

                        if !messages.is_empty() {
                            let parent = widget.root().and_downcast::<gtk::Window>().unwrap();
                            ui::ForwardWindow::new(&parent, &chat.session_(), &messages).present();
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
            klass.install_action_async(
                "chat-history.delete-from-folder",
                None,
                |widget, _, _| async move {
                    widget.show_delete_from_folder_dialog().await;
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
                    glib::ParamSpecBoolean::builder("root-page")
                        .default_value(false)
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
                "root-page" => obj.set_root_page(value.get().unwrap()),
                _ => unimplemented!(),
            }
        }

        fn property(&self, _id: usize, pspec: &glib::ParamSpec) -> glib::Value {
            let obj = self.obj();

            match pspec.name() {
                "chat" => obj.chat().to_value(),
                "sticky" => obj.sticky().to_value(),
                "root-page" => obj.root_page().to_value(),
                _ => unimplemented!(),
            }
        }

        fn constructed(&self) {
            self.parent_constructed();

            let obj = self.obj();

            obj.setup_expressions();
            let source_click = gtk::GestureClick::new();
            source_click.connect_released(clone!(
                #[weak]
                obj,
                move |_, _, _, _| {
                    let thread = obj.imp().thread.borrow().clone();
                    if let Some(thread) = thread {
                        if let Some(root) = thread.roots().last() {
                            obj.scroll_to_message(root.id());
                        }
                    }
                }
            ));
            self.thread_source_button.add_controller(source_click);
            self.thread_source_button
                .set_cursor_from_name(Some("pointer"));

            let adj = self.list_view.vadjustment().unwrap();
            adj.connect_value_changed(clone!(
                #[weak]
                obj,
                move |adj| {
                    obj.schedule_view_messages();

                    let imp = obj.imp();

                    if !obj.is_active_page()
                        || imp.is_initializing_history.get()
                        || imp.is_loading_messages.get()
                    {
                        return;
                    }

                    // Don't fight the centering with stickiness/loading updates while it's active
                    if imp.scroll_to_active.get() {
                        return;
                    }

                    let model = imp.model.borrow().clone();
                    let is_at_end = model.as_ref().map(|m| m.is_at_end()).unwrap_or(true);
                    let is_at_bottom = adj.value() + adj.page_size() + 5.0 >= adj.upper();

                    if imp.is_auto_scrolling.get() {
                        if is_at_bottom {
                            imp.is_auto_scrolling.set(false);
                            obj.set_sticky(is_at_end);
                        }
                    } else {
                        obj.set_sticky(is_at_end && is_at_bottom);
                        obj.maybe_load_more_messages();
                    }
                }
            ));

            adj.connect_page_size_notify(clone!(
                #[weak]
                obj,
                move |_| {
                    obj.schedule_view_messages();
                }
            ));

            adj.connect_upper_notify(clone!(
                #[weak]
                obj,
                move |_| {
                    let imp = obj.imp();

                    // Don't snap to bottom while initial load or scroll-to is running
                    if !obj.is_active_page()
                        || imp.is_initializing_history.get()
                        || imp.scroll_to_active.get()
                    {
                        return;
                    }

                    if obj.sticky() || imp.is_auto_scrolling.get() {
                        obj.scroll_down();
                    }
                }
            ));

            // A manual scroll takes over from any ongoing centering operation.
            let scroll_controller =
                gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
            scroll_controller.set_propagation_phase(gtk::PropagationPhase::Capture);
            scroll_controller.connect_scroll(clone!(
                #[weak]
                obj,
                #[upgrade_or]
                glib::Propagation::Proceed,
                move |_, _, _| {
                    obj.cancel_centering();
                    glib::Propagation::Proceed
                }
            ));
            self.scrolled_window.add_controller(scroll_controller);

            let click_gesture = gtk::GestureClick::new();
            click_gesture.connect_released(clone!(
                #[weak]
                obj,
                move |_, _, _, _| {
                    if obj.chat().is_some() {
                        let pinned_message_id = obj.imp().displayed_pinned_id.get();
                        if pinned_message_id > 0 {
                            obj.activate_action(
                                "chat-history.scroll-to-message",
                                Some(&pinned_message_id.to_variant()),
                            )
                            .unwrap();
                        }
                    }
                }
            ));
            self.pinned_msg_button.add_controller(click_gesture);

            self.unpin_message_button.connect_clicked(clone!(
                #[weak]
                obj,
                move |_| {
                    if let Some(chat) = obj.chat() {
                        let pinned_message_id = obj.imp().displayed_pinned_id.get();
                        if pinned_message_id > 0 {
                            utils::spawn(clone!(
                                #[weak]
                                chat,
                                async move {
                                    let client_id = chat.session_().client_().id();
                                    if let Err(e) = tdlib::functions::unpin_chat_message(
                                        chat.id(),
                                        pinned_message_id,
                                        client_id,
                                    )
                                    .await
                                    {
                                        log::warn!("Failed to unpin message: {:?}", e);
                                    }
                                }
                            ));
                        }
                    }
                }
            ));

            self.show_all_pinned_button.connect_clicked(clone!(
                #[weak]
                obj,
                move |_| {
                    obj.open_pinned_messages_window();
                }
            ));
        }

        fn dispose(&self) {
            self.obj().cancel_view_messages();
            if let Some(menu) = self.message_menu.get() {
                menu.popdown();
                if menu.parent().is_some() {
                    menu.unparent();
                }
            }
            if let Some(topic) = self.forum_topic.take() {
                if let Some(handler) = self.forum_handler.take() {
                    topic.disconnect(handler);
                }
            }
            if let Some(binding) = self.title_binding.take() {
                binding.unwatch();
            }
            self.sponsored_message_list.take();
            if let Some(chat) = self.obj().chat() {
                if let Some(handler) = self.chat_details_handler.take() {
                    chat.disconnect(handler);
                }
                if let Some(handler) = self.chat_handler.take() {
                    chat.disconnect(handler);
                }
                if let Some(handler) = self.chat_pinned_handler.take() {
                    chat.disconnect(handler);
                    chat.unwatch_pinned_message();
                }
                if let Some(handler) = self.chat_send_handler.take() {
                    chat.disconnect(handler);
                }
                perform_chat_action(&chat, tdlib::functions::close_chat);
            }
        }
    }

    impl WidgetImpl for ChatHistory {
        fn map(&self) {
            self.parent_map();
            let obj = self.obj();
            if obj.chat().is_none() {
                if let Some(source) = obj.comments_source() {
                    obj.load_comments(&source);
                }
            }
            glib::idle_add_local_once(clone!(
                #[weak]
                obj,
                move || {
                    if let Some(position) = obj.imp().saved_scroll_position.take() {
                        obj.imp()
                            .list_view
                            .vadjustment()
                            .unwrap()
                            .set_value(position);
                    }
                    obj.schedule_view_messages();
                }
            ));
        }

        fn unmap(&self) {
            self.obj().cancel_view_messages();
            if self.obj().chat().is_some() {
                self.saved_scroll_position
                    .set(Some(self.list_view.vadjustment().unwrap().value()));
                self.obj().set_sticky(false);
            }
            self.thread_generation
                .set(self.thread_generation.get().wrapping_add(1));
            self.parent_unmap();
        }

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

    pub(crate) fn scope(&self) -> model::ChatHistoryScope {
        if let Some(topic) = self.forum_topic() {
            model::ChatHistoryScope::Forum(topic)
        } else if let Some(thread) = self.imp().thread.borrow().clone() {
            model::ChatHistoryScope::Thread(thread)
        } else if let Some(id) = self.direct_messages_topic_id() {
            model::ChatHistoryScope::DirectMessages(id)
        } else {
            model::ChatHistoryScope::Chat
        }
    }

    fn is_active_page(&self) -> bool {
        self.ancestor(ui::Content::static_type())
            .and_downcast::<ui::Content>()
            .and_then(|content| content.top_chat_history())
            .as_ref()
            == Some(self)
    }

    pub(crate) fn comments_source(&self) -> Option<model::Message> {
        self.imp().thread_source.borrow().clone()
    }

    pub(crate) fn load_comments(&self, source: &model::Message) {
        let imp = self.imp();
        imp.thread_source.replace(Some(source.clone()));
        imp.chat_action_bar.set_sensitive(false);
        if let Some(binding) = imp.title_binding.take() {
            binding.unwatch();
        }
        imp.window_title.set_title(&gettext("Comments"));
        imp.window_title.set_subtitle(&source.chat_().title());
        imp.thread_generation
            .set(imp.thread_generation.get().wrapping_add(1));
        let generation = imp.thread_generation.get();
        imp.thread_error.set(false);
        self.thread_status(&gettext("Loading comments…"), true, false);
        imp.thread_source_label
            .set_label(&strings::message_content(source));
        imp.thread_source_bar.set_visible(true);
        imp.unread_badge.set_visible(false);
        let source = source.clone();
        utils::spawn(clone!(
            #[weak(rename_to = obj)]
            self,
            async move {
                let result = model::MessageThread::load(&source).await;
                if obj.imp().thread_generation.get() != generation || !obj.is_active_page() {
                    return;
                }
                match result {
                    Ok(thread) => {
                        let chat = thread.chat();
                        obj.imp().thread.replace(Some(thread));
                        obj.set_chat(Some(&chat));
                        obj.imp().chat_action_bar.set_sensitive(true);
                        obj.focus_entry();
                    }
                    Err(e) => {
                        log::warn!("Couldn't open comments: {e:?}");
                        obj.imp().thread_error.set(true);
                        obj.thread_status(
                            &if obj.forum_topic().is_some() {
                                gettext("Could not load messages. Please try again.")
                            } else {
                                gettext("Could not load comments. Please try again.")
                            },
                            false,
                            true,
                        );
                    }
                }
            }
        ));
    }

    fn thread_status(&self, text: &str, loading: bool, retry: bool) {
        let imp = self.imp();
        imp.thread_status_label.set_label(text);
        imp.thread_spinner.set_spinning(loading);
        imp.thread_spinner.set_visible(loading);
        imp.thread_retry.set_visible(retry);
        imp.thread_status.set_visible(true);
    }

    fn update_comments_empty(&self) {
        let imp = self.imp();
        if imp.thread.borrow().is_none() && self.forum_topic().is_none() {
            return;
        }
        let empty = imp
            .model
            .borrow()
            .as_ref()
            .is_none_or(|model| model.n_items() == 0);
        if !empty {
            imp.thread_error.set(false);
            imp.thread_status.set_visible(false);
        } else if !imp.is_loading_messages.get() && !imp.thread_error.get() {
            self.thread_status(
                &if self.forum_topic().is_some() {
                    gettext("No messages in this topic yet.")
                } else {
                    gettext("No comments yet. Be the first to comment!")
                },
                false,
                false,
            );
        }
    }

    fn comments_load_error(&self) {
        let has_comments = self
            .imp()
            .model
            .borrow()
            .as_ref()
            .is_some_and(|model| model.n_items() > 0);
        if has_comments {
            self.update_comments_empty();
        } else if self.imp().thread.borrow().is_some() || self.forum_topic().is_some() {
            self.imp().thread_error.set(true);
            self.thread_status(
                &gettext("Could not load comments. Please try again."),
                false,
                true,
            );
        }
    }

    fn retry_comments(&self) {
        let model = self.imp().model.borrow().clone();
        if let Some(model) = model {
            if self.imp().is_loading_messages.get() {
                return;
            }
            self.imp().thread_error.set(false);
            model.reset_to_latest();
            utils::spawn(clone!(
                #[weak(rename_to = obj)]
                self,
                async move {
                    obj.load_opening_history(&model).await;
                }
            ));
        } else if let Some(source) = self.comments_source() {
            self.load_comments(&source);
        }
    }

    fn setup_expressions(&self) {
        let chat_expression = Self::this_expression("chat");

        // Chat title
        let binding = expressions::chat_display_name(&chat_expression).bind(
            &*self.imp().window_title,
            "title",
            Some(self),
        );
        self.imp().title_binding.replace(Some(binding));
    }

    fn open_info_dialog(&self) {
        if let Some(chat) = self.chat() {
            let parent_window = self.parent_window();
            ui::ChatInfoWindow::new(&parent_window, &chat).present(parent_window.as_ref());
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
                        utils::ancestor::<_, ui::Session>(self)
                            .sidebar()
                            .set_selected_chat(Option::<model::Chat>::None);
                    }
                    Err(e) => log::warn!("Failed to leave chat: {:?}", e),
                }
            }
        }
    }

    async fn show_delete_from_folder_dialog(&self) {
        let Some(chat) = self.chat() else {
            return;
        };
        let Some(chat_list) = utils::ancestor::<_, ui::Session>(self)
            .sidebar()
            .selected_folder_chat_list()
        else {
            return;
        };

        let dialog = adw::MessageDialog::new(
            Some(&self.parent_window().unwrap()),
            Some(&gettext("Delete from Folder?")),
            Some(&gettext(
                "This chat will be removed from the current folder. The chat itself won't be deleted.",
            )),
        );
        dialog.add_responses(&[
            ("cancel", &gettext("_Cancel")),
            ("delete", &gettext("_Delete")),
        ]);
        dialog.set_default_response(Some("cancel"));
        dialog.set_close_response("cancel");
        dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);

        if dialog.choose_future().await == "delete" {
            if let Err(e) = chat_list.remove_chat(chat.id()).await {
                utils::show_toast(self, e.to_string());
            }
        }
    }

    fn parent_window(&self) -> Option<gtk::Window> {
        self.root()?.downcast().ok()
    }

    fn request_sponsored_message(&self, chat: &model::Chat, list: &gio::ListStore) {
        utils::spawn(clone!(
            #[weak]
            chat,
            #[weak]
            list,
            async move {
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
            }
        ));
    }

    pub(crate) fn clear_sponsored_messages(&self) {
        if let Some(list) = self.imp().sponsored_message_list.borrow().as_ref() {
            list.remove_all();
        }
    }

    pub(crate) fn schedule_view_messages(&self) {
        let imp = self.imp();
        if !self.is_active_page()
            || !self.is_mapped()
            || imp.is_initializing_history.get()
            || imp.scroll_to_active.get()
            || imp.is_auto_scrolling.get()
            || imp.view_messages_source.borrow().is_some()
        {
            return;
        }
        let source_id = glib::timeout_add_local_once(
            Duration::from_millis(VIEW_MESSAGES_DEBOUNCE_MS),
            clone!(
                #[weak(rename_to = obj)]
                self,
                move || {
                    obj.imp().view_messages_source.replace(None);
                    obj.view_messages();
                }
            ),
        );
        imp.view_messages_source.replace(Some(source_id));
    }

    fn cancel_view_messages(&self) {
        if let Some(source_id) = self.imp().view_messages_source.take() {
            source_id.remove();
        }
    }

    pub(crate) fn message_menu(&self) -> &gtk::PopoverMenu {
        self.imp().message_menu.get_or_init(|| {
            let builder = gtk::Builder::from_resource(
                "/app/drey/paper-plane/ui/session/content/message_menu.ui",
            );

            let menu = builder.object::<gtk::PopoverMenu>("menu").unwrap();
            menu.connect_closed(clone!(
                #[weak(rename_to = obj)]
                self,
                move |_| {
                    if obj.imp().focus_after_menu.replace(false) {
                        obj.imp().chat_action_bar.focus_entry();
                    }
                }
            ));
            let all_reactions_menu = builder
                .object::<ui::MessageAllReactionsMenu>("all_reactions_menu")
                .unwrap();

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

    pub(crate) fn focus_entry(&self) {
        if self
            .imp()
            .message_menu
            .get()
            .is_some_and(|menu| menu.is_visible())
        {
            self.imp().focus_after_menu.set(true);
            return;
        }
        self.imp().chat_action_bar.focus_entry();
    }

    pub(crate) fn chat(&self) -> Option<model::Chat> {
        self.imp().chat.upgrade()
    }

    pub(crate) fn direct_messages_topic_id(&self) -> Option<i64> {
        self.imp().direct_messages_topic_id.get()
    }

    pub(crate) fn forum_topic(&self) -> Option<model::ForumTopic> {
        self.imp().forum_topic.borrow().clone()
    }

    pub(crate) fn set_forum_topic(&self, topic: Option<&model::ForumTopic>) {
        let imp = self.imp();
        if self.forum_topic().as_ref() == topic && topic.is_some() {
            if let Some(id) = imp.pending_scroll_message_id.take() {
                self.scroll_to_message(id);
            }
            return;
        }
        self.set_chat(None);
        if let Some(old) = imp.forum_topic.take() {
            if let Some(handler) = imp.forum_handler.take() {
                old.disconnect(handler);
            }
        }
        imp.forum_topic.replace(topic.cloned());
        if let Some(topic) = topic {
            if let Some(binding) = imp.title_binding.take() {
                binding.unwatch();
            }
            let handler = topic.connect_notify_local(
                None,
                clone!(
                    #[weak(rename_to = obj)]
                    self,
                    move |_, _| obj.update_forum_details()
                ),
            );
            imp.forum_handler.replace(Some(handler));
            self.set_chat(Some(&topic.chat_()));
            self.update_forum_details();
        } else {
            imp.chat_action_bar.set_scope(self.scope());
            if imp.title_binding.borrow().is_none() {
                self.setup_expressions();
            }
            imp.window_title.set_subtitle("");
            imp.unread_badge.set_visible(true);
        }
    }

    fn update_forum_details(&self) {
        if let Some(topic) = self.forum_topic() {
            self.imp().window_title.set_title(&topic.name());
            self.imp().window_title.set_subtitle(&topic.chat_().title());
            self.imp()
                .unread_count_label
                .set_label(&topic.unread_count().to_string());
            self.imp()
                .unread_count_label
                .set_visible(topic.unread_count() > 0);
        } else if let Some(chat) = self.chat() {
            self.imp()
                .unread_count_label
                .set_label(&chat.unread_count().to_string());
            self.imp()
                .unread_count_label
                .set_visible(chat.unread_count() > 0);
        }
    }

    pub(crate) fn set_direct_messages_topic_id(&self, topic_id: Option<i64>) {
        if self.direct_messages_topic_id() == topic_id {
            return;
        }

        self.imp().direct_messages_topic_id.set(topic_id);
        self.imp().chat_action_bar.set_scope(self.scope());
        self.update_direct_topic_details();
    }

    pub(crate) fn is_direct_messages_chat(&self) -> bool {
        self.imp().is_direct_messages_chat.get()
    }

    pub(crate) fn set_direct_messages_chat(&self, is_direct_messages_chat: bool) {
        self.imp()
            .is_direct_messages_chat
            .set(is_direct_messages_chat);
        self.imp()
            .chat_action_bar
            .set_direct_messages_chat(is_direct_messages_chat);
    }

    fn update_direct_topic_details(&self) {
        let Some((chat, topic_id)) = self.chat().zip(self.direct_messages_topic_id()) else {
            return;
        };

        let chat_id = chat.id();
        let client_id = chat.session_().client_().id();
        utils::spawn(async move {
            if let Err(e) = tdlib::functions::set_direct_messages_chat_topic_is_marked_as_unread(
                chat_id, topic_id, false, client_id,
            )
            .await
            {
                log::warn!("Failed to mark direct message topic as read: {e:?}");
            }
        });

        if let Some(topic) = chat.direct_messages_topic(topic_id) {
            let sender = topic.sender();
            self.imp()
                .window_title
                .set_title(&crate::strings::message_sender(&sender, true));
            self.imp().window_title.set_subtitle(&chat.title());
        }
    }

    pub(crate) fn set_chat(&self, chat: Option<&model::Chat>) {
        let old_chat = self.chat();
        if chat == old_chat.as_ref() {
            return;
        }

        let imp = self.imp();

        imp.pinned_generation
            .set(imp.pinned_generation.get().wrapping_add(1));
        self.cancel_view_messages();
        imp.reported_viewed_message_ids.borrow_mut().clear();
        imp.is_initializing_history.set(false);
        imp.is_loading_messages.set(false);
        imp.scrolled_window.vscrollbar().set_visible(true);
        imp.model.take();
        imp.sponsored_message_list.take();
        imp.thread_error.set(false);
        imp.thread_status.set_visible(false);
        imp.displayed_pinned_id.set(0);
        imp.pinned_bar_revealer.set_reveal_child(false);
        imp.list_view.set_model(None::<&gtk::NoSelection>);

        self.cancel_centering();
        imp.saved_scroll_position.set(None);

        if let Some(chat) = old_chat {
            if let Some(handler) = imp.chat_details_handler.take() {
                chat.disconnect(handler);
            }
            chat.disconnect(imp.chat_handler.replace(None).unwrap());
            if let Some(handler) = imp.chat_send_handler.take() {
                chat.disconnect(handler);
            }
            if let Some(handler) = imp.chat_pinned_handler.replace(None) {
                chat.disconnect(handler);
                chat.unwatch_pinned_message();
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

            self.action_set_enabled(
                "chat-history.delete-from-folder",
                utils::ancestor::<_, ui::Session>(self)
                    .sidebar()
                    .selected_folder_chat_list()
                    .is_some(),
            );

            let model = model::ChatHistoryModel::new(chat, self.scope());
            let handler = chat.connect_notify_local(
                None,
                clone!(
                    #[weak(rename_to = obj)]
                    self,
                    move |_, pspec| {
                        if matches!(pspec.name(), "title" | "unread-count") {
                            obj.update_forum_details();
                        }
                    }
                ),
            );
            imp.chat_details_handler.replace(Some(handler));
            model.connect_items_changed(clone!(
                #[weak(rename_to = obj)]
                self,
                move |_, _, _, _| {
                    obj.update_comments_empty();
                    obj.schedule_view_messages();
                }
            ));

            // Request sponsored message, if needed
            let list_view_model: gio::ListModel = if let Some(thread) = imp.thread.borrow().as_ref()
            {
                let roots = gio::ListStore::new::<model::ChatHistoryItem>();
                let mut album: Option<model::MediaGroup> = None;
                for message in thread.roots() {
                    if message.media_album_id() != 0 {
                        if let Some(group) = album
                            .as_ref()
                            .filter(|group| group.album_id() == message.media_album_id())
                        {
                            group.push_message(message);
                            continue;
                        }
                        let group = model::MediaGroup::new(message);
                        roots.append(&model::ChatHistoryItem::for_media_group(group.clone()));
                        album = Some(group);
                    } else {
                        roots.append(&model::ChatHistoryItem::for_message(message));
                        album = None;
                    }
                }
                let list = gio::ListStore::new::<gio::ListModel>();
                list.append(&model);
                // The list view is reversed: roots follow the comments in model order.
                list.append(&roots);
                gtk::FlattenListModel::new(Some(list)).upcast()
            } else if matches!(chat.chat_type(), model::ChatType::Supergroup(supergroup) if supergroup.is_channel())
            {
                let list = gio::ListStore::new::<gio::ListModel>();

                // We need to create a list here so that we can append the sponsored message
                // to the chat history in the GtkListView using a GtkFlattenListModel
                let sponsored_message_list = gio::ListStore::new::<model::SponsoredMessage>();
                imp.sponsored_message_list
                    .replace(Some(sponsored_message_list.clone()));
                list.append(&sponsored_message_list);
                self.request_sponsored_message(chat, &sponsored_message_list);

                list.append(&model);

                gtk::FlattenListModel::new(Some(list)).upcast()
            } else {
                model.clone().upcast()
            };

            utils::spawn(clone!(
                #[weak(rename_to = obj)]
                self,
                #[weak]
                model,
                async move {
                    if let Some(target_message_id) = obj.imp().pending_scroll_message_id.take() {
                        obj.scroll_to_message_inner(target_message_id).await;
                        obj.update_comments_empty();
                    } else {
                        obj.load_opening_history(&model).await;
                    }
                }
            ));

            let handler = chat.connect_new_message(clone!(
                #[weak(rename_to = obj)]
                self,
                move |_, msg| {
                    if !obj.scope().contains(&msg) || !obj.is_active_page() {
                        return;
                    }
                    if msg.is_outgoing() {
                        obj.imp().background.animate();
                        obj.scroll_down();
                    }
                }
            ));
            imp.chat_handler.replace(Some(handler));
            let handler = chat.connect_message_send_updated(clone!(
                #[weak(rename_to = obj)]
                self,
                move |_, message, old_id| {
                    let imp = obj.imp();
                    if imp.reported_viewed_message_ids.borrow_mut().remove(&old_id)
                        && obj.scope().contains(&message)
                    {
                        imp.reported_viewed_message_ids
                            .borrow_mut()
                            .insert(message.id());
                    }
                    if *imp.target_highlight_message_id.borrow() == Some(old_id) {
                        imp.target_highlight_message_id.replace(Some(message.id()));
                    }
                    if imp.pending_scroll_message_id.get() == Some(old_id) {
                        imp.pending_scroll_message_id.set(Some(message.id()));
                    }
                    imp.chat_action_bar
                        .reconcile_sent_message(old_id, message.id());
                }
            ));
            imp.chat_send_handler.replace(Some(handler));

            if imp.thread_source.borrow().is_none() && self.forum_topic().is_none() {
                let pinned_handler = chat.connect_pinned_message_id_notify(clone!(
                    #[weak(rename_to = obj)]
                    self,
                    move |chat| {
                        obj.update_pinned_bar(chat);
                    }
                ));
                imp.chat_pinned_handler.replace(Some(pinned_handler));
                chat.watch_pinned_message();
            }

            self.update_pinned_bar(chat);

            let selection = gtk::NoSelection::new(Some(list_view_model));
            imp.list_view.set_model(Some(&selection));

            imp.model.replace(Some(model));

            perform_chat_action(chat, tdlib::functions::open_chat);
        } else {
            imp.pinned_bar_revealer.set_reveal_child(false);
        }

        imp.chat.set(chat);
        imp.chat_action_bar.set_scope(self.scope());
        imp.chat_action_bar
            .set_direct_messages_chat(self.is_direct_messages_chat());
        self.update_direct_topic_details();
        self.notify("chat");
        self.update_forum_details();
        if let Some(thread) = imp.thread.borrow().as_ref() {
            imp.window_title.set_title(&gettext("Comments"));
            imp.window_title
                .set_subtitle(&thread.source().chat_().title());
            imp.pinned_bar_revealer.set_reveal_child(false);
        }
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

    pub(crate) fn root_page(&self) -> bool {
        self.imp().root_page.get()
    }

    /// Marks as persistent root page with a back button that closes the chat instead of `AdwNavigationView`'s automatic behavior.
    pub(crate) fn set_root_page(&self, root_page: bool) {
        if self.root_page() == root_page {
            return;
        }

        self.imp().root_page.set(root_page);
        self.notify("root-page");
    }

    fn scroll_down(&self) {
        let imp = self.imp();

        self.cancel_centering();

        // When the loaded history has a gap to the chat's last message, discard it and
        // load the history again from the bottom.
        if let Some(model) = imp.model.borrow().clone() {
            if !model.is_at_end() {
                if imp.is_loading_messages.get() {
                    return;
                }

                utils::spawn(clone!(
                    #[weak(rename_to = obj)]
                    self,
                    async move {
                        model.reset_to_latest();
                        obj.load_initial_history(&model).await;
                    }
                ));
                return;
            }
        }

        imp.is_auto_scrolling.set(true);

        glib::idle_add_local_once(clone!(
            #[weak(rename_to = obj)]
            self,
            move || {
                let imp = obj.imp();
                let adj = imp.list_view.vadjustment().unwrap();
                let target = (adj.upper() - adj.page_size()).max(adj.lower());
                adj.set_value(target);
                if adj.value() + adj.page_size() + 5.0 >= adj.upper() {
                    imp.is_auto_scrolling.set(false);
                    obj.update_sticky_state();
                }
                obj.schedule_view_messages();
            }
        ));
    }

    fn update_sticky_state(&self) {
        let imp = self.imp();
        let adj = imp.list_view.vadjustment().unwrap();
        let is_at_end = imp
            .model
            .borrow()
            .as_ref()
            .map(|m| m.is_at_end())
            .unwrap_or(true);
        let is_at_bottom = adj.value() + adj.page_size() + 5.0 >= adj.upper();
        self.set_sticky(is_at_end && is_at_bottom);
    }

    fn maybe_load_newer_messages(&self) -> bool {
        let imp = self.imp();
        if !self.is_active_page()
            || imp.is_initializing_history.get()
            || imp.is_loading_messages.get()
            || imp.scroll_to_active.get()
            || imp.is_auto_scrolling.get()
        {
            return false;
        }

        let Some(model) = imp.model.borrow().clone() else {
            return false;
        };
        let adj = imp.list_view.vadjustment().unwrap();

        if !model.is_at_end() && adj.value() + adj.page_size() * 2.0 >= adj.upper() {
            imp.is_loading_messages.set(true);

            utils::spawn(clone!(
                #[weak(rename_to = obj)]
                self,
                #[weak]
                model,
                async move {
                    let result = model.load_newer_messages(20).await;
                    if obj.imp().model.borrow().as_ref() != Some(&model) {
                        return;
                    }
                    obj.imp().is_loading_messages.set(false);
                    if let Err(model::ChatHistoryError::Tdlib(e)) = result {
                        log::warn!("Couldn't load newer chat messages: {:?}", e);
                        obj.comments_load_error();
                    } else {
                        obj.update_comments_empty();
                        obj.update_sticky_state();
                        obj.schedule_view_messages();
                    }
                }
            ));
            return true;
        }

        false
    }

    fn maybe_load_more_messages(&self) {
        if self.maybe_load_newer_messages() {
            return;
        }

        let imp = self.imp();
        if !self.is_active_page()
            || imp.is_initializing_history.get()
            || imp.is_loading_messages.get()
            || imp.scroll_to_active.get()
            || imp.is_auto_scrolling.get()
        {
            return;
        }

        let Some(model) = imp.model.borrow().clone() else {
            return;
        };
        let adj = imp.list_view.vadjustment().unwrap();

        if adj.value() >= adj.page_size() * 2.0 && adj.upper() > adj.page_size() * 2.0 {
            return;
        }

        imp.is_loading_messages.set(true);

        utils::spawn(clone!(
            #[weak(rename_to = obj)]
            self,
            #[weak]
            model,
            async move {
                let result = model.load_older_messages(2).await;
                if obj.imp().model.borrow().as_ref() != Some(&model) {
                    return;
                }
                obj.imp().is_loading_messages.set(false);
                if let Err(model::ChatHistoryError::Tdlib(e)) = result {
                    log::warn!("Couldn't load more chat messages: {:?}", e);
                    obj.comments_load_error();
                } else {
                    obj.update_comments_empty();
                    obj.schedule_view_messages();
                }
            }
        ));
    }

    /// Opens the chat at the first unread message when unread messages exist,
    /// otherwise loads from the latest message at the bottom.
    async fn load_opening_history(&self, model: &model::ChatHistoryModel) {
        let target = self
            .chat()
            .and_then(|chat| self.scope().unread_open_target(&chat));
        if let Some(target) = target {
            if self.load_unread_history(model, target).await {
                return;
            }
            if self.imp().model.borrow().as_ref() != Some(model) {
                return;
            }
        }
        self.load_initial_history(model).await;
    }

    async fn load_unread_history(
        &self,
        model: &model::ChatHistoryModel,
        target: model::UnreadOpenTarget,
    ) -> bool {
        let imp = self.imp();

        self.cancel_view_messages();
        imp.is_initializing_history.set(true);
        imp.is_loading_messages.set(true);
        imp.scroll_to_active.set(true);
        imp.is_auto_scrolling.set(false);
        self.set_sticky(false);

        let scrollbar = imp.scrolled_window.vscrollbar();
        scrollbar.set_visible(false);

        if imp.thread.borrow().is_some() || self.forum_topic().is_some() {
            self.thread_status(
                &if self.forum_topic().is_some() {
                    gettext("Loading messages…")
                } else {
                    gettext("Loading comments…")
                },
                true,
                false,
            );
        }

        let result = match target {
            model::UnreadOpenTarget::AfterMessageId(read_id) => {
                model.load_from_last_read(read_id).await
            }
            model::UnreadOpenTarget::OldestUnread(unread_count) => {
                model.load_from_oldest_unread(unread_count).await
            }
        };

        if imp.model.borrow().as_ref() != Some(model) {
            return true;
        }

        imp.is_loading_messages.set(false);
        scrollbar.set_visible(true);

        let first_unread_id = match result {
            Ok(Some(id)) => id,
            Ok(None) => {
                imp.scroll_to_active.set(false);
                imp.is_initializing_history.set(false);
                return false;
            }
            Err(e) => {
                log::warn!("Couldn't load unread chat history: {e}");
                imp.scroll_to_active.set(false);
                imp.is_initializing_history.set(false);
                return false;
            }
        };

        imp.thread_error.set(false);
        self.update_comments_empty();

        let Some(position) = self.find_position_by_message_id(first_unread_id) else {
            model.reset_to_latest();
            imp.scroll_to_active.set(false);
            imp.is_initializing_history.set(false);
            return false;
        };

        imp.is_initializing_history.set(false);
        self.jump_to_position(position);
        self.start_positioning(first_unread_id, ScrollAlignment::Top, false);
        true
    }

    /// Loads history from the chat's last message until the viewport fills, then sticks to bottom.
    async fn load_initial_history(&self, model: &model::ChatHistoryModel) {
        let imp = self.imp();

        self.cancel_view_messages();
        imp.is_initializing_history.set(true);
        imp.is_loading_messages.set(true);

        let scrollbar = imp.scrolled_window.vscrollbar();
        scrollbar.set_visible(false);

        let adj = imp.list_view.vadjustment().unwrap();
        adj.set_value(0.0);

        if imp.thread.borrow().is_some() || self.forum_topic().is_some() {
            self.thread_status(
                &if self.forum_topic().is_some() {
                    gettext("Loading messages…")
                } else {
                    gettext("Loading comments…")
                },
                true,
                false,
            );
        }
        let mut failed = false;
        while adj.value() == 0.0 {
            let result = model.load_older_messages(2).await;
            if imp.model.borrow().as_ref() != Some(model) {
                return;
            }
            match result {
                Ok(can_load_more) => {
                    if !can_load_more {
                        break;
                    }
                }
                Err(e) => {
                    log::warn!("Couldn't load initial history messages: {}", e);
                    failed = true;
                    break;
                }
            }
        }

        scrollbar.set_visible(true);

        imp.is_loading_messages.set(false);
        imp.is_initializing_history.set(false);
        self.set_sticky(true);
        self.scroll_down();

        if imp.thread.borrow().is_some() || self.forum_topic().is_some() {
            if failed {
                self.comments_load_error();
            } else {
                imp.thread_error.set(false);
                self.update_comments_empty();
            }
        }
        self.schedule_view_messages();
    }

    pub(crate) fn view_messages(&self) {
        let imp = self.imp();

        if !self.is_active_page()
            || !self.is_mapped()
            || imp.is_initializing_history.get()
            || imp.scroll_to_active.get()
            || imp.is_auto_scrolling.get()
        {
            return;
        }

        let Some(chat) = self.chat() else {
            return;
        };
        let adj = imp.list_view.vadjustment().unwrap();
        let viewport_height = adj.page_size().min(imp.list_view.height() as f64);
        if viewport_height <= 0.0 {
            return;
        }

        let scope = self.scope();
        let mut visible_ids = Vec::new();
        let mut next_child = imp.list_view.first_child();
        while let Some(child) = next_child {
            collect_visible_message_ids(
                &child,
                &imp.list_view,
                viewport_height,
                &scope,
                &mut visible_ids,
            );
            next_child = child.next_sibling();
        }

        let new_ids: Vec<i64> = {
            let mut reported = imp.reported_viewed_message_ids.borrow_mut();
            visible_ids
                .into_iter()
                .filter(|&id| reported.insert(id))
                .collect()
        };

        if new_ids.is_empty() {
            return;
        }

        let chat_id = chat.id();
        let client_id = chat.session_().client_().id();
        let source = match &scope {
            model::ChatHistoryScope::Forum(_) => {
                Some(tdlib::enums::MessageSource::ForumTopicHistory)
            }
            model::ChatHistoryScope::Thread(_) => {
                Some(tdlib::enums::MessageSource::MessageThreadHistory)
            }
            model::ChatHistoryScope::DirectMessages(_) => {
                Some(tdlib::enums::MessageSource::DirectMessagesChatTopicHistory)
            }
            model::ChatHistoryScope::Chat => None,
        };

        utils::spawn(clone!(
            #[weak(rename_to = obj)]
            self,
            async move {
                if !obj.is_active_page()
                    || !obj.is_mapped()
                    || obj.chat().as_ref() != Some(&chat)
                    || obj.scope() != scope
                {
                    if obj.chat().as_ref() == Some(&chat) && obj.scope() == scope {
                        let mut reported = obj.imp().reported_viewed_message_ids.borrow_mut();
                        for id in &new_ids {
                            reported.remove(id);
                        }
                    }
                    return;
                }
                match tdlib::functions::view_messages(
                    chat_id,
                    new_ids.clone(),
                    source,
                    true,
                    client_id,
                )
                .await
                {
                    Ok(_) => {
                        if let model::ChatHistoryScope::Forum(topic) = scope {
                            topic.chat_().forum_topics().refresh(topic.id());
                        }
                    }
                    Err(error) => {
                        if obj.chat().as_ref() == Some(&chat) && obj.scope() == scope {
                            let mut reported = obj.imp().reported_viewed_message_ids.borrow_mut();
                            for id in &new_ids {
                                reported.remove(id);
                            }
                        }
                        log::warn!("Couldn't mark messages as read: {error:?}");
                    }
                }
            }
        ));
    }

    pub(crate) fn scroll_to_message(&self, message_id: i64) {
        let obj = self.clone();
        utils::spawn(async move {
            obj.scroll_to_message_inner(message_id).await;
        });
    }

    /// Sets a message to scroll to next time this chat is displayed.
    pub(crate) fn set_pending_scroll_to_message(&self, message_id: i64) {
        self.imp().pending_scroll_message_id.set(Some(message_id));
    }

    async fn scroll_to_message_inner(&self, target_message_id: i64) {
        let target_message_id = self
            .chat()
            .map(|chat| chat.resolve_message_id(target_message_id))
            .unwrap_or(target_message_id);
        let imp = self.imp();

        let model = match imp.model.borrow().clone() {
            Some(model) => model,
            None => return,
        };

        // Take over from any centering operation that is still in progress.
        self.cancel_centering();
        self.cancel_view_messages();

        imp.scroll_to_active.set(true);
        imp.target_highlight_message_id
            .replace(Some(target_message_id));

        // Turn off sticky/auto-scroll first, or upper-notify would undo the scroll-to
        imp.is_auto_scrolling.set(false);
        self.set_sticky(false);

        // Cancel any in-flight kinetic deceleration, which would otherwise fight the centering
        if imp.scrolled_window.is_kinetic_scrolling() {
            imp.scrolled_window.set_kinetic_scrolling(false);
            imp.scrolled_window.set_kinetic_scrolling(true);
        }

        // Load history around the target instead of looping through everything in between
        let was_loaded = self
            .find_position_by_message_id(target_message_id)
            .is_some();
        if !was_loaded {
            imp.is_loading_messages.set(true);
            let result = model.load_around_message(target_message_id).await;
            if imp.model.borrow().as_ref() != Some(&model) {
                return;
            }
            imp.is_loading_messages.set(false);

            if let Err(e) = result {
                log::warn!(
                    "Couldn't load chat history around message {}: {}",
                    target_message_id,
                    e
                );
                self.comments_load_error();
                imp.target_highlight_message_id.replace(None);
                imp.scroll_to_active.set(false);
                self.update_sticky_state();
                self.schedule_view_messages();
                return;
            }
            imp.thread_error.set(false);
            self.update_comments_empty();
        }

        let Some(position) = self.find_position_by_message_id(target_message_id) else {
            imp.target_highlight_message_id.replace(None);
            imp.scroll_to_active.set(false);
            self.update_sticky_state();
            self.schedule_view_messages();
            return;
        };

        let realized_row = self.find_row_by_message_id(target_message_id);

        // If already fully visible, just highlight it (skip right after a reload,
        // since rows haven't been laid out yet and bounds are stale)
        if was_loaded {
            if let Some(row) = &realized_row {
                if self.is_row_fully_visible(row) {
                    imp.target_highlight_message_id.replace(None);
                    imp.scroll_to_active.set(false);
                    row.highlight();
                    self.update_sticky_state();
                    self.schedule_view_messages();
                    return;
                }
            }
        }

        // Only a mapped row with real bounds can be centered on without jumping first
        let row_usable = realized_row.as_ref().is_some_and(|row| {
            row.is_mapped()
                && row
                    .compute_bounds(&*imp.list_view)
                    .is_some_and(|bounds| bounds.height() > 0.0)
        });

        if !was_loaded || !row_usable {
            self.jump_to_position(position);
        }

        self.start_positioning(target_message_id, ScrollAlignment::Center, true);
    }

    fn jump_to_position(&self, position: u32) {
        let scroll_info = gtk::ScrollInfo::new();
        scroll_info.set_enable_vertical(true);
        self.imp()
            .list_view
            .scroll_to(position, gtk::ListScrollFlags::empty(), Some(scroll_info));
    }

    /// Keeps adjusting the scroll position each frame until the target row settles
    /// at the requested alignment, optionally highlighting it. Needed because
    /// GtkListView uses estimated row sizes and keeps correcting them over several
    /// frames, so one jump usually overshoots.
    fn start_positioning(
        &self,
        target_message_id: i64,
        alignment: ScrollAlignment,
        highlight: bool,
    ) {
        let imp = self.imp();

        let generation = imp.centering_generation.get().wrapping_add(1);
        imp.centering_generation.set(generation);

        let ticks = Cell::new(0u32);
        let stable_ticks = Cell::new(0u32);
        let ticks_since_jump = Cell::new(0u32);

        self.add_tick_callback(move |obj, _clock| {
            let imp = obj.imp();

            // A newer scroll request or a manual scroll took over.
            if imp.centering_generation.get() != generation {
                return glib::ControlFlow::Break;
            }

            ticks.set(ticks.get() + 1);
            ticks_since_jump.set(ticks_since_jump.get() + 1);

            let row = obj.find_row_by_message_id(target_message_id);

            let settled = match &row {
                Some(row) => {
                    match obj.alignment_delta(row, alignment) {
                        Some(delta) if delta.abs() <= 2.0 => {
                            stable_ticks.set(stable_ticks.get() + 1);
                        }
                        Some(delta) => {
                            let step = match alignment {
                                ScrollAlignment::Top => delta,
                                ScrollAlignment::Center => {
                                    if delta.abs() <= 12.0 {
                                        delta
                                    } else {
                                        delta * 0.35
                                    }
                                }
                            };
                            let moved = obj.scroll_by(step);

                            if moved.abs() >= 0.5 {
                                stable_ticks.set(0);
                            } else if obj.is_row_settled_at_edge(row, alignment) {
                                // Clamped at the edge of the history: as aligned as it gets
                                stable_ticks.set(stable_ticks.get() + 1);
                            } else {
                                // Clamped but not yet visible: size estimates are still
                                // off, jump to re-anchor
                                stable_ticks.set(0);
                                if ticks_since_jump.get() >= 10 {
                                    ticks_since_jump.set(0);
                                    if let Some(position) =
                                        obj.find_position_by_message_id(target_message_id)
                                    {
                                        obj.jump_to_position(position);
                                    }
                                }
                            }
                        }
                        None => {
                            stable_ticks.set(0);

                            // Row exists but isn't allocated yet: jump to it again
                            if ticks_since_jump.get() >= 10 {
                                ticks_since_jump.set(0);
                                if let Some(position) =
                                    obj.find_position_by_message_id(target_message_id)
                                {
                                    obj.jump_to_position(position);
                                }
                            }
                        }
                    }

                    // Wait for several stable frames to catch late size corrections (GIFs, stickers)
                    stable_ticks.get() >= 10
                }
                None => {
                    stable_ticks.set(0);

                    // Row fell out of the realized range due to a size re-estimation
                    if ticks_since_jump.get() >= 10 {
                        ticks_since_jump.set(0);

                        match obj.find_position_by_message_id(target_message_id) {
                            Some(position) => {
                                obj.jump_to_position(position);
                                false
                            }
                            // The message disappeared from the model: give up.
                            None => true,
                        }
                    } else {
                        false
                    }
                }
            };

            if settled || ticks.get() >= 240 {
                if highlight {
                    if let Some(row) = row {
                        row.highlight();
                    }
                    imp.target_highlight_message_id.replace(None);
                }
                imp.scroll_to_active.set(false);
                obj.update_sticky_state();
                obj.view_messages();
                obj.maybe_load_newer_messages();
                return glib::ControlFlow::Break;
            }

            glib::ControlFlow::Continue
        });
    }

    /// Cancels an ongoing positioning operation.
    fn cancel_centering(&self) {
        let imp = self.imp();
        let was_active = imp.scroll_to_active.replace(false);
        imp.centering_generation
            .set(imp.centering_generation.get().wrapping_add(1));
        if was_active {
            self.update_sticky_state();
            self.schedule_view_messages();
        }
    }

    /// Position in the list view model, which may differ from the history model
    /// (channels wrap it in a GtkFlattenListModel for sponsored messages).
    fn find_position_by_message_id(&self, target_message_id: i64) -> Option<u32> {
        let target_message_id = self
            .chat()
            .map(|chat| chat.resolve_message_id(target_message_id))
            .unwrap_or(target_message_id);
        let model = self.imp().list_view.model()?;

        (0..model.n_items()).find(|&i| {
            model
                .item(i)
                .and_then(|obj| obj.downcast::<model::ChatHistoryItem>().ok())
                .is_some_and(|item| item.contains_message(target_message_id))
        })
    }

    /// Distance from having the row vertically aligned as requested.
    fn alignment_delta(&self, row: &ui::ChatHistoryRow, alignment: ScrollAlignment) -> Option<f64> {
        let imp = self.imp();
        let adj = imp.list_view.vadjustment().unwrap();

        let bounds = row.compute_bounds(&*imp.list_view)?;

        // An unallocated row has a zero-sized rect: there is no valid position to
        // compute a delta from.
        if bounds.height() <= 0.0 {
            return None;
        }

        Some(compute_alignment_delta(
            bounds.y() as f64,
            bounds.height() as f64,
            adj.page_size(),
            alignment,
        ))
    }

    fn is_row_settled_at_edge(&self, row: &ui::ChatHistoryRow, alignment: ScrollAlignment) -> bool {
        let imp = self.imp();
        let adj = imp.list_view.vadjustment().unwrap();

        if !row.is_mapped() {
            return false;
        }

        let Some(bounds) = row.compute_bounds(&*imp.list_view) else {
            return false;
        };
        let height = bounds.height() as f64;
        if height <= 0.0 {
            return false;
        }
        let top = bounds.y() as f64;
        let bottom = top + height;
        let page_size = adj.page_size();

        if top >= 0.0 && bottom <= page_size {
            return true;
        }
        if top <= 2.0 && bottom >= page_size - 2.0 {
            return true;
        }
        alignment == ScrollAlignment::Top && top >= -2.0 && top < page_size
    }

    /// Moves the scroll position by the given amount, clamped to range. Returns the actual delta.
    fn scroll_by(&self, delta: f64) -> f64 {
        let adj = self.imp().list_view.vadjustment().unwrap();

        let old_value = adj.value();
        let max_value = (adj.upper() - adj.page_size()).max(adj.lower());
        adj.set_value((old_value + delta).clamp(adj.lower(), max_value));

        adj.value() - old_value
    }

    fn is_row_fully_visible(&self, row: &ui::ChatHistoryRow) -> bool {
        let imp = self.imp();
        let adj = imp.list_view.vadjustment().unwrap();

        if !row.is_mapped() {
            return false;
        }

        match row.compute_bounds(&*imp.list_view) {
            // Zero-sized rect means the row was never allocated; ignore its position
            Some(bounds) if bounds.height() > 0.0 => {
                bounds.y() >= 0.0 && (bounds.y() + bounds.height()) as f64 <= adj.page_size()
            }
            _ => false,
        }
    }

    pub(crate) fn check_and_highlight(&self, row: &ui::ChatHistoryRow) {
        let Some(target_id) = *self.imp().target_highlight_message_id.borrow() else {
            return;
        };

        // The centering loop highlights the row itself once it settles
        if self.imp().scroll_to_active.get() {
            return;
        }

        if let Some(item) = row.item() {
            if let Some(history_item) = item.downcast_ref::<model::ChatHistoryItem>() {
                if history_item.contains_message(target_id) {
                    self.imp().target_highlight_message_id.replace(None);
                    row.highlight();
                }
            }
        }
    }

    fn find_row_by_message_id(&self, target_message_id: i64) -> Option<ui::ChatHistoryRow> {
        let target_message_id = self
            .chat()
            .map(|chat| chat.resolve_message_id(target_message_id))
            .unwrap_or(target_message_id);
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
        if self.imp().thread_source.borrow().is_some() {
            return;
        }
        let generation = self.imp().pinned_generation.get().wrapping_add(1);
        self.imp().pinned_generation.set(generation);
        if let Some(topic) = self.forum_topic() {
            let chat = chat.clone();
            utils::spawn(clone!(
                #[weak(rename_to = obj)]
                self,
                async move {
                    let result = chat.get_pinned_messages_in_topic(Some(topic.topic())).await;
                    if obj.imp().pinned_generation.get() != generation
                        || obj.forum_topic().as_ref() != Some(&topic)
                    {
                        return;
                    }
                    match result {
                        Ok(messages) => {
                            let message = messages.first();
                            obj.imp()
                                .displayed_pinned_id
                                .set(message.map_or(0, |message| message.id()));
                            obj.imp()
                                .pinned_bar_revealer
                                .set_reveal_child(message.is_some());
                            if let Some(message) = message {
                                obj.imp()
                                    .pinned_title_label
                                    .set_label(&gettext("Pinned Message"));
                                obj.imp()
                                    .pinned_preview_label
                                    .set_label(&strings::message_content(message));
                                obj.imp()
                                    .unpin_message_button
                                    .set_visible(message.can_be_pinned());
                            }
                        }
                        Err(error) => log::warn!("Failed to load topic pins: {error:?}"),
                    }
                }
            ));
            return;
        }
        let pinned_message_id = chat.pinned_message_id();
        self.imp().displayed_pinned_id.set(pinned_message_id);
        if pinned_message_id > 0 {
            utils::spawn(clone!(
                #[weak(rename_to = obj)]
                self,
                #[weak]
                chat,
                async move {
                    match chat.fetch_message(pinned_message_id).await {
                        Ok(message) => {
                            // Check if the chat is still the selected one when request finishes
                            if Some(chat) == obj.chat()
                                && obj.imp().pinned_generation.get() == generation
                            {
                                let sender_name = strings::message_sender(&message.sender(), false);
                                let content_text = strings::message_content(&message)
                                    .split_whitespace()
                                    .collect::<Vec<_>>()
                                    .join(" ");
                                obj.imp()
                                    .pinned_title_label
                                    .set_label(&format!("Pinned Message from {}", sender_name));
                                obj.imp().pinned_preview_label.set_label(&content_text);
                                obj.imp().pinned_bar_revealer.set_reveal_child(true);
                                obj.imp()
                                    .unpin_message_button
                                    .set_visible(message.can_be_pinned());
                            }
                        }
                        Err(e) => {
                            log::warn!(
                                "Failed to fetch pinned message {}: {:?}",
                                pinned_message_id,
                                e
                            );
                            if Some(chat) == obj.chat()
                                && obj.imp().pinned_generation.get() == generation
                            {
                                obj.imp().pinned_bar_revealer.set_reveal_child(false);
                            }
                        }
                    }
                }
            ));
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
                if history_item.contains_message(target_message_id) {
                    return Some(row);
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
    utils::spawn(clone!(
        #[weak]
        chat,
        async move {
            op(chat.id(), chat.session_().client_().id()).await.unwrap();
        }
    ));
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

fn compute_alignment_delta(
    row_top: f64,
    row_height: f64,
    page_size: f64,
    alignment: ScrollAlignment,
) -> f64 {
    match alignment {
        ScrollAlignment::Top => row_top - UNREAD_TOP_MARGIN,
        ScrollAlignment::Center => {
            if row_height >= page_size {
                row_top
            } else {
                row_top + row_height / 2.0 - page_size / 2.0
            }
        }
    }
}

fn is_row_visible_in_viewport(top: f64, height: f64, viewport_height: f64) -> bool {
    if height <= 0.0 || viewport_height <= 0.0 {
        return false;
    }
    let bottom = top + height;
    let overlap = bottom.min(viewport_height) - top.max(0.0);
    let min_visible = (height * 0.25).min(24.0);
    overlap > 0.0 && overlap >= min_visible
}

fn collect_visible_message_ids(
    widget: &gtk::Widget,
    list_view: &gtk::ListView,
    viewport_height: f64,
    scope: &model::ChatHistoryScope,
    out: &mut Vec<i64>,
) {
    if let Ok(row) = widget.clone().downcast::<ui::ChatHistoryRow>() {
        if !row.is_mapped() || !row.is_visible() {
            return;
        }
        let Some(bounds) = row.compute_bounds(list_view) else {
            return;
        };
        let top = bounds.y() as f64;
        let height = bounds.height() as f64;
        if height <= 0.0 {
            return;
        }

        let Some(item) = row.item() else {
            return;
        };
        if let Some(history_item) = item.downcast_ref::<model::ChatHistoryItem>() {
            if !is_row_visible_in_viewport(top, height, viewport_height) {
                return;
            }
            match history_item.type_() {
                model::ChatHistoryItemType::Message(message) => {
                    if scope.contains(message) {
                        out.push(message.id());
                    }
                }
                model::ChatHistoryItemType::MediaGroup(media_group) => {
                    for message in media_group.messages() {
                        if scope.contains(&message) {
                            out.push(message.id());
                        }
                    }
                }
                model::ChatHistoryItemType::DayDivider(_) => {}
            }
        } else if let Some(sponsored) = item.downcast_ref::<model::SponsoredMessage>() {
            // TDLib requires sponsored messages to be fully shown on screen.
            if top >= 0.0 && top + height <= viewport_height {
                out.push(sponsored.message_id());
            }
        }
        return;
    }

    let mut next_child = widget.first_child();
    while let Some(child) = next_child {
        collect_visible_message_ids(&child, list_view, viewport_height, scope, out);
        next_child = child.next_sibling();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn row_visibility_excludes_offscreen_and_barely_peeking_rows() {
        assert!(!is_row_visible_in_viewport(-100.0, 60.0, 600.0));
        assert!(!is_row_visible_in_viewport(600.0, 60.0, 600.0));
        assert!(!is_row_visible_in_viewport(595.0, 60.0, 600.0));
        assert!(is_row_visible_in_viewport(580.0, 60.0, 600.0));
        assert!(is_row_visible_in_viewport(0.0, 60.0, 600.0));
        assert!(is_row_visible_in_viewport(-500.0, 2000.0, 600.0));
        assert!(!is_row_visible_in_viewport(590.0, 2000.0, 600.0));
        assert!(is_row_visible_in_viewport(570.0, 2000.0, 600.0));
        assert!(!is_row_visible_in_viewport(0.0, 0.0, 600.0));
        assert!(!is_row_visible_in_viewport(0.0, 60.0, 0.0));
    }

    #[test]
    fn top_alignment_positions_row_near_viewport_top() {
        assert_eq!(
            compute_alignment_delta(300.0, 80.0, 600.0, ScrollAlignment::Top),
            300.0 - UNREAD_TOP_MARGIN
        );
        assert_eq!(
            compute_alignment_delta(300.0, 80.0, 600.0, ScrollAlignment::Center),
            40.0
        );
        assert_eq!(
            compute_alignment_delta(120.0, 900.0, 600.0, ScrollAlignment::Center),
            120.0
        );
    }
}
