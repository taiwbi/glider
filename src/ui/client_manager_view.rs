use std::cell::Cell;
use std::cell::RefCell;

use gettextrs::gettext;
use glib::clone;
use glib::Properties;
use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::CompositeTemplate;

use crate::model;
use crate::types::ChatId;
use crate::types::ClientId;
use crate::ui;
use crate::utils;
use crate::APPLICATION_OPTS;

mod imp {
    use super::*;

    #[derive(Debug, Default, Properties, CompositeTemplate)]
    #[properties(wrapper_type = super::ClientManagerView)]
    #[template(resource = "/app/drey/paper-plane/ui/client_manager_view.ui")]
    pub(crate) struct ClientManagerView {
        pub(super) settings: utils::PaperPlaneSettings,
        pub(super) pending_uris: RefCell<Vec<String>>,
        pub(super) login_prompted: Cell<bool>,
        pub(super) client_state_handler: RefCell<Option<(model::Client, glib::SignalHandlerId)>>,
        pub(super) auth_state_handler:
            RefCell<Option<(model::ClientStateAuth, glib::SignalHandlerId)>>,
        #[property(get, nullable)]
        pub(super) client_manager: model::ClientManager,
        /// The client from `client_manager` we currently show to the user
        #[property(get, set = Self::set_active_client, explicit_notify)]
        pub(super) active_client: glib::WeakRef<model::Client>,
        #[property(get)]
        pub(super) last_used_session: RefCell<Option<String>>,
        #[template_child]
        pub(super) animated_bin: TemplateChild<ui::AnimatedBin>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for ClientManagerView {
        const NAME: &'static str = "PaplClientManagerView";
        type Type = super::ClientManagerView;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
            klass.bind_template_callbacks();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for ClientManagerView {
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

            self.client_manager.connect_client_removed(clone!(
                #[weak]
                obj,
                move |_, client| {
                    if Some(client) == obj.active_client().as_ref() {
                        obj.restore_last_session()
                    }
                }
            ));

            obj.restore_last_session();
        }

        fn dispose(&self) {
            self.obj().disconnect_state_handlers();
            self.animated_bin.unparent();
        }
    }

    impl WidgetImpl for ClientManagerView {}

    #[gtk::template_callbacks]
    impl ClientManagerView {
        fn set_active_client(&self, client: &model::Client) {
            let obj = &*self.obj();

            let old_active_client = obj.active_client();
            if old_active_client.as_ref() == Some(client) {
                return;
            }

            if let Some(client) = old_active_client {
                client.set_active(false);
                utils::spawn(async move {
                    client.set_online(false).await;
                });
            }

            self.active_client.set(Some(client));
            obj.notify_active_client();
        }

