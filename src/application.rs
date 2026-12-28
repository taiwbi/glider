use std::cell::Cell;
use std::cell::OnceCell;
use std::cell::RefCell;

use adw::subclass::prelude::*;
use gettextrs::gettext;
use glib::clone;
use gtk::gio;
use gtk::glib;
use gtk::prelude::*;
use ksni::TrayMethods;

use crate::config;
use crate::fonts;
use crate::model;
use crate::tray;
use crate::ui;
use crate::utils;

mod imp {
    use super::*;

    #[derive(Debug, Default)]
    pub(crate) struct Application {
        pub(super) window: RefCell<Option<glib::WeakRef<ui::Window>>>,
        pub(super) settings: utils::PaperPlaneSettings,
        pub(super) quitting: Cell<bool>,
        pub(super) background_hold: RefCell<Option<gio::ApplicationHoldGuard>>,
        pub(super) tray: RefCell<Option<tray::TrayHandle>>,
        pub(super) tray_syncing: Cell<bool>,
        pub(super) tray_sender: OnceCell<async_channel::Sender<tray::TrayEvent>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Application {
        const NAME: &'static str = "PaplApplication";
        type Type = super::Application;
        type ParentType = adw::Application;
    }

    impl ObjectImpl for Application {}

    impl ApplicationImpl for Application {
        fn activate(&self) {
            log::debug!("GtkApplication<Application>::activate");

            self.obj().ensure_main_window();
        }

        fn open(&self, files: &[gio::File], hint: &str) {
            log::debug!(
                "GtkApplication<Application>::open (count={}, hint={hint:?})",
                files.len()
            );

            let window = self.obj().ensure_main_window();
            let uris: Vec<String> = files
                .iter()
                .map(|file| file.uri().to_string())
                .filter(|uri| !uri.is_empty())
                .collect();

            if !uris.is_empty() {
                window.open_external_uris(uris);
            }
        }

        fn startup(&self) {
            log::debug!("GtkApplication<Application>::startup");

            log::info!("Glider ({})", config::APP_ID);
            log::info!("Version: {} ({})", config::VERSION, config::PROFILE);
            log::info!("Datadir: {}", config::PKGDATADIR);

            fonts::init().expect("Failed to initialize bundled fonts");
            adw::init().expect("Failed to init GTK/libadwaita");

            gio::resources_register(
                &gio::Resource::load(config::RESOURCES_FILE)
                    .expect("Could not load gresource file"),
            );
            gio::resources_register(
                &gio::Resource::load(config::UI_RESOURCES_FILE)
                    .expect("Could not load UI gresource file"),
            );

            self.parent_startup();

            gst::init().expect("Failed to init GStreamer");
            ui::init();

            let obj = self.obj();

            // Set icons for shell
            gtk::Window::set_default_icon_name(config::APP_ID);

            obj.setup_gactions();
            obj.setup_accels();
            obj.load_color_scheme();
            obj.setup_background();
        }

        fn shutdown(&self) {
            log::debug!("GtkApplication<Application>::shutdown");

            self.obj().shutdown_tray();
            model::ClientManager::request_tdlib_shutdown();
            self.parent_shutdown();
        }
    }

    impl GtkApplicationImpl for Application {}
    impl AdwApplicationImpl for Application {}
}

glib::wrapper! {
    pub(crate) struct Application(ObjectSubclass<imp::Application>)
        @extends gio::Application, gtk::Application, adw::Application,
        @implements gio::ActionMap, gio::ActionGroup;
}

impl Default for Application {
    fn default() -> Self {
        Self::new()
    }
}

impl Application {
    pub(crate) fn new() -> Self {
        glib::Object::builder()
            .property("application-id", config::APP_ID)
            .property("flags", gio::ApplicationFlags::HANDLES_OPEN)
            .property("resource-base-path", "/app/drey/paper-plane/")
            .build()
    }

    fn existing_window(&self) -> Option<ui::Window> {
        self.imp()
            .window
            .borrow()
            .as_ref()
            .and_then(glib::WeakRef::upgrade)
    }

    fn ensure_main_window(&self) -> ui::Window {
        if let Some(window) = self.existing_window() {
            self.release_background_hold();
            window.present();
            return window;
        }

        let window = ui::Window::new(self);
        self.imp().window.replace(Some(window.downgrade()));
        window.present();
        window
    }

    fn main_window(&self) -> ui::Window {
        self.ensure_main_window()
    }

