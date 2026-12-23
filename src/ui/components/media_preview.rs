use std::cell::Cell;
use std::cell::RefCell;
use std::path::Path;
use std::sync::OnceLock;

use adw::prelude::BinExt;
use adw::subclass::prelude::*;
use gettextrs::gettext;
use glib::clone;
use gtk::gdk;
use gtk::gio;
use gtk::glib;
use gtk::graphene;
use gtk::prelude::*;

use crate::model;
use crate::utils;

mod imp {
    use super::*;

    #[derive(Debug, Default)]
    pub(crate) struct MediaPreview {
        pub(super) picture: gtk::Picture,
        pub(super) blurred: Cell<bool>,
        pub(super) available: Cell<bool>,
        pub(super) detailed: Cell<bool>,
        pub(super) thumbnail_detailed: Cell<bool>,
        pub(super) generation: Cell<u64>,
        pub(super) source: RefCell<String>,
        pub(super) mini_source: RefCell<Option<String>>,
        pub(super) mini_initialized: Cell<bool>,
        pub(super) thumbnail_id: Cell<i32>,
        pub(super) source_file_id: Cell<i32>,
        pub(super) source_local_path: RefCell<String>,
        pub(super) full_displayed: Cell<bool>,
        pub(super) thumbnail: RefCell<Option<gdk::Paintable>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for MediaPreview {
        const NAME: &'static str = "PaplMediaPreview";
        type Type = super::MediaPreview;
        type ParentType = adw::Bin;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("mediapreview");
        }
    }

    impl ObjectImpl for MediaPreview {
        fn properties() -> &'static [glib::ParamSpec] {
            static PROPERTIES: OnceLock<Vec<glib::ParamSpec>> = OnceLock::new();
            PROPERTIES.get_or_init(|| {
                vec![
                    glib::ParamSpecObject::builder::<gdk::Paintable>("paintable")
                        .read_only()
                        .build(),
                ]
            })
        }

        fn signals() -> &'static [glib::subclass::Signal] {
            static SIGNALS: OnceLock<Vec<glib::subclass::Signal>> = OnceLock::new();
            SIGNALS.get_or_init(|| {
                vec![glib::subclass::Signal::builder("load-error")
                    .param_types([String::static_type()])
                    .build()]
            })
        }

        fn property(&self, _: usize, _: &glib::ParamSpec) -> glib::Value {
            self.picture.paintable().to_value()
        }

        fn constructed(&self) {
            self.parent_constructed();
            self.picture.set_content_fit(gtk::ContentFit::Cover);
            self.obj().set_overflow(gtk::Overflow::Hidden);
            self.obj().set_child(Some(&self.picture));
            let obj = self.obj();
            self.picture.connect_paintable_notify(clone!(
                #[weak]
                obj,
                move |_| obj.notify("paintable")
            ));
        }

        fn dispose(&self) {
            self.obj().reset();
        }
    }

    impl WidgetImpl for MediaPreview {
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let obj = self.obj();
            if self.blurred.get() {
                snapshot.push_clip(&graphene::Rect::new(
                    0.0,
                    0.0,
                    obj.width() as f32,
                    obj.height() as f32,
                ));
                snapshot.push_blur(12.0);
            }
            self.parent_snapshot(snapshot);
            if self.blurred.get() {
                snapshot.pop();
                snapshot.pop();
            }
        }
    }

    impl BinImpl for MediaPreview {}
}

