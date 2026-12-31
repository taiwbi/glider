use std::cell::Cell;
use std::cell::RefCell;
use std::cell::RefMut;
use std::collections::BTreeMap;
use std::sync::OnceLock;

use gettextrs::gettext;
use glib::clone;
use glib::Properties;
use gtk::gio;
use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;

use crate::model;
use crate::types::ChatId;
use crate::utils;

#[derive(Debug, Default, Clone, Copy, PartialEq, glib::Enum)]
#[enum_type(name = "ChatListType")]
pub(crate) enum ChatListType {
    #[default]
    Main,
    Archive,
    Folder,
}
impl From<ChatListType> for Option<tdlib::enums::ChatList> {
    fn from(list_type: ChatListType) -> Self {
        match list_type {
            ChatListType::Main => None,
            ChatListType::Archive => Some(tdlib::enums::ChatList::Archive),
            ChatListType::Folder => Some(tdlib::enums::ChatList::Folder(
                tdlib::types::ChatListFolder { chat_folder_id: 0 },
            )),
        }
    }
}

mod imp {
    use super::*;

    #[derive(Debug, Properties, Default)]
    #[properties(wrapper_type = super::ChatList)]
    pub(crate) struct ChatList {
        // order -> item
        pub(super) list: RefCell<BTreeMap<i64, model::ChatListItem>>,
        pub(super) is_fully_loaded: Cell<bool>,
        pub(super) last_load_failed: Cell<bool>,
        pub(super) last_load_added_items: Cell<bool>,
        #[property(get)]
        pub(super) is_loading: Cell<bool>,
        #[property(get, set, construct_only)]
        pub(super) session: glib::WeakRef<model::ClientStateSession>,
        #[property(get, set, construct_only)]
        pub(super) list_type: RefCell<model::BoxedChatListType>,
        #[property(get, set)]
        pub(super) icon: RefCell<String>,
        #[property(get, set)]
        pub(super) title: RefCell<String>,
        #[property(get, set)]
        pub(super) unread_chat_count: Cell<i32>,
        #[property(get, set)]
        pub(super) unread_message_count: Cell<i32>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for ChatList {
        const NAME: &'static str = "ChatList";
        type Type = super::ChatList;
        type Interfaces = (gio::ListModel,);
    }

    impl ObjectImpl for ChatList {
        fn properties() -> &'static [glib::ParamSpec] {
            static PROPERTIES: OnceLock<Vec<glib::ParamSpec>> = OnceLock::new();
            PROPERTIES.get_or_init(|| {
                Self::derived_properties()
                    .iter()
                    .cloned()
                    .chain(Some(
                        glib::ParamSpecUInt::builder("len").read_only().build(),
                    ))
                    .collect::<Vec<_>>()
            })
        }

        fn set_property(&self, id: usize, value: &glib::Value, pspec: &glib::ParamSpec) {
            self.derived_set_property(id, value, pspec)
        }

        fn property(&self, id: usize, pspec: &glib::ParamSpec) -> glib::Value {
            match pspec.name() {
                "len" => self.obj().len().to_value(),
                _ => self.derived_property(id, pspec),
            }
        }

        fn constructed(&self) {
            self.parent_constructed();
            self.obj()
                .connect_items_changed(|obj, _, _, _| obj.notify("len"));
        }
    }

    impl ListModelImpl for ChatList {
        fn item_type(&self) -> glib::Type {
            model::ChatListItem::static_type()
        }

        fn n_items(&self) -> u32 {
            self.list.borrow().len() as u32
        }

        fn item(&self, position: u32) -> Option<glib::Object> {
            self.list
                .borrow()
                .iter()
                .nth(position as usize)
                .map(|(_, c)| c.upcast_ref())
                .cloned()
        }
    }
}

glib::wrapper! {
    pub(crate) struct ChatList(ObjectSubclass<imp::ChatList>)
        @implements gio::ListModel;
}

impl ChatList {
    pub(crate) const INITIAL_LOAD_LIMIT: i32 = 30;
    pub(crate) const PAGE_LOAD_LIMIT: i32 = 30;

    pub(crate) fn new(
        session: &model::ClientStateSession,
        list_type: tdlib::enums::ChatList,
    ) -> Self {
        glib::Object::builder()
            .property("session", session)
            .property("list-type", model::BoxedChatListType(list_type))
            .build()
    }

    pub(crate) fn len(&self) -> u32 {
        self.n_items()
    }

    pub(crate) fn session_(&self) -> model::ClientStateSession {
        self.session().unwrap()
    }

    pub(crate) fn is_fully_loaded(&self) -> bool {
        self.imp().is_fully_loaded.get()
    }

    pub(crate) fn last_load_failed(&self) -> bool {
        self.imp().last_load_failed.get()
    }

    pub(crate) fn last_load_added_items(&self) -> bool {
        self.imp().last_load_added_items.get()
    }