    fn setup_gactions(&self) {
        // Quit
        let action_quit = gio::SimpleAction::new("quit", None);
        action_quit.connect_activate(clone!(
            #[weak(rename_to = app)]
            self,
            move |_, _| {
                // Closing the window must not be turned into "hide to background"
                app.imp().quitting.set(true);
                app.shutdown_tray();
                app.release_background_hold();
                // This is needed to trigger the delete event and saving the window state
                if let Some(window) = app.existing_window() {
                    window.close();
                }
                app.quit();
            }
        ));
        self.add_action(&action_quit);

        // About
        let action_about = gio::SimpleAction::new("about", None);
        action_about.connect_activate(clone!(
            #[weak(rename_to = app)]
            self,
            move |_, _| {
                app.show_about_dialog();
            }
        ));
        self.add_action(&action_about);

        // Select chat
        let action_select_chat =
            gio::SimpleAction::new("select-chat", Some(glib::VariantTy::new("(ix)").unwrap()));
        action_select_chat.connect_activate(clone!(
            #[weak(rename_to = app)]
            self,
            move |_, data| {
                let (client_id, chat_id) = data.unwrap().get().unwrap();
                app.ensure_main_window().select_chat(client_id, chat_id);
            }
        ));
        self.add_action(&action_select_chat);

        // New login on production server
        let action_new_login_production_server =
            gio::SimpleAction::new("new-login-production-server", None);
        action_new_login_production_server.connect_activate(clone!(
            #[weak(rename_to = app)]
            self,
            move |_, _| {
                app.main_window()
                    .client_manager_view()
                    .add_new_client(false);
            }
        ));
        self.add_action(&action_new_login_production_server);

        // New login on test server
        let action_new_login_test_server = gio::SimpleAction::new("new-login-test-server", None);
        action_new_login_test_server.connect_activate(clone!(
            #[weak(rename_to = app)]
            self,
            move |_, _| {
                app.main_window().client_manager_view().add_new_client(true);
            }
        ));
        self.add_action(&action_new_login_test_server);
    }

    /// Whether closing the window should keep the app running in the background.
    pub(crate) fn should_run_in_background(&self) -> bool {
        !self.imp().quitting.get() && self.imp().settings.boolean("run-in-background")
    }

    /// Keeps the application alive while its window is hidden.
    pub(crate) fn hold_for_background(&self) {
        let mut hold = self.imp().background_hold.borrow_mut();
        if hold.is_none() {
            *hold = Some(self.hold());
        }
        drop(hold);
        self.sync_tray();
    }

    fn release_background_hold(&self) {
        self.imp().background_hold.borrow_mut().take();
        self.sync_tray();
    }

    fn should_show_tray(&self) -> bool {
        let imp = self.imp();
        !imp.quitting.get()
            && imp.background_hold.borrow().is_some()
            && imp.settings.boolean("run-in-background")
    }

    fn shutdown_tray(&self) {
        if let Some(handle) = self.imp().tray.borrow_mut().take() {
            let _ = handle.0.shutdown();
        }
    }

    fn setup_background(&self) {
        let settings = &self.imp().settings;

        // Handle the requests coming from the tray icon
        let (sender, receiver) = async_channel::bounded(16);
        utils::spawn(clone!(
            #[weak(rename_to = app)]
            self,
            async move {
                while let Ok(event) = receiver.recv().await {
                    match event {
                        tray::TrayEvent::Show => app.activate(),
                        tray::TrayEvent::Quit => app.activate_action("quit", None),
                    }
                }
            }
        ));
        self.imp().tray_sender.set(sender).unwrap();

        if settings.boolean("run-in-background") {
            self.request_background_portal();
        }
        self.sync_tray();

        settings.connect_changed(
            Some("run-in-background"),
            clone!(
                #[weak(rename_to = app)]
                self,
                move |settings, _| {
                    if settings.boolean("run-in-background") {
                        app.request_background_portal();
                    }
                    app.sync_tray();
                }
            ),
        );
    }

