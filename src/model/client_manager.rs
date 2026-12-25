use std::cell::RefCell;
use std::fs;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::OnceLock;
use std::thread;
use std::time::SystemTime;
use std::time::UNIX_EPOCH;

use gio::subclass::prelude::*;
use glib::clone;
use glib::subclass::Signal;
use gtk::gio;
use gtk::glib;
use gtk::prelude::*;
use indexmap::map::Entry;
use indexmap::IndexMap;

use crate::model;
use crate::types::ClientId;
use crate::utils;
use crate::APPLICATION_OPTS;

struct TdlibThread {
    stop: Arc<AtomicBool>,
    handle: thread::JoinHandle<()>,
}

static TDLIB_THREADS: Mutex<Vec<TdlibThread>> = Mutex::new(Vec::new());

mod imp {
    use super::*;

    #[derive(Debug, Default)]
    pub(crate) struct ClientManager(pub(super) RefCell<IndexMap<i32, model::Client>>);

    #[glib::object_subclass]
    impl ObjectSubclass for ClientManager {
        const NAME: &'static str = "ClientManager";
        type Type = super::ClientManager;
        type Interfaces = (gio::ListModel,);
    }

    impl ObjectImpl for ClientManager {
        fn signals() -> &'static [Signal] {
            static SIGNALS: OnceLock<Vec<Signal>> = OnceLock::new();
            SIGNALS.get_or_init(|| {
                vec![
                    Signal::builder("client-removed")
                        .param_types([model::Client::static_type()])
                        .build(),
                    Signal::builder("client-logged-in")
                        .param_types([model::Client::static_type()])
                        .build(),
                    Signal::builder("update-notification-group")
                        .param_types([
                            model::BoxedUpdateNotificationGroup::static_type(),
                            model::ClientStateSession::static_type(),
                        ])
                        .build(),
                    Signal::builder("update-notification")
                        .param_types([
                            i64::static_type(),
                            model::BoxedNotification::static_type(),
                            model::ClientStateSession::static_type(),
                        ])
                        .build(),
                ]
            })
        }

        fn constructed(&self) {
            self.parent_constructed();

            let obj = &*self.obj();

            // ####################################################################################
            // # Start the tdlib thread.                                                          #
            // ####################################################################################
            obj.start_tdlib_thread();

            // ####################################################################################
            // # Load the sessions from the data directory.                                       #
            // ####################################################################################
            match analyze_data_dir() {
                Err(e) => panic!("Could not initialize data directory: {e}"),
                Ok(database_infos) => {
                    if database_infos.is_empty() {
                        obj.add_new_client(APPLICATION_OPTS.get().unwrap().test_dc);
                    } else {
                        let remove_if_auth = database_infos.len() > 1;
                        database_infos.into_iter().for_each(|database_info| {
                            obj.add_client(tdlib::create_client(), database_info, remove_if_auth);
                        });
                    }
                }
            }
        }
    }

    impl ListModelImpl for ClientManager {
        fn item_type(&self) -> glib::Type {
            model::Client::static_type()
        }

        fn n_items(&self) -> u32 {
            self.0.borrow().len() as u32
        }

        fn item(&self, position: u32) -> Option<glib::Object> {
            self.0
                .borrow()
                .get_index(position as usize)
                .map(|(_, client)| client.to_owned().upcast())
        }
    }
}

glib::wrapper! {
    pub(crate) struct ClientManager(ObjectSubclass<imp::ClientManager>) @implements gio::ListModel;
}

impl Default for ClientManager {
    fn default() -> Self {
        glib::Object::new()
    }
}

impl ClientManager {
    /// Function that returns all currently logged in users.
    pub(crate) fn sessions(&self) -> Vec<model::ClientStateSession> {
        self.imp()
            .0
            .borrow()
            .values()
            .cloned()
            .filter_map(|client| client.state())
            .filter_map(|client_state| client_state.downcast::<model::ClientStateSession>().ok())
            .collect()
    }

    /// Function that returns all currently logged in users.
    pub(crate) fn logged_in_users(&self) -> Vec<model::User> {
        self.sessions()
            .iter()
            .map(model::ClientStateSession::me_)
            .collect()
    }