    /// Loads at most one page of chats from TDLib for this chat list.
    ///
    /// Returns `Ok(true)` if TDLib loaded a batch and more chats may still exist,
    /// `Ok(false)` if this list is already loading or fully loaded (404), or
    /// `Err` if TDLib returned another error.
    pub(crate) async fn load_more(&self, limit: i32) -> Result<bool, tdlib::types::Error> {
        let imp = self.imp();
        if imp.is_fully_loaded.get() || imp.is_loading.get() {
            return Ok(false);
        }

        let Some(session) = self.session() else {
            return Ok(false);
        };
        let client_id = session.client_().id();
        let len_before = self.len();

        imp.is_loading.set(true);
        self.notify_is_loading();

        let result =
            tdlib::functions::load_chats(Some(self.list_type().0), limit, client_id).await;

        let added = self.len() > len_before;
        imp.last_load_added_items.set(added);

        match result {
            Ok(()) => {
                imp.last_load_failed.set(false);
                imp.is_loading.set(false);
                self.notify_is_loading();
                Ok(true)
            }
            Err(err) if err.code == 404 => {
                // Error 404 means that all chats have been loaded
                imp.last_load_failed.set(false);
                imp.is_fully_loaded.set(true);
                imp.is_loading.set(false);
                self.notify_is_loading();
                Ok(false)
            }
            Err(err) => {
                imp.last_load_failed.set(true);
                imp.is_loading.set(false);
                self.notify_is_loading();
                log::error!(
                    "Received an error for LoadChats ({:?}): {} {}",
                    self.list_type().0,
                    err.code,
                    err.message
                );
                Err(err)
            }
        }
    }

    pub(crate) fn update_chat_position(
        &self,
        chat: &model::Chat,
        position: &tdlib::types::ChatPosition,
    ) {
        let imp = self.imp();
        let mut list = imp.list.borrow_mut();

        match find_chat_item_position(&list, chat.id()) {
            Some((old_pos, old_order)) => {
                let item = list.remove(&old_order).unwrap();

                drop(list);
                self.items_changed(old_pos as u32, 1, 0);

                if position.order != 0 {
                    item.update(position);

                    self.insert_item(imp.list.borrow_mut(), item, position.order);
                } else if matches!(self.list_type().0, tdlib::enums::ChatList::Archive)
                    && self.len() == 0
                    && !self.is_fully_loaded()
                    && !self.is_loading()
                {
                    // Probe for another archived chat so the Archive button stays
                    // visible if only the top probed chat was unarchived.
                    utils::spawn(clone!(
                        #[weak(rename_to = obj)]
                        self,
                        async move {
                            let _ = obj.load_more(1).await;
                        }
                    ));
                }
            }
            None if position.order != 0 => self.insert_item(
                list,
                model::ChatListItem::new(chat, position),
                position.order,
            ),
            None => {}
        }
    }

    fn insert_item(
        &self,
        mut list: RefMut<BTreeMap<i64, model::ChatListItem>>,
        item: model::ChatListItem,
        order: i64,
    ) {
        let client_id = item.chat().unwrap().id();

        // Invert the sign to have a descending order
        list.insert(-order, item);

        let position = find_chat_item_position(&list, client_id).unwrap().0;

        drop(list);
        self.items_changed(position as u32, 0, 1);
    }

    pub(crate) async fn remove_chat(&self, chat_id: ChatId) -> anyhow::Result<()> {
        let tdlib::enums::ChatList::Folder(tdlib::types::ChatListFolder { chat_folder_id }) =
            self.list_type().0
        else {
            return Err(anyhow::Error::msg(gettext(
                "Only chats in a folder can be removed from it.",
            )));
        };

        let client_id = self.session_().client_().id();

        let tdlib::enums::ChatFolder::ChatFolder(mut folder) =
            tdlib::functions::get_chat_folder(chat_folder_id, client_id)
                .await
                .map_err(|e| anyhow::Error::msg(e.message))?;

        folder.included_chat_ids.retain(|id| *id != chat_id);
        folder.pinned_chat_ids.retain(|id| *id != chat_id);
        if !folder.excluded_chat_ids.contains(&chat_id) {
            folder.excluded_chat_ids.push(chat_id);
        }

        tdlib::functions::edit_chat_folder(chat_folder_id, folder, client_id)
            .await
            .map(|_| ())
            .map_err(|e| anyhow::Error::msg(e.message))
    }

    pub(crate) async fn delete(&self) -> anyhow::Result<()> {
        match self.list_type().0 {
            tdlib::enums::ChatList::Folder(tdlib::types::ChatListFolder { chat_folder_id }) => {
                tdlib::functions::delete_chat_folder(
                    chat_folder_id,
                    Vec::new(),
                    self.session_().client_().id(),
                )
                .await
                .map_err(|e| anyhow::Error::msg(e.message))
            }
            _ => Err(anyhow::Error::msg(gettext("Only folders can be deleted."))),
        }
    }
}

fn find_chat_item_position(
    list: &RefMut<BTreeMap<i64, model::ChatListItem>>,
    chat_id: ChatId,
) -> Option<(usize, i64)> {
    list.iter()
        .enumerate()
        .find(|(_, (_, item))| item.chat().unwrap().id() == chat_id)
        .map(|(pos, (order, _))| (pos, *order))
}
