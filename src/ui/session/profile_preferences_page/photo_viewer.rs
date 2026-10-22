use std::cell::Cell;
use std::cell::RefCell;
use std::path::Path;
use std::sync::OnceLock;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::gettext;
use glib::clone;
use gtk::gdk;
use gtk::gio;
use gtk::glib;
use gtk::CompositeTemplate;
use tdlib::enums;
use tdlib::functions;
use tdlib::types;

use crate::model;
use crate::utils;

mod imp {
    use super::*;

    #[derive(Debug, Default, CompositeTemplate)]
    #[template(
        resource = "/app/drey/paper-plane/ui/session/profile_preferences_page/photo_viewer.ui"
    )]
    pub(crate) struct ProfilePhotoViewer {
        pub(super) session: glib::WeakRef<model::ClientStateSession>,
        pub(super) photos: RefCell<Vec<types::ChatPhoto>>,
        pub(super) public_photo: RefCell<Option<types::ChatPhoto>>,
        pub(super) current: Cell<usize>,
        pub(super) offset: Cell<i32>,
        pub(super) total: Cell<i32>,
        pub(super) has_more: Cell<bool>,
        pub(super) loading: Cell<bool>,
        pub(super) deleting: Cell<bool>,
        pub(super) epoch: Cell<u64>,
        pub(super) generation: Cell<u64>,
        pub(super) retry_history: Cell<bool>,
        #[template_child]
        pub(super) picture: TemplateChild<gtk::Picture>,
        #[template_child]
        pub(super) menu_button: TemplateChild<gtk::MenuButton>,
        #[template_child]
        pub(super) counter: TemplateChild<gtk::Label>,
        #[template_child]
        pub(super) close_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub(super) previous_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub(super) next_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub(super) photo_kind: TemplateChild<gtk::Label>,
        #[template_child]
        pub(super) status: TemplateChild<gtk::Label>,
        #[template_child]
        pub(super) spinner: TemplateChild<gtk::Spinner>,
        #[template_child]
        pub(super) retry_button: TemplateChild<gtk::Button>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for ProfilePhotoViewer {
        const NAME: &'static str = "PaplProfilePhotoViewer";
        type Type = super::ProfilePhotoViewer;
        type ParentType = adw::Bin;
        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
            klass.install_action_async("profile-photo.delete", None, |obj, _, _| async move {
                obj.delete_current().await;
            });
        }
        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for ProfilePhotoViewer {
        fn signals() -> &'static [glib::subclass::Signal] {
            static SIGNALS: OnceLock<Vec<glib::subclass::Signal>> = OnceLock::new();
            SIGNALS.get_or_init(|| {
                vec![
                    glib::subclass::Signal::builder("closed").build(),
                    glib::subclass::Signal::builder("photo-deleted")
                        .param_types([i64::static_type()])
                        .build(),
                ]
            })
        }
        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();
            let menu = gio::Menu::new();
            menu.append(Some(&gettext("Delete Photo")), Some("profile-photo.delete"));
            self.menu_button.set_menu_model(Some(&menu));
            self.close_button.connect_clicked(clone!(
                #[weak]
                obj,
                move |_| {
                    obj.close();
                }
            ));
            self.previous_button.connect_clicked(clone!(
                #[weak]
                obj,
                move |_| {
                    obj.previous();
                }
            ));
            self.next_button.connect_clicked(clone!(
                #[weak]
                obj,
                move |_| {
                    obj.next();
                }
            ));
            self.retry_button.connect_clicked(clone!(
                #[weak]
                obj,
                move |_| {
                    if obj.imp().retry_history.get() {
                        obj.fetch_more(false);
                    } else {
                        obj.display_current();
                    }
                }
            ));
            let keys = gtk::EventControllerKey::new();
            keys.connect_key_pressed(clone!(
                #[weak]
                obj,
                #[upgrade_or]
                glib::Propagation::Proceed,
                move |_, key, _, _| {
                    match key {
                        gdk::Key::Escape => obj.close(),
                        gdk::Key::Left => obj.previous(),
                        gdk::Key::Right => obj.next(),
                        _ => return glib::Propagation::Proceed,
                    }
                    glib::Propagation::Stop
                }
            ));
            obj.add_controller(keys);
        }
        fn dispose(&self) {
            self.epoch.set(self.epoch.get().wrapping_add(1));
            self.generation.set(self.generation.get().wrapping_add(1));
            self.dispose_template();
        }
    }
    impl WidgetImpl for ProfilePhotoViewer {}
    impl BinImpl for ProfilePhotoViewer {}
}