glib::wrapper! {
    pub(crate) struct MediaPreview(ObjectSubclass<imp::MediaPreview>)
        @extends gtk::Widget, adw::Bin,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for MediaPreview {
    fn default() -> Self {
        glib::Object::new()
    }
}

impl MediaPreview {
    pub(crate) fn set_source_file(&self, file: &tdlib::types::File) {
        let imp = self.imp();
        let same_path =
            !file.local.path.is_empty() && *imp.source_local_path.borrow() == file.local.path;
        if imp.source_file_id.get() != file.id && !same_path {
            self.reset();
        }
        imp.source_file_id.set(file.id);
        imp.source_local_path.replace(file.local.path.clone());
    }

    pub(crate) fn reset(&self) {
        self.imp().source_file_id.set(0);
        self.imp().source_local_path.borrow_mut().clear();
        self.reset_preview();
    }

    fn reset_preview(&self) {
        let imp = self.imp();
        imp.full_displayed.set(false);
        imp.generation.set(imp.generation.get().wrapping_add(1));
        imp.source.replace(String::new());
        imp.mini_source.take();
        imp.mini_initialized.set(false);
        imp.thumbnail_id.set(0);
        imp.picture.set_paintable(gdk::Paintable::NONE);
        imp.thumbnail.take();
        imp.detailed.set(false);
        imp.thumbnail_detailed.set(false);
        self.set_downloaded(false);
    }

    pub(crate) fn set_content_fit(&self, fit: gtk::ContentFit) {
        self.imp().picture.set_content_fit(fit);
    }

    pub(crate) fn set_downloaded(&self, downloaded: bool) {
        self.imp().available.set(downloaded);
        self.update_blur();
    }

    fn update_blur(&self) {
        let blurred = !self.imp().available.get() || !self.imp().detailed.get();
        if self.imp().blurred.replace(blurred) != blurred {
            self.queue_draw();
        }
    }

    pub(crate) fn show_minithumbnail(&self, thumbnail: Option<tdlib::types::Minithumbnail>) {
        let source = thumbnail.as_ref().map(|mini| mini.data.clone());
        if self.imp().mini_initialized.get() && *self.imp().mini_source.borrow() == source {
            return;
        }
        let keep_displayed = self.imp().source_file_id.get() != 0 && self.imp().detailed.get();
        if !keep_displayed {
            self.reset_preview();
        }
        self.imp().mini_initialized.set(true);
        self.imp().mini_source.replace(source);
        let texture = thumbnail.and_then(|m| {
            gdk::Texture::from_bytes(&glib::Bytes::from_owned(glib::base64_decode(&m.data))).ok()
        });
        self.imp()
            .thumbnail
            .replace(texture.clone().map(|t| t.upcast()));
        self.imp().thumbnail_detailed.set(false);
        if !keep_displayed {
            self.imp().picture.set_paintable(texture.as_ref());
        }
    }

    pub(crate) fn show_thumbnail(
        &self,
        thumbnail: Option<tdlib::types::Thumbnail>,
        mini: Option<tdlib::types::Minithumbnail>,
        session: &model::ClientStateSession,
    ) {
        self.show_minithumbnail(mini);
        let Some(thumbnail) = thumbnail else { return };
        if self.imp().thumbnail_id.replace(thumbnail.file.id) == thumbnail.file.id {
            return;
        }
        if self.imp().full_displayed.get() {
            return;
        }
        // MPEG4 thumbnails require a playback pipeline; keep the embedded still.
        if !matches!(
            thumbnail.format,
            tdlib::enums::ThumbnailFormat::Jpeg
                | tdlib::enums::ThumbnailFormat::Png
                | tdlib::enums::ThumbnailFormat::Webp
        ) {
            return;
        }
        if thumbnail.file.local.is_downloading_completed
            && Path::new(&thumbnail.file.local.path).exists()
        {
            self.load_file(thumbnail.file.local.path, true);
            return;
        }
        let generation = self.imp().generation.get();
        utils::spawn(clone!(
            #[weak(rename_to = obj)]
            self,
            #[weak]
            session,
            async move {
                if let Ok(file) = session.download_file(thumbnail.file.id).await {
                    if obj.imp().generation.get() == generation {
                        obj.load_file(file.local.path, true);
                    }
                }
            }
        ));
    }

    pub(crate) fn load_file(&self, path: String, thumbnail: bool) {
        if thumbnail && self.imp().full_displayed.get() {
            return;
        }
        if *self.imp().source.borrow() == path {
            return;
        }
        self.imp().source.replace(path.clone());
        let generation = self.imp().generation.get().wrapping_add(1);
        self.imp().generation.set(generation);
        utils::spawn(clone!(
            #[weak(rename_to = obj)]
            self,
            async move {
                let result =
                    gio::spawn_blocking(move || utils::decode_image_from_path(&path)).await;
                if obj.imp().generation.get() != generation {
                    return;
                }
                match result {
                    Ok(Ok(texture)) => {
                        if thumbnail {
                            obj.imp().thumbnail.replace(Some(texture.clone().upcast()));
                            obj.imp().thumbnail_detailed.set(true);
                        }
                        obj.imp().full_displayed.set(!thumbnail);
                        obj.imp().picture.set_paintable(Some(&texture));
                        obj.imp().detailed.set(true);
                        obj.update_blur();
                    }
                    result => {
                        obj.imp().source.replace(String::new());
                        let error = match result {
                            Ok(Err(error)) => error.to_string(),
                            Err(_) => gettext("Could not decode the image"),
                            _ => unreachable!(),
                        };
                        log::warn!("Failed to decode a media preview: {error}");
                        if !thumbnail {
                            obj.emit_by_name::<()>("load-error", &[&error]);
                        }
                    }
                }
            }
        ));
    }

    pub(crate) fn restore_thumbnail(&self) {
        self.imp().full_displayed.set(false);
        self.imp()
            .generation
            .set(self.imp().generation.get().wrapping_add(1));
        self.imp()
            .picture
            .set_paintable(self.imp().thumbnail.borrow().as_ref());
        self.imp().detailed.set(self.imp().thumbnail_detailed.get());
        self.set_downloaded(false);
    }

    pub(crate) fn connect_load_error<F: Fn(&Self, &str) + 'static>(&self, f: F) {
        self.connect_local("load-error", false, move |values| {
            f(
                &values[0].get::<Self>().unwrap(),
                &values[1].get::<String>().unwrap(),
            );
            None
        });
    }

    pub(crate) fn paintable(&self) -> Option<gdk::Paintable> {
        self.imp().picture.paintable()
    }

    pub(crate) fn set_paintable(&self, paintable: Option<&impl IsA<gdk::Paintable>>) {
        self.imp().full_displayed.set(paintable.is_some());
        self.imp()
            .generation
            .set(self.imp().generation.get().wrapping_add(1));
        self.imp().picture.set_paintable(paintable);
        self.imp().detailed.set(true);
        self.set_downloaded(true);
    }
}
