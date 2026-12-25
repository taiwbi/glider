pub(crate) mod helpers;
mod link_dialog;

use std::cell::Cell;
use std::cell::RefCell;
use std::collections::HashMap;
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::OnceLock;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::gettext;
use glib::clone;
use glib::subclass::Signal;
use gtk::glib;
use gtk::CompositeTemplate;

use self::helpers::format_ping_ms;
use self::helpers::is_supported_proxy;
use self::helpers::normalize_mtproto_secret;
use self::helpers::proxy_display_title;
use self::helpers::proxy_type_label;
use self::helpers::validate_port;
pub(crate) use self::link_dialog::ProxyLinkDialog;
use crate::i18n::gettext_f;
use crate::model;
use crate::utils;

const PING_BATCH_SIZE: usize = 6;

#[derive(Debug)]
struct ProxyRowWidgets {
    row: adw::ActionRow,
    check_icon: gtk::Image,
    ping_spinner: adw::Spinner,
    ping_label: gtk::Label,
}

enum PingState {
    Queued,
    Pinging,
    Ok(f64),
    Failed(String),
}

mod imp {
    use super::*;

    #[derive(Debug, Default, CompositeTemplate)]
    #[template(resource = "/app/drey/paper-plane/ui/components/proxy_dialog/mod.ui")]
    pub(crate) struct ProxyDialog {
        pub(super) client: glib::WeakRef<model::Client>,
        pub(super) proxies: RefCell<Vec<tdlib::types::AddedProxy>>,
        pub(super) rows: RefCell<HashMap<i32, ProxyRowWidgets>>,
        pub(super) empty_row: RefCell<Option<adw::ActionRow>>,
        pub(super) editing_proxy: RefCell<Option<tdlib::types::AddedProxy>>,
        pub(super) load_generation: Cell<u64>,
        pub(super) ping_generation: Cell<u64>,
        pub(super) closed: Cell<bool>,
        pub(super) busy: Cell<bool>,
        pub(super) syncing_switch: Cell<bool>,

        #[template_child]
        pub(super) toast_overlay: TemplateChild<adw::ToastOverlay>,
        #[template_child]
        pub(super) navigation_view: TemplateChild<adw::NavigationView>,
        #[template_child]
        pub(super) content_stack: TemplateChild<gtk::Stack>,
        #[template_child]
        pub(super) refresh_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub(super) retry_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub(super) enable_switch: TemplateChild<gtk::Switch>,
        #[template_child]
        pub(super) add_socks5_row: TemplateChild<adw::ActionRow>,
        #[template_child]
        pub(super) add_mtproto_row: TemplateChild<adw::ActionRow>,
        #[template_child]
        pub(super) saved_group: TemplateChild<adw::PreferencesGroup>,

        #[template_child]
        pub(super) socks5_page: TemplateChild<adw::NavigationPage>,
        #[template_child]
        pub(super) socks_server_row: TemplateChild<adw::EntryRow>,
        #[template_child]
        pub(super) socks_port_row: TemplateChild<adw::EntryRow>,
        #[template_child]
        pub(super) socks_username_row: TemplateChild<adw::EntryRow>,
        #[template_child]
        pub(super) socks_password_row: TemplateChild<adw::PasswordEntryRow>,
        #[template_child]
        pub(super) socks_enable_switch: TemplateChild<gtk::Switch>,
        #[template_child]
        pub(super) socks_error_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub(super) socks_save_button: TemplateChild<gtk::Button>,