    pub(crate) fn first_client(&self) -> Option<model::Client> {
        self.imp().0.borrow().values().next().cloned()
    }

    pub(crate) fn client_by_directory_base_name(
        &self,
        directory_base_name: &str,
    ) -> Option<model::Client> {
        self.imp()
            .0
            .borrow()
            .values()
            .find(|client| directory_base_name == client.database_info().0.directory_base_name)
            .cloned()
    }

    /// This function is used to add a new session for a so far unknown account. This means it will
    /// go through the login process.
    pub(crate) fn add_new_client(&self, use_test_dc: bool) -> model::Client {
        let client = self.add_client(
            tdlib::create_client(),
            model::DatabaseInfo {
                directory_base_name: generate_database_dir_base_name(),
                use_test_dc,
            },
            false,
        );
        client.mark_sync_proxies_on_init();
        client
    }

    pub(crate) fn client_ids(&self) -> Vec<ClientId> {
        self.imp().0.borrow().keys().copied().collect()
    }

    pub(crate) async fn add_proxy_all(
        &self,
        source_client_id: ClientId,
        proxy: tdlib::types::Proxy,
        enable: bool,
    ) -> Result<tdlib::types::AddedProxy, tdlib::types::Error> {
        let tdlib::enums::AddedProxy::AddedProxy(added) =
            tdlib::functions::add_proxy(proxy.clone(), enable, String::new(), source_client_id)
                .await?;

        for client_id in self.client_ids() {
            if client_id == source_client_id {
                continue;
            }
            let existing = tdlib::functions::get_proxies(client_id)
                .await
                .ok()
                .and_then(|tdlib::enums::AddedProxies::AddedProxies(list)| {
                    list.proxies
                        .into_iter()
                        .find(|item| proxies_match(&item.proxy, &proxy))
                });
            match existing {
                Some(item) if enable => {
                    if let Err(err) = tdlib::functions::enable_proxy(item.id, client_id).await {
                        log::warn!(
                            "Failed to enable mirrored proxy on client {client_id}: {err:?}"
                        );
                    }
                }
                Some(_) => {}
                None => {
                    if let Err(err) =
                        tdlib::functions::add_proxy(proxy.clone(), enable, String::new(), client_id)
                            .await
                    {
                        log::warn!("Failed to mirror added proxy to client {client_id}: {err:?}");
                    }
                }
            }
        }

        Ok(added)
    }

    pub(crate) async fn edit_proxy_all(
        &self,
        source_client_id: ClientId,
        source_proxy_id: i32,
        old_proxy: tdlib::types::Proxy,
        new_proxy: tdlib::types::Proxy,
        enable: bool,
        comment: String,
    ) -> Result<tdlib::types::AddedProxy, tdlib::types::Error> {
        let tdlib::enums::AddedProxy::AddedProxy(updated) = tdlib::functions::edit_proxy(
            source_proxy_id,
            new_proxy.clone(),
            enable,
            comment.clone(),
            source_client_id,
        )
        .await?;

        for client_id in self.client_ids() {
            if client_id == source_client_id {
                continue;
            }
            let Ok(tdlib::enums::AddedProxies::AddedProxies(list)) =
                tdlib::functions::get_proxies(client_id).await
            else {
                log::warn!("Failed to load proxies on client {client_id} while mirroring edit");
                continue;
            };
            if let Some(item) = list
                .proxies
                .iter()
                .find(|item| proxies_match(&item.proxy, &old_proxy))
            {
                if let Err(err) = tdlib::functions::edit_proxy(
                    item.id,
                    new_proxy.clone(),
                    enable,
                    comment.clone(),
                    client_id,
                )
                .await
                {
                    log::warn!("Failed to mirror edited proxy to client {client_id}: {err:?}");
                }
            } else if let Some(item) = list
                .proxies
                .iter()
                .find(|item| proxies_match(&item.proxy, &new_proxy))
            {
                if enable {
                    if let Err(err) = tdlib::functions::enable_proxy(item.id, client_id).await {
                        log::warn!(
                            "Failed to enable mirrored proxy on client {client_id}: {err:?}"
                        );
                    }
                }
            } else if let Err(err) =
                tdlib::functions::add_proxy(new_proxy.clone(), enable, comment.clone(), client_id)
                    .await
            {
                log::warn!("Failed to add mirrored edited proxy to client {client_id}: {err:?}");
            }
        }

        Ok(updated)
    }

