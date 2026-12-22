mod cell;
mod file_row;
mod mosaic;

use std::cell::RefCell;
use std::sync::OnceLock;

use adw::prelude::*;
use glib::clone;
use gtk::glib;
use gtk::subclass::prelude::*;
use gtk::CompositeTemplate;

pub(crate) use self::cell::AlbumCell;
pub(crate) use self::file_row::AlbumFileRow;
pub(crate) use self::mosaic::AlbumMosaic;
use crate::model;
use crate::ui;
use crate::ui::MessageBaseExt;

mod imp {
    use super::*;

    #[derive(Debug, Default, CompositeTemplate)]
    #[template(
        resource = "/app/drey/paper-plane/ui/session/content/message_row/media_group/mod.ui"
    )]
    pub(crate) struct MessageMediaGroup {
        pub(super) media_group: glib::WeakRef<model::MediaGroup>,
        pub(super) handler_id: RefCell<Option<glib::SignalHandlerId>>,
        pub(super) content_handlers: RefCell<Vec<(model::Message, glib::SignalHandlerId)>>,
        pub(super) children: RefCell<Vec<(model::Message, gtk::Widget)>>,
        #[template_child]
        pub(super) message_bubble: TemplateChild<ui::MessageBubble>,
        #[template_child]
        pub(super) content_bin: TemplateChild<adw::Bin>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for MessageMediaGroup {
        const NAME: &'static str = "PaplMessageMediaGroup";
        type Type = super::MessageMediaGroup;
        type ParentType = ui::MessageBase;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for MessageMediaGroup {
        fn properties() -> &'static [glib::ParamSpec] {
            static PROPERTIES: OnceLock<Vec<glib::ParamSpec>> = OnceLock::new();
            PROPERTIES.get_or_init(|| {
                vec![
                    glib::ParamSpecObject::builder::<model::MediaGroup>("message")
                        .explicit_notify()
                        .build(),
                ]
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
                "message" => self.media_group.upgrade().to_value(),
                _ => unimplemented!(),
            }
        }

        fn dispose(&self) {
            self.obj().disconnect_content_handlers();
            self.children.borrow_mut().clear();
            if let Some(group) = self.media_group.upgrade() {
                if let Some(handler) = self.handler_id.take() {
                    group.disconnect(handler);
                }
            }
        }
    }

    impl WidgetImpl for MessageMediaGroup {}
    impl ui::MessageBaseImpl for MessageMediaGroup {}
}

glib::wrapper! {
    pub(crate) struct MessageMediaGroup(ObjectSubclass<imp::MessageMediaGroup>)
        @extends gtk::Widget, ui::MessageBase,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl ui::MessageBaseExt for MessageMediaGroup {
    type Message = model::MediaGroup;

    fn set_message(&self, media_group: &Self::Message) {
        let imp = self.imp();

        if imp.media_group.upgrade().as_ref() == Some(media_group) {
            return;
        }

        if let Some(old_group) = imp.media_group.upgrade() {
            if let Some(handler_id) = imp.handler_id.take() {
                old_group.disconnect(handler_id);
            }
        }

        imp.media_group.set(Some(media_group));

        // The bubble draws the sender, reply and indicators off the album's
        // oldest message, matching the order the messages were sent in.
        imp.message_bubble
            .update_from_message(&media_group.oldest_message(), false);
        imp.message_bubble
            .set_comments_item(media_group.upcast_ref());

        let handler_id = media_group.connect_messages_changed(clone!(
            #[weak(rename_to = obj)]
            self,
            move |group| {
                obj.rebuild(group);
            }
        ));
        imp.handler_id.replace(Some(handler_id));

        self.rebuild(media_group);

        self.notify("message");
    }
}

impl MessageMediaGroup {
    fn disconnect_content_handlers(&self) {
        for (message, handler) in self.imp().content_handlers.take() {
            message.disconnect(handler);
        }
    }

    fn rebuild(&self, media_group: &model::MediaGroup) {
        let imp = self.imp();
        let messages = media_group.messages();
        if messages.is_empty() {
            self.disconnect_content_handlers();
            imp.children.borrow_mut().clear();
            imp.content_bin.set_child(gtk::Widget::NONE);
            return;
        }
        imp.message_bubble
            .update_from_message(&media_group.oldest_message(), false);
        imp.message_bubble
            .set_comments_item(media_group.upcast_ref());
        self.disconnect_content_handlers();
        for message in &messages {
            let handler = message.connect_content_notify(clone!(
                #[weak(rename_to = obj)]
                self,
                move |_| {
                    if let Some(group) = obj.imp().media_group.upgrade() {
                        obj.rebuild(&group);
                    }
                }
            ));
            imp.content_handlers
                .borrow_mut()
                .push((message.clone(), handler));
        }

        let is_visual = messages.first().is_some_and(|message| {
            matches!(
                message.content().0,
                tdlib::enums::MessageContent::MessagePhoto(_)
                    | tdlib::enums::MessageContent::MessageVideo(_)
                    | tdlib::enums::MessageContent::MessageAnimation(_)
            )
        });

        let mut old_children = imp.children.take();
        let container: gtk::Widget = if is_visual {
            imp.message_bubble.add_css_class("media");
            imp.message_bubble.remove_css_class("document");
            if let Some(mosaic) = imp.content_bin.child().and_downcast::<AlbumMosaic>() {
                mosaic.upcast()
            } else {
                old_children.clear();
                let mosaic = AlbumMosaic::new();
                imp.content_bin.set_child(Some(&mosaic));
                mosaic.upcast()
            }
        } else {
            imp.message_bubble.remove_css_class("media");
            imp.message_bubble.add_css_class("document");
            if let Some(list) = imp.content_bin.child().and_downcast::<gtk::Box>() {
                list.upcast()
            } else {
                old_children.clear();
                let list = gtk::Box::builder()
                    .orientation(gtk::Orientation::Vertical)
                    .build();
                list.add_css_class("album-files");
                imp.content_bin.set_child(Some(&list));
                list.upcast()
            }
        };
        let mut children = Vec::new();
        let mut previous: Option<gtk::Widget> = None;
        for message in messages {
            let child = if let Some(index) = old_children
                .iter()
                .position(|(member, _)| member == &message)
            {
                old_children.remove(index).1
            } else if is_visual {
                let cell = AlbumCell::new();
                cell.set_message(&message);
                cell.upcast()
            } else {
                let row = AlbumFileRow::new();
                row.set_message(&message);
                row.upcast()
            };
            if let Some(list) = container.downcast_ref::<gtk::Box>() {
                if child.parent().is_none() {
                    list.append(&child);
                }
                list.reorder_child_after(&child, previous.as_ref());
            } else {
                child.insert_after(&container, previous.as_ref());
            }
            previous = Some(child.clone());
            children.push((message, child));
        }
        for (_, child) in old_children {
            if let Some(list) = container.downcast_ref::<gtk::Box>() {
                list.remove(&child);
            } else {
                child.unparent();
            }
        }
        container.queue_resize();
        imp.children.replace(children);

        self.update_caption(media_group);
    }

    fn update_caption(&self, media_group: &model::MediaGroup) {
        let caption = media_group
            .messages()
            .iter()
            .find_map(|message| {
                let text = message_caption(message);
                (!text.text.is_empty()).then_some(text)
            })
            .unwrap_or_default();
        self.imp().message_bubble.set_formatted_text(caption);
    }
}

fn message_caption(message: &model::Message) -> tdlib::types::FormattedText {
    use tdlib::enums::MessageContent::*;

    match message.content().0 {
        MessagePhoto(data) => data.caption,
        MessageVideo(data) => data.caption,
        MessageAnimation(data) => data.caption,
        MessageAudio(data) => data.caption,
        MessageDocument(data) => data.caption,
        _ => tdlib::types::FormattedText {
            text: String::new(),
            entities: vec![],
        },
    }
}
