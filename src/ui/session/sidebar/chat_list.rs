use std::cell::Cell;
use std::cell::RefCell;
use std::time::Duration;

use glib::clone;
use glib::Properties;
use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::CompositeTemplate;

use crate::model;
use crate::ui;
use crate::utils;

mod imp {
    use super::*;

    #[derive(Debug, Default, Properties, CompositeTemplate)]
    #[properties(wrapper_type = super::ChatList)]
    #[template(resource = "/app/drey/paper-plane/ui/session/sidebar/chat_list.ui")]
    pub(crate) struct ChatList {
        pub(super) marked_as_unread_handler_id: RefCell<Option<glib::SignalHandlerId>>,
        pub(super) chat_list_loading_handler:
            RefCell<Option<(model::ChatList, glib::SignalHandlerId)>>,
        pub(super) pending_load_check: RefCell<Option<glib::SourceId>>,
        #[property(get, set = Self::set_selected_chat, nullable, explicit_notify)]
        pub(super) selected_chat: glib::WeakRef<model::Chat>,
        #[property(get, set)]
        pub(super) chat_list: glib::WeakRef<model::ChatList>,
        #[property(get, set)]
        pub(super) compact: Cell<bool>,
        #[template_child]
        pub(super) scrolled_window: TemplateChild<gtk::ScrolledWindow>,
        #[template_child]
        pub(super) selection: TemplateChild<ui::SidebarSelection>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for ChatList {
        const NAME: &'static str = "PaplSidebarChatList";
        type Type = super::ChatList;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
            klass.bind_template_callbacks();
            klass.set_css_name("chatlist");
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for ChatList {
        fn properties() -> &'static [glib::ParamSpec] {
            Self::derived_properties()
        }

        fn set_property(&self, id: usize, value: &glib::Value, pspec: &glib::ParamSpec) {
            self.derived_set_property(id, value, pspec)
        }

        fn property(&self, id: usize, pspec: &glib::ParamSpec) -> glib::Value {
            self.derived_property(id, pspec)
        }

        fn constructed(&self) {
            self.parent_constructed();

            let obj = &*self.obj();
            let vadj = self.scrolled_window.vadjustment();
            vadj.connect_value_changed(clone!(
                #[weak]
                obj,
                move |_| {
                    obj.maybe_load_more(true);
                }
            ));
            vadj.connect_changed(clone!(
                #[weak]
                obj,
                move |_| {
                    obj.schedule_load_check(false, None);
                }
            ));
            self.scrolled_window.connect_edge_reached(clone!(
                #[weak]
                obj,
                move |_, edge| {
                    if edge == gtk::PositionType::Bottom {
                        obj.maybe_load_more(true);
                    }
                }
            ));
        }

        fn dispose(&self) {
            if let Some(source_id) = self.pending_load_check.take() {
                source_id.remove();
            }
            if let Some((chat_list, handler_id)) = self.chat_list_loading_handler.take() {
                chat_list.disconnect(handler_id);
            }
            if let Some(handler_id) = self.marked_as_unread_handler_id.take() {
                if let Some(chat) = self.selected_chat.upgrade() {
                    chat.disconnect(handler_id);
                }
            }
            utils::unparent_children(&*self.obj());
        }
    }

    impl WidgetImpl for ChatList {
        fn map(&self) {
            self.parent_map();
            self.obj().maybe_load_more(true);
        }
    }

    #[gtk::template_callbacks]
    impl ChatList {
        pub(crate) fn set_selected_chat(&self, selected_chat: Option<&model::Chat>) {
            let obj = &*self.obj();
            if obj.selected_chat().as_ref() == selected_chat {
                return;
            }

            if let Some(handler_id) = self.marked_as_unread_handler_id.take() {
                if let Some(chat) = obj.selected_chat() {
                    chat.disconnect(handler_id);
                }
            }

            match selected_chat {
                Some(chat) => {
                    let handler_id = chat.connect_notify_local(
                        Some("is-marked-as-unread"),
                        clone!(
                            #[weak(rename_to = obj)]
                            self,
                            move |chat, _| {
                                if chat.is_marked_as_unread() {
                                    if let Some(session) = obj
                                        .obj()
                                        .ancestor(ui::Session::static_type())
                                        .and_downcast::<ui::Session>()
                                    {
                                        session.close_chat(chat);
                                    } else {
                                        obj.set_selected_chat(None);
                                    }
                                }
                            }
                        ),
                    );
                    self.marked_as_unread_handler_id.replace(Some(handler_id));

                    self.selection.set_selected_chat(Some(chat));

                    if chat.is_marked_as_unread() {
                        utils::spawn(clone!(
                            #[weak]
                            chat,
                            async move {
                                if let Err(e) = chat.mark_as_read().await {
                                    log::warn!("Error on toggling chat's unread state: {e:?}");
                                }
                            }
                        ));
                    }
                }
                None => self.selection.set_selected_chat(None),
            }

            self.selected_chat.set(selected_chat);

            obj.notify_selected_chat();
        }