        #[template_child]
        pub(super) mtproto_page: TemplateChild<adw::NavigationPage>,
        #[template_child]
        pub(super) mtproto_server_row: TemplateChild<adw::EntryRow>,
        #[template_child]
        pub(super) mtproto_port_row: TemplateChild<adw::EntryRow>,
        #[template_child]
        pub(super) mtproto_secret_row: TemplateChild<adw::EntryRow>,
        #[template_child]
        pub(super) mtproto_enable_switch: TemplateChild<gtk::Switch>,
        #[template_child]
        pub(super) mtproto_error_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub(super) mtproto_save_button: TemplateChild<gtk::Button>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for ProxyDialog {
        const NAME: &'static str = "PaplProxyDialog";
        type Type = super::ProxyDialog;
        type ParentType = adw::Dialog;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for ProxyDialog {
        fn signals() -> &'static [Signal] {
            static SIGNALS: OnceLock<Vec<Signal>> = OnceLock::new();
            SIGNALS.get_or_init(|| vec![Signal::builder("proxy-state-changed").build()])
        }

        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();

            self.refresh_button.connect_clicked(clone!(
                #[weak]
                obj,
                move |_| {
                    obj.start_pinging();
                }
            ));

            self.retry_button.connect_clicked(clone!(
                #[weak]
                obj,
                move |_| {
                    obj.load_proxies();
                }
            ));

            self.enable_switch.connect_state_set(clone!(
                #[weak]
                obj,
                #[upgrade_or]
                glib::Propagation::Proceed,
                move |_, state| {
                    if obj.imp().syncing_switch.get() {
                        return glib::Propagation::Proceed;
                    }
                    obj.handle_enable_toggle(state);
                    glib::Propagation::Stop
                }
            ));

            self.add_socks5_row.connect_activated(clone!(
                #[weak]
                obj,
                move |_| {
                    obj.open_socks5_form(None);
                }
            ));

            self.add_mtproto_row.connect_activated(clone!(
                #[weak]
                obj,
                move |_| {
                    obj.open_mtproto_form(None);
                }
            ));

            self.socks_save_button.connect_clicked(clone!(
                #[weak]
                obj,
                move |_| {
                    obj.save_socks5_form();
                }
            ));
            self.socks_server_row.connect_entry_activated(clone!(
                #[weak]
                obj,
                move |_| {
                    obj.save_socks5_form();
                }
            ));
            self.socks_port_row.connect_entry_activated(clone!(
                #[weak]
                obj,
                move |_| {
                    obj.save_socks5_form();
                }
            ));
            self.socks_username_row.connect_entry_activated(clone!(
                #[weak]
                obj,
                move |_| {
                    obj.save_socks5_form();
                }
            ));
            self.socks_password_row.connect_entry_activated(clone!(
                #[weak]
                obj,
                move |_| {
                    obj.save_socks5_form();
                }
            ));

            self.mtproto_save_button.connect_clicked(clone!(
                #[weak]
                obj,
                move |_| {
                    obj.save_mtproto_form();
                }
            ));
            self.mtproto_server_row.connect_entry_activated(clone!(
                #[weak]
                obj,
                move |_| {
                    obj.save_mtproto_form();
                }
            ));
            self.mtproto_port_row.connect_entry_activated(clone!(
                #[weak]
                obj,
                move |_| {
                    obj.save_mtproto_form();
                }
            ));
            self.mtproto_secret_row.connect_entry_activated(clone!(
                #[weak]
                obj,
                move |_| {
                    obj.save_mtproto_form();
                }
            ));

            self.navigation_view.connect_popped(clone!(
                #[weak]
                obj,
                move |_, _| {
                    obj.imp().editing_proxy.take();
                    obj.clear_form_errors();
                }
            ));

            obj.connect_closed(|obj| {
                let imp = obj.imp();
                imp.closed.set(true);
                imp.load_generation
                    .set(imp.load_generation.get().wrapping_add(1));
                imp.ping_generation
                    .set(imp.ping_generation.get().wrapping_add(1));
            });
        }
    }

    impl WidgetImpl for ProxyDialog {}
    impl AdwDialogImpl for ProxyDialog {}
}