    /// Shows the tray icon while running hidden in the background, removes it otherwise.
    fn sync_tray(&self) {
        if self.imp().tray_syncing.replace(true) {
            return;
        }

        if self.should_show_tray() == self.imp().tray.borrow().is_some() {
            self.imp().tray_syncing.set(false);
            return;
        }

        utils::spawn(clone!(
            #[weak(rename_to = app)]
            self,
            async move {
                loop {
                    let want_tray = app.should_show_tray();
                    let has_tray = app.imp().tray.borrow().is_some();

                    if want_tray && !has_tray {
                        let sender = app.imp().tray_sender.get().unwrap().clone();
                        // Inside a sandbox the well-known D-Bus name can't be owned
                        let sandboxed = std::path::Path::new("/.flatpak-info").exists();
                        match tray::GliderTray::new(sender)
                            .disable_dbus_name(sandboxed)
                            .assume_sni_available(true)
                            .spawn()
                            .await
                        {
                            Ok(handle) => {
                                *app.imp().tray.borrow_mut() = Some(tray::TrayHandle(handle));
                            }
                            Err(err) => {
                                log::warn!("Failed to create the tray icon: {}", err);
                                break;
                            }
                        }
                    } else if !want_tray && has_tray {
                        let handle = app.imp().tray.borrow_mut().take();
                        if let Some(handle) = handle {
                            handle.0.shutdown().await;
                        }
                    } else {
                        break;
                    }
                }

                app.imp().tray_syncing.set(false);
            }
        ));
    }

    /// Tells the desktop (through the Background portal) that the app is allowed to run
    /// without a window, so that it shows up in the list of background apps.
    fn request_background_portal(&self) {
        utils::spawn(async {
            let result = async {
                let connection = gio::bus_get_future(gio::BusType::Session).await?;
                let options = glib::VariantDict::new(None);
                options.insert("reason", gettext("Receive message notifications"));
                options.insert("autostart", false);
                options.insert("dbus-activatable", false);
                let parameters = glib::Variant::tuple_from_iter(["".to_variant(), options.end()]);
                connection
                    .call_future(
                        Some("org.freedesktop.portal.Desktop"),
                        "/org/freedesktop/portal/desktop",
                        "org.freedesktop.portal.Background",
                        "RequestBackground",
                        Some(&parameters),
                        None,
                        gio::DBusCallFlags::NONE,
                        -1,
                    )
                    .await
            }
            .await;

            if let Err(err) = result {
                log::warn!("Failed to request background permission: {}", err);
            }
        });
    }

    // Sets up keyboard shortcuts
    fn setup_accels(&self) {
        self.set_accels_for_action("app.quit", &["<primary>q"]);
        self.set_accels_for_action("win.open-saved-messages", &["<primary>0", "<primary>KP_0"]);
    }

    fn load_color_scheme(&self) {
        let style_manager = adw::StyleManager::default();
        let settings = gio::Settings::new(config::APP_ID);
        match settings.string("color-scheme").as_ref() {
            "light" => style_manager.set_color_scheme(adw::ColorScheme::ForceLight),
            "dark" => style_manager.set_color_scheme(adw::ColorScheme::ForceDark),
            _ => style_manager.set_color_scheme(adw::ColorScheme::PreferLight),
        }
    }

    fn show_about_dialog(&self) {
        let about = adw::AboutWindow::builder()
            .transient_for(&self.main_window())
            .application_name("Glider")
            .application_icon(config::APP_ID)
            .version(config::VERSION)
            .website("https://github.com/taiwbi/glider")
            .issue_url("https://github.com/taiwbi/glider/issues")
            .support_url("https://t.me/glider_client")
            .developer_name("Mahdi Tayebi")
            .copyright("© 2021–2023 Marco Melorio")
            .license_type(gtk::License::Gpl30)
            .developers(["Mahdi Tayebi https://github.com/taiwbi"])
            .build();

        about.add_credit_section(
            Some(&gettext(
                "This is a continuation of the work of these brilliant developers, designer and sponsors:",
            )),
            &[
                "Karol Lademan https://github.com/karl0d",
                "Marco Melorio (orig. author) https://github.com/melix99",
                "Marcus Behrendt https://github.com/marhkb",
                "Yuri Izmer https://github.com/yuraiz",
                "Mateus Santos https://github.com/swyknox",
                "noëlle https://github.com/jannuary",
                "Alisson Lauffer",
                "Jordan Maris",
            ],
        );
        about.add_legal_section(
            "Maps",
            Some(&gettext(
                "<span size=\"small\">Map data by \
                <a href=\"https://www.openstreetmap.org\">OpenStreetMap</a> \
                and contributors</span>",
            )),
            gtk::License::Custom,
            Some(&gettext(
                "OpenStreetMap® is open data, licensed under the \
                <a href=\"https://opendatacommons.org/licenses/odbl\">\
                Open Data Commons Open Database License </a> (ODbL) by the \
                <a href=\"https://osmfoundation.org\">OpenStreetMap Foundation</a> (OSMF).",
            )),
        );

        about.present();
    }
}