glib::wrapper! {
    pub(crate) struct ProfilePhotoViewer(ObjectSubclass<imp::ProfilePhotoViewer>)
        @extends gtk::Widget, adw::Bin,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl ProfilePhotoViewer {
    pub(crate) fn show_profile(
        &self,
        session: &model::ClientStateSession,
        photo: Option<types::ChatPhoto>,
        public: Option<types::ChatPhoto>,
    ) {
        let imp = self.imp();
        imp.epoch.set(imp.epoch.get().wrapping_add(1));
        imp.session.set(Some(session));
        imp.photos.replace(photo.into_iter().collect());
        if let Some(public) = &public {
            if !imp
                .photos
                .borrow()
                .iter()
                .any(|photo| photo.id == public.id)
            {
                imp.photos.borrow_mut().push(public.clone());
            }
        }
        imp.public_photo.replace(public);
        imp.current.set(0);
        imp.offset.set(0);
        imp.total.set(0);
        imp.has_more.set(true);
        imp.loading.set(false);
        self.set_visible(true);
        self.grab_focus();
        self.display_current();
        self.fetch_more(false);
    }

    pub(crate) fn close(&self) {
        let imp = self.imp();
        imp.epoch.set(imp.epoch.get().wrapping_add(1));
        imp.generation.set(imp.generation.get().wrapping_add(1));
        imp.photos.borrow_mut().clear();
        imp.picture.set_paintable(gdk::Paintable::NONE);
        imp.spinner.set_spinning(false);
        imp.loading.set(false);
        self.set_visible(false);
        self.emit_by_name::<()>("closed", &[]);
    }

    fn current_photo(&self) -> Option<types::ChatPhoto> {
        self.imp()
            .photos
            .borrow()
            .get(self.imp().current.get())
            .cloned()
    }
    fn is_public(&self, id: i64) -> bool {
        self.imp()
            .public_photo
            .borrow()
            .as_ref()
            .is_some_and(|photo| photo.id == id)
    }

    fn previous(&self) {
        if self.imp().current.get() > 0 && !self.imp().deleting.get() {
            self.imp().current.set(self.imp().current.get() - 1);
            self.display_current();
        }
    }

    fn next(&self) {
        let imp = self.imp();
        if imp.deleting.get() {
            return;
        }
        let next = imp.current.get() + 1;
        let at_public = imp
            .photos
            .borrow()
            .get(next)
            .is_some_and(|photo| self.is_public(photo.id));
        if imp.has_more.get() && (next >= imp.photos.borrow().len() || at_public) {
            self.fetch_more(true);
        } else if next < imp.photos.borrow().len() {
            imp.current.set(next);
            self.display_current();
        }
    }

    fn update_navigation(&self) {
        let imp = self.imp();
        let len = imp.photos.borrow().len();
        let total =
            (imp.total.get() as usize + usize::from(imp.public_photo.borrow().is_some())).max(len);
        imp.counter.set_label(&format!(
            "{} / {}",
            (imp.current.get() + 1).min(total),
            total
        ));
        imp.previous_button.set_visible(total > 1);
        imp.next_button.set_visible(total > 1 || imp.has_more.get());
        imp.previous_button
            .set_sensitive(imp.current.get() > 0 && !imp.deleting.get());
        imp.next_button.set_sensitive(
            !imp.loading.get()
                && !imp.deleting.get()
                && (imp.current.get() + 1 < len || imp.has_more.get()),
        );
        imp.menu_button
            .set_sensitive(len != 0 && !imp.deleting.get());
    }

    fn error(&self, message: &str, history: bool) {
        let imp = self.imp();
        imp.status.set_label(message);
        imp.status.set_visible(true);
        imp.retry_history.set(history);
        imp.retry_button.set_visible(true);
        imp.spinner.set_spinning(false);
        imp.spinner.set_visible(false);
    }

    fn fetch_more(&self, advance: bool) {
        let imp = self.imp();
        if !imp.has_more.get() || imp.loading.replace(true) {
            return;
        }
        let Some(session) = imp.session.upgrade() else {
            imp.loading.set(false);
            return;
        };
        let epoch = imp.epoch.get();
        let offset = imp.offset.get();
        let requested_id = self.current_photo().map(|photo| photo.id);
        imp.status.set_label(&gettext("Loading photos…"));
        imp.status.set_visible(true);
        imp.retry_button.set_visible(false);
        self.update_navigation();
        utils::spawn(clone!(
            #[weak(rename_to = obj)]
            self,
            async move {
                let result = functions::get_user_profile_photos(
                    session.me_().id(),
                    offset,
                    20,
                    session.client_().id(),
                )
                .await;
                if epoch != obj.imp().epoch.get() || !obj.is_visible() {
                    return;
                }
                let imp = obj.imp();
                imp.loading.set(false);
                match result {
                    Ok(enums::ChatPhotos::ChatPhotos(batch)) => {
                        let selected_id = obj.current_photo().map(|photo| photo.id);
                        let old_index = imp.current.get();
                        imp.offset.set(offset + batch.photos.len() as i32);
                        imp.total.set(batch.total_count);
                        imp.has_more
                            .set(!batch.photos.is_empty() && imp.offset.get() < batch.total_count);
                        let mut photos = if offset == 0 {
                            Vec::new()
                        } else {
                            imp.photos
                                .borrow()
                                .iter()
                                .filter(|photo| !obj.is_public(photo.id))
                                .cloned()
                                .collect()
                        };
                        for photo in batch.photos {
                            if !photos
                                .iter()
                                .any(|existing: &types::ChatPhoto| existing.id == photo.id)
                            {
                                photos.push(photo);
                            }
                        }
                        if let Some(public) = imp.public_photo.borrow().as_ref() {
                            if !photos.iter().any(|photo| photo.id == public.id) {
                                photos.push(public.clone());
                            }
                        }
                        let index = selected_id
                            .and_then(|id| photos.iter().position(|photo| photo.id == id))
                            .unwrap_or(old_index)
                            .min(photos.len().saturating_sub(1));
                        imp.current.set(if advance && selected_id == requested_id {
                            (index + 1).min(photos.len().saturating_sub(1))
                        } else {
                            index
                        });
                        imp.photos.replace(photos);
                        if imp.photos.borrow().is_empty() {
                            obj.close();
                        } else {
                            obj.display_current();
                        }
                    }
                    Err(error) => obj.error(&error.message, true),
                }
                obj.update_navigation();
            }
        ));
    }

    fn display_current(&self) {
        let imp = self.imp();
        imp.generation.set(imp.generation.get().wrapping_add(1));
        let generation = imp.generation.get();
        imp.picture.set_paintable(gdk::Paintable::NONE);
        imp.status.set_visible(false);
        imp.retry_button.set_visible(false);
        self.update_navigation();
        let Some(photo) = self.current_photo() else {
            return;
        };
        let public = self.is_public(photo.id);
        imp.photo_kind.set_label(&gettext("Public Photo"));
        imp.photo_kind.set_visible(public);
        if let Some(mini) = photo.minithumbnail {
            if let Ok(texture) =
                gdk::Texture::from_bytes(&glib::Bytes::from_owned(glib::base64_decode(&mini.data)))
            {
                imp.picture.set_paintable(Some(&texture));
            }
        }
        let Some(file) = photo
            .sizes
            .iter()
            .max_by_key(|size| i64::from(size.width) * i64::from(size.height))
            .map(|size| size.photo.clone())
        else {
            self.error(&gettext("This photo has no preview."), false);
            return;
        };
        let Some(session) = imp.session.upgrade() else {
            return;
        };
        imp.spinner.set_visible(true);
        imp.spinner.set_spinning(true);
        utils::spawn(clone!(
            #[weak(rename_to = obj)]
            self,
            async move {
                let result = async {
                    let file = if file.local.is_downloading_completed
                        && Path::new(&file.local.path).exists()
                    {
                        file
                    } else {
                        session
                            .download_file(file.id)
                            .await
                            .map_err(|error| error.message)?
                    };
                    gio::spawn_blocking(move || utils::decode_image_from_path(&file.local.path))
                        .await
                        .map_err(|_| gettext("Could not load this photo."))?
                        .map_err(|error| error.to_string())
                }
                .await;
                if generation != obj.imp().generation.get() || !obj.is_visible() {
                    return;
                }
                obj.imp().spinner.set_spinning(false);
                obj.imp().spinner.set_visible(false);
                match result {
                    Ok(texture) => obj.imp().picture.set_paintable(Some(&texture)),
                    Err(error) => obj.error(&error, false),
                }
            }
        ));
    }

    async fn delete_current(&self) {
        let imp = self.imp();
        if imp.deleting.replace(true) {
            return;
        }
        let Some(photo) = self.current_photo() else {
            imp.deleting.set(false);
            return;
        };
        let Some(session) = imp.session.upgrade() else {
            imp.deleting.set(false);
            return;
        };
        let epoch = imp.epoch.get();
        self.update_navigation();
        let parent = self.root().and_downcast::<gtk::Window>();
        let dialog = adw::MessageDialog::new(
            parent.as_ref(),
            Some(&gettext("Delete Profile Photo?")),
            Some(&gettext(
                "This photo will be removed from your Telegram profile.",
            )),
        );
        dialog.add_responses(&[
            ("cancel", &gettext("_Cancel")),
            ("delete", &gettext("_Delete")),
        ]);
        dialog.set_close_response("cancel");
        dialog.set_default_response(Some("cancel"));
        dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
        if dialog.choose_future().await != "delete" || epoch != imp.epoch.get() {
            imp.deleting.set(false);
            self.update_navigation();
            return;
        }
        // Invalidate a history request that may still contain the deleted photo.
        let epoch = imp.epoch.get().wrapping_add(1);
        imp.epoch.set(epoch);
        imp.loading.set(false);
        let result = functions::delete_profile_photo(photo.id, session.client_().id()).await;
        imp.deleting.set(false);
        if result.is_ok() {
            self.emit_by_name::<()>("photo-deleted", &[&photo.id]);
        }
        if epoch != imp.epoch.get() {
            if self.is_visible() {
                if result.is_ok() {
                    if self.is_public(photo.id) {
                        imp.public_photo.replace(None);
                    }
                    imp.photos.borrow_mut().retain(|item| item.id != photo.id);
                    imp.current.set(
                        imp.current
                            .get()
                            .min(imp.photos.borrow().len().saturating_sub(1)),
                    );
                }
                imp.offset.set(0);
                imp.has_more.set(true);
                imp.loading.set(false);
                self.fetch_more(false);
            }
            return;
        }
        match result {
            Ok(()) => {
                let public = self.is_public(photo.id);
                imp.photos.borrow_mut().retain(|item| item.id != photo.id);
                if public {
                    imp.public_photo.replace(None);
                } else {
                    imp.offset.set((imp.offset.get() - 1).max(0));
                    imp.total.set((imp.total.get() - 1).max(0));
                }
                imp.current.set(
                    imp.current
                        .get()
                        .min(imp.photos.borrow().len().saturating_sub(1)),
                );
                if imp.photos.borrow().is_empty() {
                    if imp.has_more.get() {
                        self.fetch_more(false);
                    } else {
                        self.close();
                    }
                } else {
                    self.display_current();
                }
            }
            Err(error) => {
                self.error(&error.message, false);
                self.imp().retry_button.set_visible(false);
            }
        }
        self.update_navigation();
    }
}