glib::wrapper! {
    pub(crate) struct ProxyDialog(ObjectSubclass<imp::ProxyDialog>)
        @extends gtk::Widget, adw::Dialog,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl ProxyDialog {
    pub(crate) fn show(parent: &impl IsA<gtk::Widget>, client: &model::Client) -> Self {
        let dialog: Self = glib::Object::new();
        dialog.imp().client.set(Some(client));
        dialog.present(Some(parent));
        dialog.load_proxies();
        dialog
    }

    pub(crate) fn connect_proxy_state_changed<F: Fn(&Self) + 'static>(
        &self,
        f: F,
    ) -> glib::SignalHandlerId {
        self.connect_local("proxy-state-changed", false, move |values| {
            let obj = values[0].get::<Self>().unwrap();
            f(&obj);
            None
        })
    }

    fn emit_proxy_state_changed(&self) {
        self.emit_by_name::<()>("proxy-state-changed", &[]);
    }

    fn show_toast(&self, message: impl Into<glib::GString>) {
        self.imp()
            .toast_overlay
            .add_toast(adw::Toast::new(&message.into()));
    }

    fn clear_form_errors(&self) {
        let imp = self.imp();
        imp.socks_error_label.set_visible(false);
        imp.socks_error_label.set_text("");
        imp.mtproto_error_label.set_visible(false);
        imp.mtproto_error_label.set_text("");
    }

    fn load_proxies(&self) {
        let imp = self.imp();
        let Some(client) = imp.client.upgrade() else {
            return;
        };
        let client_id = client.id();
        let generation = imp.load_generation.get().wrapping_add(1);
        imp.load_generation.set(generation);
        imp.ping_generation
            .set(imp.ping_generation.get().wrapping_add(1));
        imp.refresh_button.set_sensitive(false);
        imp.content_stack.set_visible_child_name("loading");

        utils::spawn(clone!(
            #[weak(rename_to = obj)]
            self,
            async move {
                let result = tdlib::functions::get_proxies(client_id).await;
                let imp = obj.imp();
                if imp.closed.get() || imp.load_generation.get() != generation {
                    return;
                }

                match result {
                    Ok(tdlib::enums::AddedProxies::AddedProxies(added)) => {
                        imp.proxies.replace(added.proxies);
                        obj.render_proxies();
                        imp.content_stack.set_visible_child_name("content");
                        obj.emit_proxy_state_changed();
                        obj.start_pinging();
                    }
                    Err(err) => {
                        log::warn!("Failed to load proxies: {err:?}");
                        imp.content_stack.set_visible_child_name("error");
                    }
                }
            }
        ));
    }

    fn render_proxies(&self) {
        let imp = self.imp();
        for (_, widgets) in imp.rows.take() {
            imp.saved_group.remove(&widgets.row);
        }
        if let Some(empty) = imp.empty_row.take() {
            imp.saved_group.remove(&empty);
        }

        let proxies = imp.proxies.borrow().clone();
        imp.refresh_button.set_sensitive(!proxies.is_empty());
        self.sync_enable_switch(&proxies);

        if proxies.is_empty() {
            let empty = adw::ActionRow::builder()
                .title(gettext("No proxies added yet"))
                .activatable(false)
                .selectable(false)
                .build();
            empty.add_css_class("dim-label");
            imp.saved_group.add(&empty);
            imp.empty_row.replace(Some(empty));
            return;
        }

        let mut rows_map = HashMap::with_capacity(proxies.len());
        for entry in proxies {
            let proxy_id = entry.id;
            let row = adw::ActionRow::builder()
                .title(proxy_display_title(&entry.proxy))
                .subtitle(proxy_type_label(&entry.proxy.r#type))
                .use_markup(false)
                .activatable(true)
                .build();

            let check_icon = gtk::Image::builder()
                .icon_name("done-symbolic")
                .pixel_size(16)
                .valign(gtk::Align::Center)
                .opacity(if entry.is_enabled { 1.0 } else { 0.0 })
                .build();
            check_icon.add_css_class("accent");
            row.add_prefix(&check_icon);

            let suffix_box = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(4)
                .valign(gtk::Align::Center)
                .build();

            let ping_spinner = adw::Spinner::builder()
                .visible(false)
                .width_request(16)
                .height_request(16)
                .valign(gtk::Align::Center)
                .build();

            let ping_label = gtk::Label::builder()
                .valign(gtk::Align::Center)
                .margin_end(4)
                .build();
            ping_label.add_css_class("caption");
            ping_label.add_css_class("dim-label");

            let edit_button = gtk::Button::builder()
                .icon_name("edit-symbolic")
                .tooltip_text(gettext("Edit"))
                .valign(gtk::Align::Center)
                .sensitive(is_supported_proxy(&entry.proxy))
                .build();
            edit_button.add_css_class("flat");
            edit_button.add_css_class("circular");

            let remove_button = gtk::Button::builder()
                .icon_name("edit-delete-symbolic")
                .tooltip_text(gettext("Remove"))
                .valign(gtk::Align::Center)
                .build();
            remove_button.add_css_class("flat");
            remove_button.add_css_class("circular");

            suffix_box.append(&ping_spinner);
            suffix_box.append(&ping_label);
            suffix_box.append(&edit_button);
            suffix_box.append(&remove_button);
            row.add_suffix(&suffix_box);

            row.connect_activated(clone!(
                #[weak(rename_to = obj)]
                self,
                move |_| {
                    obj.enable_proxy(proxy_id);
                }
            ));

            edit_button.connect_clicked(clone!(
                #[weak(rename_to = obj)]
                self,
                move |_| {
                    obj.open_edit_form(proxy_id);
                }
            ));

            remove_button.connect_clicked(clone!(
                #[weak(rename_to = obj)]
                self,
                move |_| {
                    obj.remove_proxy(proxy_id);
                }
            ));

            imp.saved_group.add(&row);
            rows_map.insert(
                proxy_id,
                ProxyRowWidgets {
                    row,
                    check_icon,
                    ping_spinner,
                    ping_label,
                },
            );
        }

        imp.rows.replace(rows_map);
    }

    fn sync_enable_switch(&self, proxies: &[tdlib::types::AddedProxy]) {
        let imp = self.imp();
        let any_enabled = proxies.iter().any(|p| p.is_enabled);
        imp.syncing_switch.set(true);
        imp.enable_switch.set_sensitive(!proxies.is_empty());
        imp.enable_switch.set_active(any_enabled);
        imp.enable_switch.set_state(any_enabled);
        imp.syncing_switch.set(false);
    }

    fn update_enabled_indicators(&self) {
        let imp = self.imp();
        let proxies = imp.proxies.borrow();
        let rows = imp.rows.borrow();
        for entry in proxies.iter() {
            if let Some(widgets) = rows.get(&entry.id) {
                widgets
                    .check_icon
                    .set_opacity(if entry.is_enabled { 1.0 } else { 0.0 });
            }
        }
        self.sync_enable_switch(&proxies);
    }

    fn set_row_ping_state(&self, proxy_id: i32, state: PingState) {
        let rows = self.imp().rows.borrow();
        let Some(widgets) = rows.get(&proxy_id) else {
            return;
        };

        widgets.ping_label.remove_css_class("dim-label");
        widgets.ping_label.remove_css_class("success");
        widgets.ping_label.remove_css_class("error");
        widgets.ping_label.set_tooltip_text(None);

        match state {
            PingState::Queued => {
                widgets.ping_spinner.set_visible(false);
                widgets.ping_label.set_text(&gettext("Waiting…"));
                widgets.ping_label.add_css_class("dim-label");
            }
            PingState::Pinging => {
                widgets.ping_spinner.set_visible(true);
                widgets.ping_label.set_text(&gettext("pinging..."));
                widgets.ping_label.add_css_class("dim-label");
            }
            PingState::Ok(seconds) => {
                widgets.ping_spinner.set_visible(false);
                widgets.ping_label.set_text(&format_ping_ms(seconds));
                widgets.ping_label.add_css_class("success");
            }
            PingState::Failed(message) => {
                widgets.ping_spinner.set_visible(false);
                widgets.ping_label.set_text(&gettext("Unavailable"));
                widgets.ping_label.add_css_class("error");
                widgets.ping_label.set_tooltip_text(Some(&message));
            }
        }
    }

    fn start_pinging(&self) {
        let imp = self.imp();
        let generation = imp.ping_generation.get().wrapping_add(1);
        imp.ping_generation.set(generation);

        let Some(client) = imp.client.upgrade() else {
            return;
        };
        let client_id = client.id();

        let items: VecDeque<(i32, tdlib::types::Proxy)> = imp
            .proxies
            .borrow()
            .iter()
            .map(|p| (p.id, p.proxy.clone()))
            .collect();

        if items.is_empty() {
            return;
        }

        for (id, _) in &items {
            self.set_row_ping_state(*id, PingState::Queued);
        }

        let worker_count = PING_BATCH_SIZE.min(items.len());
        let queue = Rc::new(RefCell::new(items));

        for _ in 0..worker_count {
            self.spawn_ping_worker(Rc::clone(&queue), client_id, generation);
        }
    }

    fn spawn_ping_worker(
        &self,
        queue: Rc<RefCell<VecDeque<(i32, tdlib::types::Proxy)>>>,
        client_id: i32,
        generation: u64,
    ) {
        utils::spawn(clone!(
            #[weak(rename_to = obj)]
            self,
            async move {
                loop {
                    if obj.imp().closed.get() || obj.imp().ping_generation.get() != generation {
                        return;
                    }
                    let next = queue.borrow_mut().pop_front();
                    let Some((proxy_id, proxy)) = next else {
                        return;
                    };

                    obj.set_row_ping_state(proxy_id, PingState::Pinging);
                    let result = tdlib::functions::ping_proxy(Some(proxy), client_id).await;

                    if obj.imp().closed.get() || obj.imp().ping_generation.get() != generation {
                        return;
                    }

                    match result {
                        Ok(tdlib::enums::Seconds::Seconds(seconds)) => {
                            obj.set_row_ping_state(proxy_id, PingState::Ok(seconds.seconds));
                        }
                        Err(err) => {
                            log::debug!("Ping failed for proxy {proxy_id}: {err:?}");
                            obj.set_row_ping_state(proxy_id, PingState::Failed(err.message));
                        }
                    }
                }
            }
        ));
    }

    fn handle_enable_toggle(&self, enable: bool) {
        let imp = self.imp();
        if imp.busy.get() {
            self.sync_enable_switch(&imp.proxies.borrow());
            return;
        }

        if enable {
            let target_id = {
                let proxies = imp.proxies.borrow();
                proxies
                    .iter()
                    .max_by_key(|p| p.last_used_date)
                    .or_else(|| proxies.first())
                    .map(|p| p.id)
            };
            if let Some(proxy_id) = target_id {
                self.enable_proxy(proxy_id);
            } else {
                self.sync_enable_switch(&imp.proxies.borrow());
            }
        } else {
            self.disable_proxy();
        }
    }

    fn enable_proxy(&self, proxy_id: i32) {
        let imp = self.imp();
        let Some(client) = imp.client.upgrade() else {
            return;
        };
        let Some(entry) = imp
            .proxies
            .borrow()
            .iter()
            .find(|p| p.id == proxy_id)
            .cloned()
        else {
            return;
        };
        if entry.is_enabled || imp.busy.replace(true) {
            return;
        }

        let client_id = client.id();
        let client_manager = client.client_manager_();

        utils::spawn(clone!(
            #[weak(rename_to = obj)]
            self,
            async move {
                let result = client_manager
                    .enable_proxy_all(client_id, proxy_id, entry.proxy)
                    .await;
                let imp = obj.imp();
                imp.busy.set(false);
                if imp.closed.get() {
                    return;
                }

                match result {
                    Ok(()) => {
                        for item in imp.proxies.borrow_mut().iter_mut() {
                            item.is_enabled = item.id == proxy_id;
                        }
                        obj.update_enabled_indicators();
                        obj.emit_proxy_state_changed();
                    }
                    Err(err) => {
                        log::warn!("Failed to enable proxy {proxy_id}: {err:?}");
                        obj.sync_enable_switch(&imp.proxies.borrow());
                        obj.show_toast(gettext_f(
                            "Could not enable proxy: {error}",
                            &[("error", &err.message)],
                        ));
                    }
                }
            }
        ));
    }

    fn disable_proxy(&self) {
        let imp = self.imp();
        let Some(client) = imp.client.upgrade() else {
            return;
        };
        if imp.busy.replace(true) {
            return;
        }

        let client_id = client.id();
        let client_manager = client.client_manager_();

        utils::spawn(clone!(
            #[weak(rename_to = obj)]
            self,
            async move {
                let result = client_manager.disable_proxy_all(client_id).await;
                let imp = obj.imp();
                imp.busy.set(false);
                if imp.closed.get() {
                    return;
                }

                match result {
                    Ok(()) => {
                        for item in imp.proxies.borrow_mut().iter_mut() {
                            item.is_enabled = false;
                        }
                        obj.update_enabled_indicators();
                        obj.emit_proxy_state_changed();
                    }
                    Err(err) => {
                        log::warn!("Failed to disable proxy: {err:?}");
                        obj.sync_enable_switch(&imp.proxies.borrow());
                        obj.show_toast(gettext_f(
                            "Could not disable proxy: {error}",
                            &[("error", &err.message)],
                        ));
                    }
                }
            }
        ));
    }

    fn remove_proxy(&self, proxy_id: i32) {
        let imp = self.imp();
        let Some(client) = imp.client.upgrade() else {
            return;
        };
        let Some(entry) = imp
            .proxies
            .borrow()
            .iter()
            .find(|p| p.id == proxy_id)
            .cloned()
        else {
            return;
        };
        if imp.busy.replace(true) {
            return;
        }

        let client_id = client.id();
        let client_manager = client.client_manager_();

        utils::spawn(clone!(
            #[weak(rename_to = obj)]
            self,
            async move {
                let result = client_manager
                    .remove_proxy_all(client_id, proxy_id, entry.proxy)
                    .await;
                let imp = obj.imp();
                imp.busy.set(false);
                if imp.closed.get() {
                    return;
                }

                match result {
                    Ok(()) => {
                        imp.proxies.borrow_mut().retain(|p| p.id != proxy_id);
                        if let Some(widgets) = imp.rows.borrow_mut().remove(&proxy_id) {
                            imp.saved_group.remove(&widgets.row);
                        }
                        let proxies_empty = imp.proxies.borrow().is_empty();
                        imp.refresh_button.set_sensitive(!proxies_empty);
                        if proxies_empty {
                            obj.render_proxies();
                        } else {
                            obj.sync_enable_switch(&imp.proxies.borrow());
                        }
                        obj.emit_proxy_state_changed();
                        obj.show_toast(gettext("Proxy removed"));
                    }
                    Err(err) => {
                        log::warn!("Failed to remove proxy {proxy_id}: {err:?}");
                        obj.show_toast(gettext_f(
                            "Could not remove proxy: {error}",
                            &[("error", &err.message)],
                        ));
                    }
                }
            }
        ));
    }

    fn open_edit_form(&self, proxy_id: i32) {
        let Some(entry) = self
            .imp()
            .proxies
            .borrow()
            .iter()
            .find(|p| p.id == proxy_id)
            .cloned()
        else {
            return;
        };

        match entry.proxy.r#type {
            tdlib::enums::ProxyType::Socks5(_) => self.open_socks5_form(Some(entry)),
            tdlib::enums::ProxyType::Mtproto(_) => self.open_mtproto_form(Some(entry)),
            tdlib::enums::ProxyType::Http(_) => {
                self.show_toast(gettext("Editing HTTP proxies is not supported."));
            }
            tdlib::enums::ProxyType::Web(_) => {
                self.show_toast(gettext("Editing Web proxies is not supported."));
            }
        }
    }

    fn open_socks5_form(&self, editing: Option<tdlib::types::AddedProxy>) {
        let imp = self.imp();
        self.clear_form_errors();

        match &editing {
            Some(entry) => {
                imp.socks5_page.set_title(&gettext("Edit SOCKS5 Proxy"));
                imp.socks_save_button.set_label(&gettext("Save Changes"));
                imp.socks_server_row.set_text(&entry.proxy.server);
                imp.socks_port_row.set_text(&entry.proxy.port.to_string());
                if let tdlib::enums::ProxyType::Socks5(ref socks) = entry.proxy.r#type {
                    imp.socks_username_row.set_text(&socks.username);
                    imp.socks_password_row.set_text(&socks.password);
                }
                imp.socks_enable_switch.set_active(entry.is_enabled);
            }
            None => {
                imp.socks5_page.set_title(&gettext("Add SOCKS5 Proxy"));
                imp.socks_save_button.set_label(&gettext("Add Proxy"));
                imp.socks_server_row.set_text("");
                imp.socks_port_row.set_text("");
                imp.socks_username_row.set_text("");
                imp.socks_password_row.set_text("");
                imp.socks_enable_switch.set_active(true);
            }
        }

        imp.editing_proxy.replace(editing);
        imp.navigation_view.push_by_tag("socks5");
    }

    fn open_mtproto_form(&self, editing: Option<tdlib::types::AddedProxy>) {
        let imp = self.imp();
        self.clear_form_errors();

        match &editing {
            Some(entry) => {
                imp.mtproto_page.set_title(&gettext("Edit MTProto Proxy"));
                imp.mtproto_save_button.set_label(&gettext("Save Changes"));
                imp.mtproto_server_row.set_text(&entry.proxy.server);
                imp.mtproto_port_row.set_text(&entry.proxy.port.to_string());
                if let tdlib::enums::ProxyType::Mtproto(ref mtproto) = entry.proxy.r#type {
                    imp.mtproto_secret_row.set_text(&mtproto.secret);
                }
                imp.mtproto_enable_switch.set_active(entry.is_enabled);
            }
            None => {
                imp.mtproto_page.set_title(&gettext("Add MTProto Proxy"));
                imp.mtproto_save_button.set_label(&gettext("Add Proxy"));
                imp.mtproto_server_row.set_text("");
                imp.mtproto_port_row.set_text("");
                imp.mtproto_secret_row.set_text("");
                imp.mtproto_enable_switch.set_active(true);
            }
        }

        imp.editing_proxy.replace(editing);
        imp.navigation_view.push_by_tag("mtproto");
    }

    fn save_socks5_form(&self) {
        let imp = self.imp();
        if imp.busy.get() {
            return;
        }
        let server = imp.socks_server_row.text().trim().to_owned();
        if server.is_empty() {
            imp.socks_error_label
                .set_text(&gettext("Please enter a server address."));
            imp.socks_error_label.set_visible(true);
            return;
        }
        let Some(port) = validate_port(&imp.socks_port_row.text()) else {
            imp.socks_error_label
                .set_text(&gettext("Please enter a valid port (1–65535)."));
            imp.socks_error_label.set_visible(true);
            return;
        };

        let proxy = tdlib::types::Proxy {
            server,
            port,
            r#type: tdlib::enums::ProxyType::Socks5(tdlib::types::ProxyTypeSocks5 {
                username: imp.socks_username_row.text().trim().to_owned(),
                password: imp.socks_password_row.text().to_string(),
            }),
        };
        let enable = imp.socks_enable_switch.is_active();
        let editing = imp.editing_proxy.borrow().clone();
        self.submit_proxy_form(proxy, enable, editing, true);
    }

    fn save_mtproto_form(&self) {
        let imp = self.imp();
        if imp.busy.get() {
            return;
        }
        let server = imp.mtproto_server_row.text().trim().to_owned();
        if server.is_empty() {
            imp.mtproto_error_label
                .set_text(&gettext("Please enter a server address."));
            imp.mtproto_error_label.set_visible(true);
            return;
        }
        let Some(port) = validate_port(&imp.mtproto_port_row.text()) else {
            imp.mtproto_error_label
                .set_text(&gettext("Please enter a valid port (1–65535)."));
            imp.mtproto_error_label.set_visible(true);
            return;
        };
        let Some(secret) = normalize_mtproto_secret(&imp.mtproto_secret_row.text()) else {
            imp.mtproto_error_label
                .set_text(&gettext("Please enter a valid MTProto secret."));
            imp.mtproto_error_label.set_visible(true);
            return;
        };

        let proxy = tdlib::types::Proxy {
            server,
            port,
            r#type: tdlib::enums::ProxyType::Mtproto(tdlib::types::ProxyTypeMtproto { secret }),
        };
        let enable = imp.mtproto_enable_switch.is_active();
        let editing = imp.editing_proxy.borrow().clone();
        self.submit_proxy_form(proxy, enable, editing, false);
    }

    fn submit_proxy_form(
        &self,
        proxy: tdlib::types::Proxy,
        enable: bool,
        editing: Option<tdlib::types::AddedProxy>,
        is_socks5: bool,
    ) {
        let imp = self.imp();
        let Some(client) = imp.client.upgrade() else {
            return;
        };
        if imp.busy.replace(true) {
            return;
        }

        self.clear_form_errors();
        let save_button = if is_socks5 {
            imp.socks_save_button.get()
        } else {
            imp.mtproto_save_button.get()
        };
        let error_label = if is_socks5 {
            imp.socks_error_label.get()
        } else {
            imp.mtproto_error_label.get()
        };
        let previous_label = save_button.label();
        save_button.set_sensitive(false);
        save_button.set_label(&gettext("Saving…"));

        let client_id = client.id();
        let client_manager = client.client_manager_();
        let is_edit = editing.is_some();

        utils::spawn(clone!(
            #[weak(rename_to = obj)]
            self,
            async move {
                let result = match editing {
                    Some(existing) => {
                        client_manager
                            .edit_proxy_all(
                                client_id,
                                existing.id,
                                existing.proxy,
                                proxy,
                                enable,
                                existing.comment,
                            )
                            .await
                    }
                    None => client_manager.add_proxy_all(client_id, proxy, enable).await,
                };
                let imp = obj.imp();
                imp.busy.set(false);
                if imp.closed.get() {
                    return;
                }
                save_button.set_sensitive(true);
                if let Some(label) = previous_label {
                    save_button.set_label(&label);
                }

                match result {
                    Ok(_) => {
                        imp.editing_proxy.take();
                        imp.navigation_view.pop();
                        obj.load_proxies();
                        obj.show_toast(if is_edit {
                            gettext("Proxy updated")
                        } else {
                            gettext("Proxy added")
                        });
                    }
                    Err(err) => {
                        log::warn!("Failed to save proxy: {err:?}");
                        error_label.set_text(&err.message);
                        error_label.set_visible(true);
                    }
                }
            }
        ));
    }
}
