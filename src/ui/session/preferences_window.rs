use std::cell::Cell;
use std::cell::OnceCell;
use std::sync::OnceLock;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::gettext;
use glib::clone;
use gtk::gdk;
use gtk::gio;
use gtk::glib;
use gtk::CompositeTemplate;

use crate::config;
use crate::model;
use crate::ui;
use crate::utils;

mod imp {
    use super::*;

    #[derive(Debug, Default, CompositeTemplate)]
    #[template(resource = "/app/drey/paper-plane/ui/session/preferences_window.ui")]
    pub(crate) struct PreferencesWindow {
        pub(super) session: OnceCell<ui::Session>,
        pub(super) allow_close: Cell<bool>,
        pub(super) confirming_close: Cell<bool>,
        #[template_child]
        pub(super) photo_viewer: TemplateChild<ui::ProfilePhotoViewer>,
        #[template_child]
        pub(super) profile_page: TemplateChild<ui::ProfilePreferencesPage>,
        #[template_child]
        pub(super) split_view: TemplateChild<adw::NavigationSplitView>,
        #[template_child]
        pub(super) sidebar: TemplateChild<adw::ViewSwitcherSidebar>,
        #[template_child]
        pub(super) stack: TemplateChild<adw::ViewStack>,
        #[template_child]
        pub(super) content_page: TemplateChild<adw::NavigationPage>,
        #[template_child]
        pub(super) navigation_view: TemplateChild<adw::NavigationView>,
        #[template_child]
        pub(super) preferences_page: TemplateChild<adw::NavigationPage>,
        #[template_child]
        pub(super) toast_overlay: TemplateChild<adw::ToastOverlay>,
        #[template_child]
        pub(super) follow_system_colors_switch: TemplateChild<gtk::Switch>,
        #[template_child]
        pub(super) dark_theme_switch: TemplateChild<gtk::Switch>,
        #[template_child]
        pub(super) run_in_background_switch: TemplateChild<gtk::Switch>,
        #[template_child]
        pub(super) cache_size_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub(super) private_downloads: TemplateChild<adw::PreferencesGroup>,
        #[template_child]
        pub(super) group_downloads: TemplateChild<adw::PreferencesGroup>,
        #[template_child]
        pub(super) channel_downloads: TemplateChild<adw::PreferencesGroup>,
        #[template_child]
        pub(super) private_downloads_row: TemplateChild<adw::ActionRow>,
        #[template_child]
        pub(super) group_downloads_row: TemplateChild<adw::ActionRow>,
        #[template_child]
        pub(super) channel_downloads_row: TemplateChild<adw::ActionRow>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for PreferencesWindow {
        const NAME: &'static str = "PaplPreferencesWindow";
        type Type = super::PreferencesWindow;
        type ParentType = adw::Window;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();

            klass.install_action("preferences.close", None, |widget, _, _| {
                if widget.imp().photo_viewer.is_visible() {
                    widget.imp().photo_viewer.close();
                } else if !widget.imp().navigation_view.pop() {
                    widget.close();
                }
            });
            klass.add_binding_action(
                gdk::Key::Escape,
                gdk::ModifierType::empty(),
                "preferences.close",
            );

            klass.install_action_async(
                "preferences.clear-cache",
                None,
                |widget, _, _| async move {
                    widget.clear_cache().await;
                },
            );
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for PreferencesWindow {
        fn properties() -> &'static [glib::ParamSpec] {
            static PROPERTIES: OnceLock<Vec<glib::ParamSpec>> = OnceLock::new();
            PROPERTIES.get_or_init(|| {
                vec![glib::ParamSpecObject::builder::<ui::Session>("session")
                    .construct_only()
                    .build()]
            })
        }

        fn set_property(&self, _id: usize, value: &glib::Value, pspec: &glib::ParamSpec) {
            match pspec.name() {
                "session" => self.session.set(value.get().unwrap()).unwrap(),
                _ => unimplemented!(),
            }
        }

        fn property(&self, _id: usize, pspec: &glib::ParamSpec) -> glib::Value {
            let obj = self.obj();

            match pspec.name() {
                "session" => obj.session().to_value(),
                _ => unimplemented!(),
            }
        }

        fn constructed(&self) {
            self.parent_constructed();

            let obj = self.obj();

            // If the system supports color schemes, load the 'Follow system colors'
            // switch state, otherwise make that switch insensitive
            let style_manager = adw::StyleManager::default();
            if style_manager.system_supports_color_schemes() {
                let settings = gio::Settings::new(config::APP_ID);
                let follow_system_colors = settings.string("color-scheme") == "default";
                self.follow_system_colors_switch
                    .set_active(follow_system_colors);
            } else {
                self.follow_system_colors_switch.set_sensitive(false);
            }

            self.profile_page
                .set_session(obj.session().model().unwrap());
            obj.setup_bindings();
            obj.setup_automatic_downloads();

            utils::spawn(clone!(
                #[weak]
                obj,
                async move {
                    obj.calculate_cache_size().await;
                }
            ));
        }
    }

