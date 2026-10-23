use std::cell::RefCell;
use std::sync::OnceLock;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::gettext;
use glib::subclass::Signal;
use gtk::glib;
use gtk::CompositeTemplate;

use super::ForumTopicRow;
use crate::model;

mod imp {
    use super::*;

    #[derive(Debug, Default, CompositeTemplate)]
    #[template(resource = "/app/drey/paper-plane/ui/session/sidebar/forum_topics.ui")]
    pub(crate) struct ForumTopics {
        pub(super) model: RefCell<Option<model::ForumTopicList>>,
        pub(super) selected: RefCell<Option<model::ForumTopic>>,
        pub(super) handlers: RefCell<Vec<glib::SignalHandlerId>>,
        pub(super) items_handler: RefCell<Option<glib::SignalHandlerId>>,
        #[template_child]
        pub(super) stack: TemplateChild<gtk::Stack>,
        #[template_child]
        pub(super) status: TemplateChild<adw::StatusPage>,
        #[template_child]
        pub(super) list_view: TemplateChild<gtk::ListView>,
        #[template_child]
        pub(super) selection: TemplateChild<gtk::SingleSelection>,
        #[template_child]
        pub(super) scrolled_window: TemplateChild<gtk::ScrolledWindow>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for ForumTopics {
        const NAME: &'static str = "PaplForumTopics";
        type Type = super::ForumTopics;
        type ParentType = adw::Bin;
        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
        }
        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for ForumTopics {
        fn signals() -> &'static [Signal] {
            static SIGNALS: OnceLock<Vec<Signal>> = OnceLock::new();
            SIGNALS.get_or_init(|| {
                vec![Signal::builder("topic-activated")
                    .param_types([model::ForumTopic::static_type()])
                    .build()]
            })
        }

        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();
            let factory = gtk::SignalListItemFactory::new();
            factory.connect_setup(|_, item| {
                let item = item.downcast_ref::<gtk::ListItem>().unwrap();
                item.set_selectable(false);
                item.set_child(Some(&ForumTopicRow::new()));
            });
            factory.connect_bind(|_, item| {
                let item = item.downcast_ref::<gtk::ListItem>().unwrap();
                let row = item.child().and_downcast::<ForumTopicRow>().unwrap();
                row.set_topic(item.item().and_downcast::<model::ForumTopic>().as_ref());
            });
            factory.connect_unbind(|_, item| {
                item.downcast_ref::<gtk::ListItem>()
                    .unwrap()
                    .child()
                    .and_downcast::<ForumTopicRow>()
                    .unwrap()
                    .set_topic(None);
            });
            self.list_view.set_factory(Some(&factory));
            self.list_view.connect_activate(glib::clone!(
                #[weak]
                obj,
                move |_, position| {
                    if let Some(topic) = obj
                        .imp()
                        .selection
                        .item(position)
                        .and_downcast::<model::ForumTopic>()
                    {
                        obj.select(Some(&topic));
                        obj.emit_by_name::<()>("topic-activated", &[&topic]);
                    }
                }
            ));
            self.scrolled_window.connect_edge_reached(glib::clone!(
                #[weak]
                obj,
                move |_, edge| {
                    if edge == gtk::PositionType::Bottom {
                        obj.load(false);
                    }
                }
            ));
        }

        fn dispose(&self) {
            self.obj().disconnect_model();
        }
    }
    impl WidgetImpl for ForumTopics {}
    impl BinImpl for ForumTopics {}
}

glib::wrapper! {
    pub(crate) struct ForumTopics(ObjectSubclass<imp::ForumTopics>)
        @extends gtk::Widget, adw::Bin,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl ForumTopics {
    pub(crate) fn new() -> Self {
        glib::Object::new()
    }

    fn disconnect_model(&self) {
        if let Some(model) = self.imp().model.take() {
            for handler in self.imp().handlers.take() {
                model.disconnect(handler);
            }
            if let Some(handler) = self.imp().items_handler.take() {
                model.topics().disconnect(handler);
            }
        }
    }

    pub(crate) fn set_chat(&self, chat: &model::Chat) {
        let model = chat.forum_topics();
        if self.imp().model.borrow().as_ref() == Some(&model) {
            return;
        }

        self.disconnect_model();
        self.imp().selection.set_model(Some(&model.topics()));
        self.imp().selected.take();
        self.imp().model.replace(Some(model.clone()));
        let handler = model.connect_notify_local(
            None,
            glib::clone!(
                #[weak(rename_to = obj)]
                self,
                move |_, _| obj.update()
            ),
        );
        self.imp().handlers.borrow_mut().push(handler);
        let handler = model.topics().connect_items_changed(glib::clone!(
            #[weak(rename_to = obj)]
            self,
            move |_, _, _, _| {
                let selected = obj.imp().selected.borrow().clone();
                obj.select(selected.as_ref());
                obj.update();
            }
        ));
        self.imp().items_handler.replace(Some(handler));
        self.update();
    }

    pub(crate) fn select(&self, topic: Option<&model::ForumTopic>) {
        self.imp().selected.replace(topic.cloned());
        let position = topic
            .and_then(|topic| {
                self.imp()
                    .selection
                    .model()?
                    .iter::<model::ForumTopic>()
                    .flatten()
                    .position(|item| item == *topic)
            })
            .map(|position| position as u32)
            .unwrap_or(gtk::INVALID_LIST_POSITION);
        self.imp().selection.set_selected(position);
    }

    pub(crate) fn load(&self, reset: bool) {
        if let Some(model) = self.imp().model.borrow().clone() {
            glib::spawn_future_local(async move {
                model.load(reset).await;
            });
        }
    }

    pub(crate) fn connect_topic_activated<F: Fn(&Self, model::ForumTopic) + 'static>(
        &self,
        f: F,
    ) -> glib::SignalHandlerId {
        self.connect_local("topic-activated", false, move |values| {
            f(&values[0].get::<Self>().unwrap(), values[1].get().unwrap());
            None
        })
    }

    fn update(&self) {
        let imp = self.imp();
        let Some(model) = imp.model.borrow().clone() else {
            return;
        };
        let empty = model.topics().n_items() == 0;
        imp.stack.set_visible_child(if empty {
            imp.status.upcast_ref::<gtk::Widget>()
        } else {
            imp.scrolled_window.upcast_ref::<gtk::Widget>()
        });
        imp.status.set_title(&if model.loading() {
            gettext("Loading topics…")
        } else if !model.error().is_empty() {
            gettext("Could not load topics")
        } else {
            gettext("No Topics")
        });
    }
}