    pub(crate) async fn enable_proxy_all(
        &self,
        source_client_id: ClientId,
        source_proxy_id: i32,
        proxy: tdlib::types::Proxy,
    ) -> Result<(), tdlib::types::Error> {
        tdlib::functions::enable_proxy(source_proxy_id, source_client_id).await?;

        for client_id in self.client_ids() {
            if client_id == source_client_id {
                continue;
            }
            let existing = tdlib::functions::get_proxies(client_id)
                .await
                .ok()
                .and_then(|tdlib::enums::AddedProxies::AddedProxies(list)| {
                    list.proxies
                        .into_iter()
                        .find(|item| proxies_match(&item.proxy, &proxy))
                });
            let result = match existing {
                Some(item) => tdlib::functions::enable_proxy(item.id, client_id).await,
                None => tdlib::functions::add_proxy(proxy.clone(), true, String::new(), client_id)
                    .await
                    .map(|_| ()),
            };
            if let Err(err) = result {
                log::warn!("Failed to mirror enabled proxy to client {client_id}: {err:?}");
            }
        }

        Ok(())
    }

    pub(crate) async fn disable_proxy_all(
        &self,
        source_client_id: ClientId,
    ) -> Result<(), tdlib::types::Error> {
        tdlib::functions::disable_proxy(source_client_id).await?;

        for client_id in self.client_ids() {
            if client_id == source_client_id {
                continue;
            }
            if let Err(err) = tdlib::functions::disable_proxy(client_id).await {
                log::warn!("Failed to mirror disabled proxy to client {client_id}: {err:?}");
            }
        }

        Ok(())
    }

    pub(crate) async fn remove_proxy_all(
        &self,
        source_client_id: ClientId,
        source_proxy_id: i32,
        proxy: tdlib::types::Proxy,
    ) -> Result<(), tdlib::types::Error> {
        tdlib::functions::remove_proxy(source_proxy_id, source_client_id).await?;

        for client_id in self.client_ids() {
            if client_id == source_client_id {
                continue;
            }
            let Ok(tdlib::enums::AddedProxies::AddedProxies(list)) =
                tdlib::functions::get_proxies(client_id).await
            else {
                continue;
            };
            for item in list
                .proxies
                .into_iter()
                .filter(|item| proxies_match(&item.proxy, &proxy))
            {
                if let Err(err) = tdlib::functions::remove_proxy(item.id, client_id).await {
                    log::warn!("Failed to mirror removed proxy to client {client_id}: {err:?}");
                }
            }
        }

        Ok(())
    }

    pub(crate) async fn sync_proxies_to_client(&self, target_client_id: ClientId) {
        let Ok(tdlib::enums::AddedProxies::AddedProxies(target_list)) =
            tdlib::functions::get_proxies(target_client_id).await
        else {
            return;
        };
        if !target_list.proxies.is_empty() {
            return;
        }

        for source_client_id in self.client_ids() {
            if source_client_id == target_client_id {
                continue;
            }
            let Ok(tdlib::enums::AddedProxies::AddedProxies(source_list)) =
                tdlib::functions::get_proxies(source_client_id).await
            else {
                continue;
            };
            if source_list.proxies.is_empty() {
                continue;
            }
            for item in source_list.proxies {
                if let Err(err) = tdlib::functions::add_proxy(
                    item.proxy,
                    item.is_enabled,
                    item.comment,
                    target_client_id,
                )
                .await
                {
                    log::warn!("Failed to sync proxy to new client {target_client_id}: {err:?}");
                }
            }
            break;
        }
    }

    fn add_client(
        &self,
        id: ClientId,
        database_info: model::DatabaseInfo,
        remove_if_auth: bool,
    ) -> model::Client {
        let client = model::Client::new(self, remove_if_auth, id, database_info);
        let (position, _) = self.imp().0.borrow_mut().insert_full(
            id,
            // Important: Here, we basically say that we just want to wait for
            // `AuthorizationState::Ready` and skip the login process.
            client.clone(),
        );
        self.items_changed(position as u32, 0, 1);

        client
    }