    impl WidgetImpl for PreferencesWindow {}
    impl WindowImpl for PreferencesWindow {
        fn close_request(&self) -> glib::Propagation {
            if !self.allow_close.get() && self.profile_page.has_changes() {
                let obj = self.obj();
                if self.profile_page.is_busy() {
                    utils::show_toast(
                        &*self.profile_page,
                        gettext("Wait for the current change to finish saving."),
                    );
                } else if !self.confirming_close.replace(true) {
                    utils::spawn(clone!(
                        #[weak]
                        obj,
                        async move {
                            let dialog = adw::MessageDialog::new(
                                Some(&obj),
                                Some(&gettext("Discard Profile Changes?")),
                                Some(&gettext("Your unsaved profile changes will be lost.")),
                            );
                            dialog.add_responses(&[
                                ("keep", &gettext("_Keep Editing")),
                                ("discard", &gettext("_Discard")),
                            ]);
                            dialog.set_close_response("keep");
                            dialog.set_default_response(Some("keep"));
                            dialog.set_response_appearance(
                                "discard",
                                adw::ResponseAppearance::Destructive,
                            );
                            let response = dialog.choose_future().await;
                            obj.imp().confirming_close.set(false);
                            if response == "discard" {
                                obj.imp().allow_close.set(true);
                                obj.close();
                            }
                        }
                    ));
                }
                glib::Propagation::Stop
            } else {
                self.parent_close_request()
            }
        }
    }
    impl AdwWindowImpl for PreferencesWindow {}
}

glib::wrapper! {
    pub(crate) struct PreferencesWindow(ObjectSubclass<imp::PreferencesWindow>)
        @extends gtk::Widget, gtk::Window, adw::Window,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::Native, gtk::Root, gtk::ShortcutManager, gio::ActionGroup, gio::ActionMap;
}

impl PreferencesWindow {
    pub(crate) fn new(parent_window: Option<&gtk::Window>, session: &ui::Session) -> Self {
        glib::Object::builder()
            .property("transient-for", parent_window)
            .property("session", session)
            .build()
    }

