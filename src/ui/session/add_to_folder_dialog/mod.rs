mod row;

use std::cell::OnceCell;

use adw::prelude::*;
use adw::subclass::prelude::*;
use glib::clone;
use gtk::gio;
use gtk::glib;
use gtk::prelude::*;
use gtk::CompositeTemplate;

pub(crate) use self::row::Row;
use crate::model;
use crate::utils;

mod imp {
    use super::*;

    #[derive(Debug, Default, CompositeTemplate)]
    #[template(resource = "/app/drey/paper-plane/ui/session/add_to_folder_dialog/mod.ui")]
    pub(crate) struct AddToFolderDialog {
        pub(super) chat: OnceCell<model::Chat>,
        #[template_child]
        pub(super) selection: TemplateChild<gtk::NoSelection>,
        #[template_child]
        pub(super) list_view: TemplateChild<gtk::ListView>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for AddToFolderDialog {
        const NAME: &'static str = "PaplAddToFolderDialog";
        type Type = super::AddToFolderDialog;
        type ParentType = adw::Dialog;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
            klass.bind_template_callbacks();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for AddToFolderDialog {
        fn constructed(&self) {
            self.parent_constructed();

            let factory = gtk::SignalListItemFactory::new();
            factory.connect_setup(move |_, list_item| {
                let row = super::Row::new();
                list_item
                    .downcast_ref::<gtk::ListItem>()
                    .unwrap()
                    .set_child(Some(&row));
            });
            factory.connect_bind(move |_, list_item| {
                let list_item = list_item.downcast_ref::<gtk::ListItem>().unwrap();
                let chat_list = list_item.item().and_downcast::<model::ChatList>().unwrap();
                let row = list_item.child().and_downcast::<super::Row>().unwrap();
                row.set_chat_list(Some(&chat_list));
            });

            self.list_view.set_factory(Some(&factory));
        }
    }
    impl WidgetImpl for AddToFolderDialog {}
    impl AdwDialogImpl for AddToFolderDialog {}

    #[gtk::template_callbacks]
    impl AddToFolderDialog {
        #[template_callback]
        fn list_activate(&self, pos: u32) {
            let obj = self.obj();
            let chat_list = self
                .list_view
                .model()
                .and_then(|model| model.item(pos))
                .and_downcast::<model::ChatList>()
                .unwrap();

            obj.add_chat_to_folder(chat_list);
        }
    }
}

glib::wrapper! {
    pub(crate) struct AddToFolderDialog(ObjectSubclass<imp::AddToFolderDialog>)
        @extends gtk::Widget, adw::Dialog,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::ShortcutManager;
}

impl AddToFolderDialog {
    pub(crate) fn new(chat: &model::Chat) -> Self {
        let obj: Self = glib::Object::new();
        obj.imp().chat.set(chat.clone()).unwrap();

        let list = gio::ListStore::new::<model::ChatList>();
        let folders = chat.session_().chat_folder_list();
        list.splice(
            0,
            0,
            &(0..folders.n_items())
                .filter_map(|i| folders.item(i))
                .filter_map(|item| item.downcast::<model::ChatList>().ok())
                .filter(|chat_list| chat_list.list_type().chat_folder_id().is_some())
                .collect::<Vec<_>>(),
        );

        obj.imp().selection.set_model(Some(&list));

        obj
    }

    fn add_chat_to_folder(&self, chat_list: model::ChatList) {
        let chat = self.imp().chat.get().unwrap().clone();
        let chat_folder_id = chat_list.list_type().chat_folder_id().unwrap();

        utils::spawn(clone!(
            #[weak(rename_to = obj)]
            self,
            async move {
                let result = tdlib::functions::add_chat_to_list(
                    chat.id(),
                    tdlib::enums::ChatList::Folder(tdlib::types::ChatListFolder { chat_folder_id }),
                    chat.session_().client_().id(),
                )
                .await;

                match result {
                    Ok(_) => {
                        obj.close();
                    }
                    Err(e) => utils::show_toast(&obj, e.message),
                }
            }
        ));
    }
}