    pub(super) fn on_client_logged_in(&self, client: &model::Client) {
        self.emit_by_name::<()>("client-logged-in", &[&client]);
    }

    pub(super) fn emit_update_notification_group(
        &self,
        group: tdlib::types::UpdateNotificationGroup,
        session: &model::ClientStateSession,
    ) {
        self.emit_by_name::<()>(
            "update-notification-group",
            &[&model::BoxedUpdateNotificationGroup(group), session],
        );
    }

    pub(super) fn emit_update_notification(
        &self,
        chat_id: i64,
        notification: tdlib::types::Notification,
        session: &model::ClientStateSession,
    ) {
        self.emit_by_name::<()>(
            "update-notification",
            &[&chat_id, &model::BoxedNotification(notification), session],
        );
    }

    pub(crate) fn connect_client_removed<F: Fn(&Self, &model::Client) + 'static>(
        &self,
        f: F,
    ) -> glib::SignalHandlerId {
        self.connect_local("client-removed", true, move |values| {
            let obj = values[0].get::<Self>().unwrap();
            let client = values[1].get::<model::Client>().unwrap();
            f(&obj, &client);

            None
        })
    }

    pub(crate) fn connect_client_logged_in<F: Fn(&Self, &model::Client) + 'static>(
        &self,
        f: F,
    ) -> glib::SignalHandlerId {
        self.connect_local("client-logged-in", true, move |values| {
            let obj = values[0].get::<Self>().unwrap();
            let client = values[1].get::<model::Client>().unwrap();
            f(&obj, &client);

            None
        })
    }

    pub(crate) fn connect_update_notification_group<
        F: Fn(&Self, model::BoxedUpdateNotificationGroup, &model::ClientStateSession) + 'static,
    >(
        &self,
        f: F,
    ) -> glib::SignalHandlerId {
        self.connect_local("update-notification-group", true, move |values| {
            let obj: &Self = values[0].get().unwrap();
            let notification_group: model::BoxedUpdateNotificationGroup = values[1].get().unwrap();
            let session: &model::ClientStateSession = values[2].get().unwrap();

            f(obj, notification_group, session);

            None
        })
    }

    pub(crate) fn connect_update_notification<
        F: Fn(&Self, i64, model::BoxedNotification, &model::ClientStateSession) + 'static,
    >(
        &self,
        f: F,
    ) -> glib::SignalHandlerId {
        self.connect_local("update-notification", true, move |values| {
            let obj: &Self = values[0].get().unwrap();
            let chat_id: i64 = values[1].get().unwrap();
            let notification: model::BoxedNotification = values[2].get().unwrap();
            let session: &model::ClientStateSession = values[3].get().unwrap();

            f(obj, chat_id, notification, session);

            None
        })
    }

    pub(crate) fn remove_client(&self, client: &model::Client) {
        let mut list = self.imp().0.borrow_mut();
        if let Some((position, _, _)) = list.swap_remove_full(&client.id()) {
            drop(list);
            self.items_changed(position as u32, 1, 0);
            self.emit_by_name::<()>("client-removed", &[&client]);
        }
    }

    pub(crate) fn handle_update(&self, update: tdlib::enums::Update, id: ClientId) {
        let mut list = self.imp().0.borrow_mut();
        if let Entry::Occupied(entry) = list.entry(id) {
            let client = entry.get().to_owned();
            drop(list);

            if matches!(
                &update,
                tdlib::enums::Update::AuthorizationState(state)
                    if state.authorization_state == tdlib::enums::AuthorizationState::Closed)
            {
                client.remove();
            } else {
                client.handle_update(update);
            }
        }
    }

    pub(crate) fn request_tdlib_shutdown() {
        let threads = TDLIB_THREADS.lock().unwrap_or_else(|e| e.into_inner());
        for thread in &*threads {
            thread.stop.store(true, Ordering::Release);
        }
    }

    pub(crate) fn shutdown_tdlib_thread() {
        let to_join = {
            let mut threads = TDLIB_THREADS.lock().unwrap_or_else(|e| e.into_inner());
            for thread in &*threads {
                thread.stop.store(true, Ordering::Release);
            }
            std::mem::take(&mut *threads)
        };

        for thread in to_join {
            if let Err(err) = thread.handle.join() {
                log::warn!("TDLib receive thread panicked during shutdown: {err:?}");
            }
        }
    }

    fn start_tdlib_thread(&self) {
        let (sender, receiver) = async_channel::unbounded();
        glib::spawn_future_local(clone!(
            #[weak(rename_to = obj)]
            self,
            async move {
                while let Ok((update, client_id)) = receiver.recv().await {
                    obj.handle_update(update, client_id);
                }
            }
        ));

        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        let handle = thread::spawn(move || {
            while !thread_stop.load(Ordering::Acquire) {
                if let Some((update, client_id)) = tdlib::receive() {
                    if thread_stop.load(Ordering::Acquire) {
                        break;
                    }
                    glib::spawn_future(clone!(
                        #[strong]
                        sender,
                        async move {
                            _ = sender.send((update, client_id)).await;
                        }
                    ));
                }
            }
        });

        TDLIB_THREADS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(TdlibThread { stop, handle });
    }
}