    fn setup_bindings(&self) {
        let imp = self.imp();

        imp.stack.connect_visible_child_notify(clone!(
            #[weak(rename_to = obj)]
            self,
            move |_| {
                obj.update_category_title();
            }
        ));
        self.update_category_title();

        imp.profile_page.connect_local(
            "view-photos",
            false,
            clone!(
                #[weak(rename_to = obj)]
                self,
                #[upgrade_or]
                None,
                move |_| {
                    let imp = obj.imp();
                    imp.photo_viewer.show_profile(
                        imp.profile_page.session(),
                        imp.profile_page.photo(),
                        imp.profile_page.public_photo(),
                    );
                    None
                }
            ),
        );
        imp.photo_viewer.connect_local(
            "closed",
            false,
            clone!(
                #[weak(rename_to = obj)]
                self,
                #[upgrade_or]
                None,
                move |_| {
                    obj.imp().profile_page.focus_avatar();
                    None
                }
            ),
        );
        imp.photo_viewer.connect_local(
            "photo-deleted",
            false,
            clone!(
                #[weak(rename_to = obj)]
                self,
                #[upgrade_or]
                None,
                move |values| {
                    let page = obj.imp().profile_page.get();
                    page.photo_deleted(values[1].get::<i64>().unwrap());
                    utils::spawn(async move {
                        page.refresh_avatar().await;
                    });
                    None
                }
            ),
        );

        imp.navigation_view
            .property_expression_weak("visible-page")
            .chain_property::<adw::NavigationPage>("title")
            .bind(&imp.content_page.get(), "title", Some(self));

        let split_view = &*imp.split_view;
        let navigation_view = &*imp.navigation_view;
        let preferences_page = &*imp.preferences_page;
        imp.sidebar.connect_activated(clone!(
            #[weak]
            split_view,
            #[weak]
            navigation_view,
            #[weak]
            preferences_page,
            move |_| {
                navigation_view.pop_to_page(&preferences_page);
                split_view.set_show_content(true);
            }
        ));

        // 'Run in background' switch
        gio::Settings::new(config::APP_ID)
            .bind(
                "run-in-background",
                &*imp.run_in_background_switch,
                "active",
            )
            .build();

        // 'Follow system colors' switch state handling
        imp.follow_system_colors_switch
            .connect_active_notify(|switch| {
                let style_manager = adw::StyleManager::default();
                let settings = gio::Settings::new(config::APP_ID);
                if switch.is_active() {
                    // Prefer light theme unless the system prefers dark colors
                    style_manager.set_color_scheme(adw::ColorScheme::PreferLight);
                    settings.set_string("color-scheme", "default").unwrap();
                } else {
                    // Set default state for the dark theme switch
                    style_manager.set_color_scheme(adw::ColorScheme::ForceLight);
                    settings.set_string("color-scheme", "light").unwrap();
                }
            });

        // 'Dark theme' switch state handling
        let follow_system_colors_switch = &*imp.follow_system_colors_switch;
        imp.dark_theme_switch.connect_active_notify(clone!(
            #[weak]
            follow_system_colors_switch,
            move |switch| {
                if !follow_system_colors_switch.is_active() {
                    let style_manager = adw::StyleManager::default();
                    let settings = gio::Settings::new(config::APP_ID);
                    if switch.is_active() {
                        // Dark mode
                        style_manager.set_color_scheme(adw::ColorScheme::ForceDark);
                        settings.set_string("color-scheme", "dark").unwrap();
                    } else {
                        // Light mode
                        style_manager.set_color_scheme(adw::ColorScheme::ForceLight);
                        settings.set_string("color-scheme", "light").unwrap();
                    }
                }
            }
        ));

        // Make the 'Dark theme' switch insensitive if the 'Follow system colors'
        // switch is active
        imp.follow_system_colors_switch
            .bind_property("active", &*imp.dark_theme_switch, "sensitive")
            .flags(glib::BindingFlags::SYNC_CREATE | glib::BindingFlags::INVERT_BOOLEAN)
            .build();

        // Have the 'Dark theme' switch state always updated with the dark state
        let style_manager = adw::StyleManager::default();
        style_manager
            .bind_property("dark", &*imp.dark_theme_switch, "active")
            .flags(glib::BindingFlags::SYNC_CREATE)
            .build();
    }

    fn update_category_title(&self) {
        let imp = self.imp();
        let title = imp
            .stack
            .visible_child()
            .and_then(|child| imp.stack.page(&child).title())
            .unwrap_or_else(|| gettext("Preferences").into());
        imp.preferences_page.set_title(&title);
    }

