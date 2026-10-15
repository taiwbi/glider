use std::cell::Cell;
use std::cell::OnceCell;
use std::cell::RefCell;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::gettext;
use glib::clone;
use gtk::glib;
use gtk::CompositeTemplate;

use crate::model;
use crate::ui;
use crate::utils;

mod imp {
    use super::*;

    #[derive(Debug, Default, CompositeTemplate)]
    #[template(resource = "/app/drey/paper-plane/ui/components/sticker_pack_dialog.ui")]
    pub(crate) struct StickerPackDialog {
        pub(super) session: OnceCell<model::ClientStateSession>,
        pub(super) set_id: Cell<i64>,
        pub(super) loaded: Cell<bool>,
        pub(super) installed: Cell<bool>,
        pub(super) busy: Cell<bool>,
        pub(super) closed: Cell<bool>,
        pub(super) stickers: RefCell<Vec<ui::Sticker>>,
        #[template_child]
        pub(super) toast_overlay: TemplateChild<adw::ToastOverlay>,
        #[template_child]
        pub(super) content_stack: TemplateChild<gtk::Stack>,
        #[template_child]
        pub(super) sticker_flowbox: TemplateChild<gtk::FlowBox>,
        #[template_child]
        pub(super) add_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub(super) retry_button: TemplateChild<gtk::Button>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for StickerPackDialog {
        const NAME: &'static str = "PaplStickerPackDialog";
        type Type = super::StickerPackDialog;
        type ParentType = adw::Dialog;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for StickerPackDialog {
        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();

            self.retry_button.connect_clicked(clone!(
                #[weak]
                obj,
                move |_| {
                    obj.load();
                }
            ));
            self.add_button.connect_clicked(clone!(
                #[weak]
                obj,
                move |_| {
                    utils::spawn(clone!(
                        #[weak]
                        obj,
                        async move {
                            obj.install().await;
                        }
                    ));
                }
            ));
            obj.connect_closed(|obj| {
                obj.imp().closed.set(true);
                obj.clear_stickers();
            });
        }

        fn dispose(&self) {
            self.obj().clear_stickers();
        }
    }

    impl WidgetImpl for StickerPackDialog {}
    impl AdwDialogImpl for StickerPackDialog {}
}

glib::wrapper! {
    pub(crate) struct StickerPackDialog(ObjectSubclass<imp::StickerPackDialog>)
        @extends gtk::Widget, adw::Dialog,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl StickerPackDialog {
    pub(crate) fn show(
        parent: &impl IsA<gtk::Widget>,
        set_id: i64,
        session: &model::ClientStateSession,
    ) {
        let dialog: Self = glib::Object::new();
        dialog.imp().session.set(session.clone()).unwrap();
        dialog.imp().set_id.set(set_id);
        dialog.present(Some(parent));
        dialog.load();
    }

    fn clear_stickers(&self) {
        for sticker in self.imp().stickers.take() {
            sticker.set_hovered(false);
        }
        let flowbox = &*self.imp().sticker_flowbox;
        while let Some(child) = flowbox.first_child() {
            flowbox.remove(&child);
        }
    }

    fn load(&self) {
        let imp = self.imp();
        if imp.closed.get() || imp.busy.replace(true) {
            return;
        }
        imp.loaded.set(false);
        imp.add_button.set_sensitive(false);
        imp.content_stack.set_visible_child_name("loading");
        let client_id = imp.session.get().unwrap().client_().id();
        let set_id = imp.set_id.get();

        utils::spawn(clone!(
            #[weak(rename_to = obj)]
            self,
            async move {
                let result = tdlib::functions::get_sticker_set(set_id, client_id).await;
                let imp = obj.imp();
                imp.busy.set(false);
                if imp.closed.get() {
                    return;
                }
                match result {
                    Ok(tdlib::enums::StickerSet::StickerSet(set)) => {
                        obj.set_title(&set.title);
                        imp.installed.set(set.is_installed && !set.is_archived);
                        obj.clear_stickers();

                        for sticker in set.stickers {
                            let widget: ui::Sticker = glib::Object::new();
                            widget.set_longer_side_size(76);
                            widget.set_halign(gtk::Align::Center);
                            widget.set_valign(gtk::Align::Center);
                            widget.set_tooltip_text(Some(&sticker.emoji));
                            widget.update_sticker_thumbnail(
                                sticker,
                                imp.session.get().unwrap().clone(),
                            );

                            let motion = gtk::EventControllerMotion::new();
                            motion.connect_contains_pointer_notify(clone!(
                                #[weak]
                                widget,
                                move |motion| {
                                    widget.set_hovered(motion.contains_pointer());
                                }
                            ));
                            widget.add_controller(motion);
                            imp.sticker_flowbox.append(&widget);
                            imp.stickers.borrow_mut().push(widget);
                        }

                        imp.loaded.set(true);
                        imp.content_stack.set_visible_child_name("stickers");
                        obj.update_add_button();
                    }
                    Err(e) => {
                        log::warn!("Failed to load sticker pack: {e:?}");
                        imp.content_stack.set_visible_child_name("error");
                    }
                }
            }
        ));
    }

    fn update_add_button(&self) {
        let imp = self.imp();
        imp.add_button.set_label(&if imp.installed.get() {
            gettext("Added")
        } else if imp.busy.get() {
            gettext("Adding…")
        } else {
            gettext("Add Sticker Pack")
        });
        imp.add_button
            .set_sensitive(imp.loaded.get() && !imp.installed.get() && !imp.busy.get());
    }

    async fn install(&self) {
        let imp = self.imp();
        if imp.closed.get() || !imp.loaded.get() || imp.installed.get() || imp.busy.replace(true) {
            return;
        }
        self.update_add_button();
        let client_id = imp.session.get().unwrap().client_().id();
        let result =
            tdlib::functions::change_sticker_set(imp.set_id.get(), true, false, client_id).await;
        imp.busy.set(false);
        if imp.closed.get() {
            return;
        }
        match result {
            Ok(_) => imp.installed.set(true),
            Err(e) => {
                log::warn!("Failed to install sticker pack: {e:?}");
                imp.toast_overlay.add_toast(adw::Toast::new(&gettext(
                    "Could not add the sticker pack. Please try again.",
                )));
            }
        }
        self.update_add_button();
    }
}