/// This function analyzes the data directory.
///
/// First, it checks whether the directory exists. It will create it and return immediately if
/// it doesn't.
///
/// If the data directory exists, information about the sessions is gathered. This is reading the
/// recently used sessions file and checking the individual session's database directory.
fn analyze_data_dir() -> Result<Vec<model::DatabaseInfo>, anyhow::Error> {
    if !utils::data_dir().exists() {
        // Create the Telegrand data directory if it does not exist and return.
        fs::create_dir_all(utils::data_dir())?;
        return Ok(Vec::new());
    }

    // All directories with the result of reading the session info file.
    let database_infos = fs::read_dir(utils::data_dir())?
        // Remove entries with error
        .filter_map(|res| res.ok())
        // Only consider directories.
        .filter(|entry| entry.path().is_dir())
        // Only consider directories with a "*.binlog" file
        .filter_map(|entry| {
            if entry.path().join("td.binlog").is_file() {
                return Some((entry, false));
            } else if entry.path().join("td_test.binlog").is_file() {
                return Some((entry, true));
            }
            None
        })
        .map(|(entry, use_test_dc)| model::DatabaseInfo {
            directory_base_name: entry
                .path()
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .to_owned(),
            use_test_dc,
        })
        .collect::<Vec<_>>();

    Ok(database_infos)
}

fn proxies_match(a: &tdlib::types::Proxy, b: &tdlib::types::Proxy) -> bool {
    if !a.server.trim().eq_ignore_ascii_case(b.server.trim()) || a.port != b.port {
        return false;
    }

    match (&a.r#type, &b.r#type) {
        (tdlib::enums::ProxyType::Socks5(lhs), tdlib::enums::ProxyType::Socks5(rhs)) => {
            lhs.username == rhs.username && lhs.password == rhs.password
        }
        (tdlib::enums::ProxyType::Mtproto(lhs), tdlib::enums::ProxyType::Mtproto(rhs)) => {
            lhs.secret.eq_ignore_ascii_case(&rhs.secret)
        }
        (tdlib::enums::ProxyType::Http(lhs), tdlib::enums::ProxyType::Http(rhs)) => {
            lhs.username == rhs.username
                && lhs.password == rhs.password
                && lhs.http_only == rhs.http_only
        }
        (tdlib::enums::ProxyType::Web(lhs), tdlib::enums::ProxyType::Web(rhs)) => {
            lhs.path == rhs.path && lhs.secret.eq_ignore_ascii_case(&rhs.secret)
        }
        _ => false,
    }
}

/// This function generates a new database directory name based on the current UNIX system time
/// (e.g. db1638487692420). In the very unlikely case that a name is already taken it tries to
/// append a number at the end.
fn generate_database_dir_base_name() -> String {
    let database_dir_base_name = format!(
        "db{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("Time went backwards")
            .as_millis()
    );

    // Just to be sure!
    if utils::data_dir().join(&database_dir_base_name).exists() {
        (2..)
            .map(|count| format!("{database_dir_base_name}_{count}"))
            .find(|alternative_base_name| !utils::data_dir().join(alternative_base_name).exists())
            .unwrap()
    } else {
        database_dir_base_name
    }
}