    fn setup_automatic_downloads(&self) {
        let imp = self.imp();
        let settings = gio::Settings::new(config::APP_ID);
        settings.connect_changed(
            None,
            clone!(
                #[weak(rename_to = obj)]
                self,
                move |settings, key| {
                    if key.starts_with("auto-download-") && !key.ends_with("-max-size") {
                        obj.update_download_summaries(settings);
                    }
                }
            ),
        );
        self.update_download_summaries(&settings);
        for (scope, group) in [
            (model::AutoDownloadScope::Private, &*imp.private_downloads),
            (model::AutoDownloadScope::Group, &*imp.group_downloads),
            (model::AutoDownloadScope::Channel, &*imp.channel_downloads),
        ] {
            for kind in model::AutoDownloadKind::ALL {
                let row = adw::ExpanderRow::builder()
                    .title(Self::download_kind_title(kind))
                    .show_enable_switch(true)
                    .build();
                let adjustment = gtk::Adjustment::new(1.0, 1.0, 4000.0, 1.0, 10.0, 0.0);
                let size_row = adw::SpinRow::builder()
                    .title(gettext("Maximum Size (MB)"))
                    .adjustment(&adjustment)
                    .digits(0)
                    .numeric(true)
                    .snap_to_ticks(true)
                    .build();
                row.add_row(&size_row);
                group.add(&row);

                settings
                    .bind(&kind.limit_key(scope), &adjustment, "value")
                    .mapping(|value, _| Some(f64::from(value.get::<u32>()?).to_value()))
                    .set_mapping(|value, _| {
                        Some((value.get::<f64>().ok()?.round() as u32).to_variant())
                    })
                    .build();
                settings
                    .bind(&kind.enabled_key(scope), &row, "enable-expansion")
                    .build();
                adjustment.connect_value_changed(clone!(
                    #[weak]
                    row,
                    move |adjustment| {
                        row.set_subtitle(
                            &gettext("Up to {} MB")
                                .replace("{}", &(adjustment.value() as u32).to_string()),
                        );
                    }
                ));
                row.set_subtitle(
                    &gettext("Up to {} MB").replace("{}", &(adjustment.value() as u32).to_string()),
                );
            }
        }
    }

    fn download_kind_title(kind: model::AutoDownloadKind) -> String {
        match kind {
            model::AutoDownloadKind::VoiceAndVideoMessages => gettext("Voice and Video Messages"),
            model::AutoDownloadKind::Photo => gettext("Photos"),
            model::AutoDownloadKind::Animation => gettext("GIFs"),
            model::AutoDownloadKind::Video => gettext("Videos"),
            model::AutoDownloadKind::Audio => gettext("Music"),
            model::AutoDownloadKind::Document => gettext("Files"),
        }
    }

    fn update_download_summaries(&self, settings: &gio::Settings) {
        let imp = self.imp();
        for (scope, row) in [
            (
                model::AutoDownloadScope::Private,
                &*imp.private_downloads_row,
            ),
            (model::AutoDownloadScope::Group, &*imp.group_downloads_row),
            (
                model::AutoDownloadScope::Channel,
                &*imp.channel_downloads_row,
            ),
        ] {
            let enabled = model::AutoDownloadKind::ALL
                .into_iter()
                .filter(|kind| settings.boolean(&kind.enabled_key(scope)))
                .map(Self::download_kind_title)
                .collect::<Vec<_>>();
            row.set_subtitle(&enabled.join(", "));
        }
    }

    async fn calculate_cache_size(&self) {
        let client_id = self.session().model().unwrap().client_().id();
        match tdlib::functions::get_storage_statistics(0, client_id).await {
            Ok(tdlib::enums::StorageStatistics::StorageStatistics(data)) => {
                let size = glib::format_size(data.size as u64);
                self.imp().cache_size_label.set_label(&size);
            }
            Err(e) => {
                log::warn!("Error getting the storage statistics: {e:?}");
            }
        }
    }

    async fn clear_cache(&self) {
        let client_id = self.session().model().unwrap().client_().id();
        match tdlib::functions::optimize_storage(
            0,
            0,
            0,
            0,
            Vec::new(),
            Vec::new(),
            Vec::new(),
            false,
            0,
            client_id,
        )
        .await
        {
            Ok(tdlib::enums::StorageStatistics::StorageStatistics(data)) => {
                let size = glib::format_size(data.size as u64);
                self.imp().cache_size_label.set_label(&size);

                self.imp()
                    .toast_overlay
                    .add_toast(adw::Toast::new(&gettext("Cache cleared")));
            }
            Err(e) => {
                log::warn!("Error optimizing the storage: {e:?}");
            }
        }
    }

    pub(crate) fn select_page(&self, name: &str) {
        let imp = self.imp();
        if imp.stack.child_by_name(name).is_some() {
            imp.stack.set_visible_child_name(name);
            imp.navigation_view.pop_to_page(&*imp.preferences_page);
            imp.split_view.set_show_content(true);
        }
    }

    pub(crate) fn session(&self) -> &ui::Session {
        self.imp().session.get().unwrap()
    }
}
