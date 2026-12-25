use std::cell::Cell;
use std::cell::RefCell;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::gettext;
use glib::clone;
use gtk::glib;
use gtk::CompositeTemplate;

use super::helpers::format_ping_ms;
use super::helpers::proxy_type_label;
use crate::model;
use crate::utils;

mod imp {
    use super::*;

    #[derive(Debug, Default, CompositeTemplate)]
    #[template(resource = "/app/drey/paper-plane/ui/components/proxy_dialog/link_dialog.ui")]
    pub(crate) struct ProxyLinkDialog {
        pub(super) client: glib::WeakRef<model::Client>,
        pub(super) proxy: RefCell<Option<tdlib::types::Proxy>>,
        pub(super) parent_widget: glib::WeakRef<gtk::Widget>,
        pub(super) closed: Cell<bool>,
        pub(super) busy: Cell<bool>,

        #[template_child]
        pub(super) toast_overlay: TemplateChild<adw::ToastOverlay>,
        #[template_child]
        pub(super) type_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub(super) server_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub(super) port_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub(super) secret_row: TemplateChild<adw::ActionRow>,
        #[template_child]
        pub(super) secret_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub(super) username_row: TemplateChild<adw::ActionRow>,
        #[template_child]
        pub(super) username_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub(super) password_row: TemplateChild<adw::ActionRow>,
        #[template_child]
        pub(super) ping_spinner: TemplateChild<adw::Spinner>,
        #[template_child]
        pub(super) ping_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub(super) cancel_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub(super) add_button: TemplateChild<gtk::Button>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for ProxyLinkDialog {
        const NAME: &'static str = "PaplProxyLinkDialog";
        type Type = super::ProxyLinkDialog;
        type ParentType = adw::Dialog;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for ProxyLinkDialog {
        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();

            self.cancel_button.connect_clicked(clone!(
                #[weak]
                obj,
                move |_| {
                    obj.close();
                }
            ));

            self.add_button.connect_clicked(clone!(
                #[weak]
                obj,
                move |_| {
                    obj.add_proxy();
                }
            ));

            obj.connect_closed(|obj| {
                obj.imp().closed.set(true);
            });
        }
    }

    impl WidgetImpl for ProxyLinkDialog {}
    impl AdwDialogImpl for ProxyLinkDialog {}
}

glib::wrapper! {
    pub(crate) struct ProxyLinkDialog(ObjectSubclass<imp::ProxyLinkDialog>)
        @extends gtk::Widget, adw::Dialog,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl ProxyLinkDialog {
    pub(crate) fn show(
        parent: &impl IsA<gtk::Widget>,
        client: &model::Client,
        proxy: tdlib::types::Proxy,
    ) {
        let dialog: Self = glib::Object::new();
        let imp = dialog.imp();
        imp.client.set(Some(client));
        imp.parent_widget.set(Some(parent.as_ref()));
        imp.type_label.set_text(&proxy_type_label(&proxy.r#type));
        imp.server_label.set_text(&proxy.server);
        imp.port_label.set_text(&proxy.port.to_string());

        match &proxy.r#type {
            tdlib::enums::ProxyType::Mtproto(mtproto) => {
                imp.secret_row.set_visible(true);
                imp.secret_label.set_text(&mtproto.secret);
            }
            tdlib::enums::ProxyType::Socks5(socks) => {
                if !socks.username.is_empty() {
                    imp.username_row.set_visible(true);
                    imp.username_label.set_text(&socks.username);
                }
                if !socks.password.is_empty() {
                    imp.password_row.set_visible(true);
                }
            }
            tdlib::enums::ProxyType::Http(_) | tdlib::enums::ProxyType::Web(_) => {}
        }

        imp.proxy.replace(Some(proxy.clone()));
        dialog.present(Some(parent));
        dialog.start_ping(proxy);
    }

    fn start_ping(&self, proxy: tdlib::types::Proxy) {
        let imp = self.imp();
        let Some(client) = imp.client.upgrade() else {
            return;
        };
        let client_id = client.id();

        imp.ping_spinner.set_visible(true);
        imp.ping_label.set_text(&gettext("pinging..."));
        imp.ping_label.remove_css_class("success");
        imp.ping_label.remove_css_class("error");
        imp.ping_label.add_css_class("dim-label");
        imp.ping_label.set_tooltip_text(None);

        utils::spawn(clone!(
            #[weak(rename_to = obj)]
            self,
            async move {
                let result = tdlib::functions::ping_proxy(Some(proxy), client_id).await;
                let imp = obj.imp();
                if imp.closed.get() {
                    return;
                }

                imp.ping_spinner.set_visible(false);
                imp.ping_label.remove_css_class("dim-label");
                match result {
                    Ok(tdlib::enums::Seconds::Seconds(seconds)) => {
                        imp.ping_label.set_text(&format_ping_ms(seconds.seconds));
                        imp.ping_label.add_css_class("success");
                    }
                    Err(err) => {
                        log::debug!("Ping failed for proxy link: {err:?}");
                        imp.ping_label.set_text(&gettext("Unavailable"));
                        imp.ping_label.add_css_class("error");
                        imp.ping_label.set_tooltip_text(Some(&err.message));
                    }
                }
            }
        ));
    }

    fn add_proxy(&self) {
        let imp = self.imp();
        if imp.closed.get() || imp.busy.replace(true) {
            return;
        }
        let Some(client) = imp.client.upgrade() else {
            imp.busy.set(false);
            return;
        };
        let Some(proxy) = imp.proxy.borrow().clone() else {
            imp.busy.set(false);
            return;
        };

        imp.add_button.set_sensitive(false);
        imp.cancel_button.set_sensitive(false);
        imp.add_button.set_label(&gettext("Adding…"));

        let client_id = client.id();
        let client_manager = client.client_manager_();

        utils::spawn(clone!(
            #[weak(rename_to = obj)]
            self,
            async move {
                let result = client_manager.add_proxy_all(client_id, proxy, true).await;
                let imp = obj.imp();
                imp.busy.set(false);
                if imp.closed.get() {
                    return;
                }

                match result {
                    Ok(_) => {
                        if let Some(overlay) = imp
                            .parent_widget
                            .upgrade()
                            .and_then(|parent| parent.ancestor(adw::ToastOverlay::static_type()))
                            .and_downcast::<adw::ToastOverlay>()
                        {
                            overlay.add_toast(
                                adw::Toast::builder()
                                    .title(gettext("Proxy added and enabled"))
                                    .timeout(3)
                                    .priority(adw::ToastPriority::High)
                                    .build(),
                            );
                        }
                        obj.close();
                    }
                    Err(err) => {
                        log::warn!("Failed to add proxy from link: {err:?}");
                        imp.add_button.set_sensitive(true);
                        imp.cancel_button.set_sensitive(true);
                        imp.add_button.set_label(&gettext("_Add"));
                        imp.toast_overlay.add_toast(adw::Toast::new(&err.message));
                    }
                }
            }
        ));
    }
}