        #[template_callback]
        fn on_notify_active_client(&self) {
            let obj = &*self.obj();

            let client = obj.active_client().unwrap();

            client.set_active(true);
            obj.set_active_client_online();

            if client.is_logged_in() {
                if let Err(e) = self.settings.set_string(
                    "last-used-session",
                    &client.database_info().0.directory_base_name,
                ) {
                    log::warn!("Could not save setting 'last-used-session': {e}");
                }
            }

            self.animated_bin.set_child(&ui::ClientView::from(&client));
            obj.watch_client_state(&client);
            obj.process_pending_uris(true);
        }
    }
}

glib::wrapper! {
    pub(crate) struct ClientManagerView(ObjectSubclass<imp::ClientManagerView>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl ClientManagerView {
    pub(crate) fn active_session_view(&self) -> Option<ui::Session> {
        self.imp()
            .animated_bin
            .child()
            .and_downcast::<ui::ClientView>()
            .and_then(|view| view.session())
    }

    pub(crate) fn open_external_uris(&self, uris: Vec<String>) {
        let telegram_uris: Vec<String> = uris
            .into_iter()
            .map(|uri| uri.trim().to_owned())
            .filter(|uri| !uri.is_empty())
            .filter(|uri| {
                if ui::links::is_telegram_uri(uri) {
                    true
                } else {
                    log::warn!("Ignoring unsupported incoming URI: {uri}");
                    false
                }
            })
            .collect();

        if telegram_uris.is_empty() {
            utils::show_toast(self, gettext("This link is not supported."));
            return;
        }

        self.imp().pending_uris.replace(telegram_uris);
        self.imp().login_prompted.set(false);
        self.process_pending_uris(true);
    }

    fn disconnect_auth_state_handler(&self) {
        if let Some((auth, handler)) = self.imp().auth_state_handler.take() {
            auth.disconnect(handler);
        }
    }

    fn disconnect_state_handlers(&self) {
        self.disconnect_auth_state_handler();
        if let Some((client, handler)) = self.imp().client_state_handler.take() {
            client.disconnect(handler);
        }
    }

    fn watch_client_state(&self, client: &model::Client) {
        self.disconnect_state_handlers();

        let handler = client.connect_state_notify(clone!(
            #[weak(rename_to = obj)]
            self,
            move |client| {
                obj.watch_auth_state(client);
                obj.process_pending_uris(true);
            }
        ));
        self.imp()
            .client_state_handler
            .replace(Some((client.clone(), handler)));
        self.watch_auth_state(client);
    }

    fn watch_auth_state(&self, client: &model::Client) {
        self.disconnect_auth_state_handler();

        let Some(auth) = client.state().and_downcast::<model::ClientStateAuth>() else {
            return;
        };
        let handler = auth.connect_state_notify(clone!(
            #[weak(rename_to = obj)]
            self,
            move |_| {
                obj.process_pending_uris(true);
            }
        ));
        self.imp().auth_state_handler.replace(Some((auth, handler)));
    }

    fn process_pending_uris(&self, allow_defer: bool) {
        if self.imp().pending_uris.borrow().is_empty() {
            return;
        }
        let Some(client) = self.active_client() else {
            return;
        };
        let Some(state) = client.state() else {
            return;
        };

        if state.is::<model::ClientStateSession>() {
            if let Some(session_view) = self.active_session_view() {
                let uris = self.imp().pending_uris.take();
                self.imp().login_prompted.set(false);
                for uri in uris {
                    ui::links::open_external_telegram_uri(&session_view, uri);
                }
            } else if allow_defer {
                glib::idle_add_local_once(clone!(
                    #[weak(rename_to = obj)]
                    self,
                    move || {
                        obj.process_pending_uris(false);
                    }
                ));
            }
            return;
        }

        if let Some(auth) = state.downcast_ref::<model::ClientStateAuth>() {
            // `auth.state()` stays `None` while TDLib initializes `td.binlog` on
            // cold startup. Hold URIs silently until TDLib either transitions to
            // `ClientStateSession` or explicitly requests interactive login.
            if auth.state().is_none() {
                return;
            }

            let mut remaining = Vec::new();
            let mut preauth = Vec::new();
            for uri in self.imp().pending_uris.take() {
                if ui::links::is_preauth_telegram_uri(&uri) {
                    preauth.push(uri);
                } else {
                    remaining.push(uri);
                }
            }

            if !remaining.is_empty() {
                self.imp().pending_uris.replace(remaining);
                if !self.imp().login_prompted.replace(true) {
                    utils::show_toast(self, gettext("Log in to open this Telegram link."));
                }
            }

            for uri in preauth {
                ui::links::open_preauth_telegram_uri(self.upcast_ref(), &client, uri);
            }
        }
    }

    pub(crate) fn add_new_client(&self, use_test_dc: bool) {
        self.set_active_client(self.client_manager().add_new_client(use_test_dc));
    }

    fn restore_last_session(&self) {
        let imp = self.imp();

        let active_client = imp.client_manager.first_client().and_then(|first_client| {
            let directory_base_name = imp.settings.string("last-used-session");
            imp.client_manager
                .client_by_directory_base_name(directory_base_name.as_str())
                .or(Some(first_client))
        });

        match active_client {
            Some(client) => self.set_active_client(&client),
            None => self.add_new_client(APPLICATION_OPTS.get().unwrap().test_dc),
        }
    }

    /// Sets the online status for the active logged in client. This will be called from the
    /// application `Window` when its active state has changed.
    pub(crate) fn set_active_client_online(&self) {
        utils::spawn(clone!(
            #[weak(rename_to = obj)]
            self,
            async move {
                if let Some(client) = obj.active_client() {
                    client
                        .set_online(
                            obj.root()
                                .and_downcast::<gtk::Window>()
                                .unwrap()
                                .is_active(),
                        )
                        .await;
                }
            }
        ));
    }

    pub(crate) fn select_chat(&self, client_id: ClientId, chat_id: ChatId) {
        if self
            .active_client()
            .filter(|client| client.id() == client_id)
            .is_some()
        {
            let mut child = self.first_child();
            while let Some(ref c) = child {
                if let Some(session) = c.downcast_ref::<ui::Session>() {
                    session.select_chat(chat_id);
                    break;
                }

                child = c.first_child();
            }
        }
    }

    pub(crate) fn push_chat(&self, client_id: ClientId, chat_id: ChatId) {
        if self
            .active_client()
            .filter(|client| client.id() == client_id)
            .is_some()
        {
            let mut child = self.first_child();
            while let Some(ref c) = child {
                if let Some(session) = c.downcast_ref::<ui::Session>() {
                    session.push_chat_by_id(chat_id, None);
                    break;
                }

                child = c.first_child();
            }
        }
    }

    pub(crate) fn push_direct_messages_topic(
        &self,
        client_id: ClientId,
        chat_id: ChatId,
        topic_id: i64,
    ) {
        if self
            .active_client()
            .filter(|client| client.id() == client_id)
            .is_some()
        {
            let mut child = self.first_child();
            while let Some(ref c) = child {
                if let Some(session) = c.downcast_ref::<ui::Session>() {
                    session.push_direct_messages_topic(chat_id, topic_id);
                    break;
                }

                child = c.first_child();
            }
        }
    }

    pub(crate) fn push_direct_messages_chat(&self, client_id: ClientId, chat_id: ChatId) {
        if self
            .active_client()
            .filter(|client| client.id() == client_id)
            .is_some()
        {
            let mut child = self.first_child();
            while let Some(ref c) = child {
                if let Some(session) = c.downcast_ref::<ui::Session>() {
                    session.push_direct_messages_chat_by_id(chat_id);
                    break;
                }

                child = c.first_child();
            }
        }
    }
}
