use std::cell::RefCell;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::gettext;
use gettextrs::ngettext;
use glib::clone;
use gtk::glib;
use gtk::CompositeTemplate;

use crate::model;
use crate::ui;

mod imp {
    use super::*;

    #[derive(Debug, Default, CompositeTemplate)]
    #[template(resource = "/app/drey/paper-plane/ui/session/content/message_row/comments.ui")]
    pub(crate) struct MessageComments {
        pub(super) item: RefCell<Option<glib::Object>>,
        pub(super) target: RefCell<Option<model::Message>>,
        pub(super) handlers: RefCell<Vec<(glib::Object, glib::SignalHandlerId)>>,
        #[template_child]
        pub(super) button: TemplateChild<gtk::Button>,
        #[template_child]
        pub(super) avatars: TemplateChild<gtk::Box>,
        #[template_child]
        pub(super) label: TemplateChild<gtk::Label>,
        #[template_child]
        pub(super) unread: TemplateChild<gtk::Label>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for MessageComments {
        const NAME: &'static str = "PaplMessageComments";
        type Type = super::MessageComments;
        type ParentType = adw::Bin;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for MessageComments {
        fn constructed(&self) {
            self.parent_constructed();
            self.button.connect_clicked(clone!(
                #[weak(rename_to = imp)]
                self,
                move |_| {
                    let obj = imp.obj();
                    let Some(message) = imp.target.borrow().clone() else {
                        return;
                    };
                    if let Some(session) = obj
                        .ancestor(ui::Session::static_type())
                        .and_downcast::<ui::Session>()
                    {
                        session.open_comments(&message);
                    }
                }
            ));
        }

        fn dispose(&self) {
            self.obj().disconnect_item();
        }
    }

    impl WidgetImpl for MessageComments {}
    impl BinImpl for MessageComments {}
}

glib::wrapper! {
    pub(crate) struct MessageComments(ObjectSubclass<imp::MessageComments>)
        @extends gtk::Widget, adw::Bin,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl MessageComments {
    pub(crate) fn clear(&self) {
        self.disconnect_item();
        self.set_visible(false);
    }

    pub(crate) fn set_item(&self, item: &glib::Object) {
        self.disconnect_item();
        self.imp().item.replace(Some(item.clone()));
        if let Some(group) = item.downcast_ref::<model::MediaGroup>() {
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
                        if matches!(pspec.name(), "can-get-message-thread" | "is-channel-post") {
                            obj.refresh();
                        }
                    }
                ),
            );
            self.imp()
                .handlers
                .borrow_mut()
                .push((message.clone().upcast(), handler));
            let info = message.interaction_info();
            let handler = info.connect_reply_info_notify(clone!(
                #[weak(rename_to = obj)]
                self,
                move |_| obj.refresh()
            ));
            self.imp()
                .handlers
                .borrow_mut()
                .push((info.upcast(), handler));
        }
        self.refresh();
    }

    fn disconnect_item(&self) {
        for (object, handler) in self.imp().handlers.take() {
            object.disconnect(handler);
        }
        self.imp().item.take();
        self.imp().target.take();
    }

    fn messages(&self) -> Vec<model::Message> {
        match self.imp().item.borrow().as_ref() {
            Some(item) => item
                .downcast_ref::<model::Message>()
                .map(|message| vec![message.clone()])
                .or_else(|| {
                    item.downcast_ref::<model::MediaGroup>()
                        .map(|group| group.messages())
                })
                .unwrap_or_default(),
            None => Vec::new(),
        }
    }

    fn refresh(&self) {
        let imp = self.imp();
        let target = self
            .messages()
            .into_iter()
            .find(|message| message.is_channel_post() && message.can_get_message_thread());
        self.set_visible(target.is_some());
        imp.target.replace(target.clone());
        while let Some(child) = imp.avatars.first_child() {
            imp.avatars.remove(&child);
        }
        let Some(message) = target else { return };
        let info = message.interaction_info().reply_info().map(|info| info.0);
        let count = info
            .as_ref()
            .map(|info| info.reply_count.max(0) as u32)
            .unwrap_or(0);
        let label = if count == 0 {
            gettext("Leave a comment")
        } else {
            ngettext("{} comment", "{} comments", count).replace("{}", &count.to_string())
        };
        imp.label.set_label(&label);
        imp.button.set_tooltip_text(Some(&label));
        imp.unread.set_visible(
            info.as_ref()
                .is_some_and(|info| info.last_message_id > info.last_read_inbox_message_id),
        );
        let session = message.chat_().session_();
        for sender in info
            .into_iter()
            .flat_map(|info| info.recent_replier_ids)
            .take(3)
        {
            let item: Option<glib::Object> = match sender {
                tdlib::enums::MessageSender::User(data) => {
                    Some(session.user(data.user_id).upcast())
                }
                tdlib::enums::MessageSender::Chat(data) => {
                    session.try_chat(data.chat_id).map(|chat| chat.upcast())
                }
            };
            if let Some(item) = item {
                let avatar = ui::Avatar::new();
                avatar.set_size(20);
                avatar.set_item(Some(item));
                imp.avatars.append(&avatar);
            }
        }
    }
}