        #[template_callback]
        fn on_notify_chat_list(&self) {
            let obj = self.obj();
            if let Some(source_id) = self.pending_load_check.take() {
                source_id.remove();
            }
            if let Some((old_list, handler_id)) = self.chat_list_loading_handler.take() {
                old_list.disconnect(handler_id);
            }

            self.selection
                .set_selected_chat(obj.selected_chat().as_ref());
            self.scrolled_window.vadjustment().set_value(0.0);

            if let Some(chat_list) = obj.chat_list() {
                let handler_id = chat_list.connect_is_loading_notify(clone!(
                    #[weak]
                    obj,
                    move |chat_list| {
                        if !chat_list.is_loading()
                            && !chat_list.is_fully_loaded()
                            && !chat_list.last_load_failed()
                        {
                            let delay = if chat_list.last_load_added_items() {
                                None
                            } else {
                                Some(Duration::from_millis(150))
                            };
                            obj.schedule_load_check(false, delay);
                        }
                    }
                ));
                self.chat_list_loading_handler
                    .replace(Some((chat_list, handler_id)));

                obj.maybe_load_more(true);
            }
        }

        #[template_callback]
        fn list_activate(&self, pos: u32) {
            let obj = &*self.obj();
            self.selection.set_selected_position(pos);

            if let Some(chat) = self.selection.selected_chat() {
                utils::ancestor::<_, ui::Session>(obj).activate_chat(&chat);
            }
            obj.activate_action("navigation.push", Some(&"content".to_variant()))
                .unwrap();
        }
    }
}

glib::wrapper! {
    pub(crate) struct ChatList(ObjectSubclass<imp::ChatList>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl ChatList {
    fn schedule_load_check(&self, user_initiated: bool, delay: Option<Duration>) {
        if !self.is_mapped() {
            return;
        }
        let imp = self.imp();
        if delay.is_some() {
            if let Some(old_id) = imp.pending_load_check.take() {
                old_id.remove();
            }
        } else if imp.pending_load_check.borrow().is_some() {
            return;
        }

        let callback = clone!(
            #[weak(rename_to = obj)]
            self,
            move || {
                obj.imp().pending_load_check.take();
                obj.maybe_load_more(user_initiated);
            }
        );

        let source_id = match delay {
            Some(duration) => glib::timeout_add_local_once(duration, callback),
            None => glib::idle_add_local_once(callback),
        };
        imp.pending_load_check.replace(Some(source_id));
    }

    fn maybe_load_more(&self, user_initiated: bool) {
        if !self.is_mapped() {
            return;
        }
        let Some(chat_list) = self.chat_list() else {
            return;
        };
        if chat_list.is_fully_loaded() || chat_list.is_loading() {
            return;
        }
        if !user_initiated && chat_list.last_load_failed() {
            return;
        }

        let adj = self.imp().scrolled_window.vadjustment();
        let page_size = adj.page_size();
        let upper = adj.upper();
        let value = adj.value();

        let needs_more = if page_size <= 0.0 {
            chat_list.len() < model::ChatList::INITIAL_LOAD_LIMIT as u32
        } else {
            let threshold = (page_size * 0.5).max(300.0);
            upper <= page_size || value + page_size >= upper - threshold
        };

        if !needs_more {
            return;
        }

        utils::spawn(clone!(
            #[weak]
            chat_list,
            async move {
                let _ = chat_list.load_more(model::ChatList::PAGE_LOAD_LIMIT).await;
            }
        ));
    }
}
