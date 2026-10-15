use std::cell::Cell;
use std::cell::RefCell;
use std::path::Path;

use adw::prelude::*;
use glib::clone;
use gtk::gdk;
use gtk::gio;
use gtk::glib;
use gtk::subclass::prelude::*;

use super::super::audio::format_duration;
use crate::model;
use crate::types::MessageId;
use crate::ui;
use crate::utils;

mod imp {
    use super::*;

    #[derive(Debug, Default)]
    pub(crate) struct AlbumCell {
        pub(super) message: glib::WeakRef<model::Message>,
        pub(super) handler_id: RefCell<Option<glib::SignalHandlerId>>,
        pub(super) aspect_ratio: Cell<f64>,
        pub(super) downloaded_path: RefCell<Option<String>>,
        pub(super) generation: Cell<u64>,
        pub(super) picture: gtk::Picture,
        pub(super) spoiler: ui::SpoilerBin,
        pub(super) badge: gtk::Label,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for AlbumCell {
        const NAME: &'static str = "PaplAlbumCell";
        type Type = super::AlbumCell;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("albumcell");
            klass.set_layout_manager_type::<gtk::BinLayout>();
        }
    }

    impl ObjectImpl for AlbumCell {
        fn constructed(&self) {
            self.parent_constructed();

            let obj = self.obj();

            self.aspect_ratio.set(1.0);

            self.picture.set_content_fit(gtk::ContentFit::Cover);
            self.spoiler.set_child(Some(&self.picture));
            self.spoiler.set_parent(&*obj);

            self.badge.add_css_class("osd-indicator");
            self.badge.set_halign(gtk::Align::Start);
            self.badge.set_valign(gtk::Align::Start);
            self.badge.set_margin_start(6);
            self.badge.set_margin_top(6);
            self.badge.set_visible(false);
            self.badge.set_parent(&*obj);

            let click = gtk::GestureClick::builder().button(1).build();
            click.connect_released(clone!(
                #[weak]
                obj,
                move |_, _, _, _| {
                    obj.open_media();
                }
            ));
            obj.add_controller(click);
        }

        fn dispose(&self) {
            self.spoiler.unparent();
            self.badge.unparent();
        }
    }

    impl WidgetImpl for AlbumCell {}
}

glib::wrapper! {
    pub(crate) struct AlbumCell(ObjectSubclass<imp::AlbumCell>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for AlbumCell {
    fn default() -> Self {
        Self::new()
    }
}

impl AlbumCell {
    pub(crate) fn new() -> Self {
        glib::Object::new()
    }

    pub(crate) fn aspect_ratio(&self) -> f64 {
        self.imp().aspect_ratio.get()
    }

    pub(crate) fn set_message(&self, message: &model::Message) {
        let imp = self.imp();

        if let Some(old_message) = imp.message.upgrade() {
            if let Some(handler_id) = imp.handler_id.take() {
                old_message.disconnect(handler_id);
            }
        }

        imp.message.set(Some(message));
        imp.spoiler.set_message(Some(message));
        imp.picture.set_paintable(gdk::Paintable::NONE);
        imp.downloaded_path.replace(None);

        let handler_id = message.connect_content_notify(clone!(
            #[weak(rename_to = obj)]
            self,
            move |message| {
                obj.update_content(message);
            }
        ));
        imp.handler_id.replace(Some(handler_id));

        self.update_content(message);
    }

    fn message_id(&self) -> Option<MessageId> {
        self.imp().message.upgrade().map(|message| message.id())
    }

    fn update_content(&self, message: &model::Message) {
        use tdlib::enums::MessageContent::*;

        let imp = self.imp();
        let session = message.chat_().session_();
        imp.generation.set(imp.generation.get().wrapping_add(1));

        match message.content().0 {
            MessagePhoto(mut data) => {
                imp.badge.set_visible(false);

                // Choose the right photo size based on the screen scale factor,
                // just like MessagePhoto does.
                let photo_size = if self.scale_factor() > 2 {
                    data.photo.sizes.pop().unwrap()
                } else {
                    let type_ = if self.scale_factor() > 1 { "y" } else { "x" };

                    match data.photo.sizes.iter().position(|s| s.r#type == type_) {
                        Some(pos) => data.photo.sizes.swap_remove(pos),
                        None => data.photo.sizes.pop().unwrap(),
                    }
                };

                self.set_aspect_ratio(photo_size.width as f64 / photo_size.height as f64);

                if photo_size.photo.local.is_downloading_completed
                    && Path::new(&photo_size.photo.local.path).exists()
                {
                    imp.downloaded_path
                        .replace(Some(photo_size.photo.local.path.clone()));
                    self.load_image(photo_size.photo.local.path);
                } else {
                    self.show_minithumbnail(data.photo.minithumbnail);
                    self.fetch_media(photo_size.photo.id, &session, true);
                }
            }
            MessageVideo(data) => {
                imp.badge.set_visible(true);
                imp.badge
                    .set_label(&format_duration(data.video.duration as i64));

                self.set_aspect_ratio(data.video.width as f64 / data.video.height as f64);
                self.show_preview(data.video.thumbnail, data.video.minithumbnail, &session);

                if data.video.video.local.is_downloading_completed
                    && Path::new(&data.video.video.local.path).exists()
                {
                    imp.downloaded_path.replace(Some(data.video.video.local.path));
                } else {
                    self.fetch_media(data.video.video.id, &session, false);
                }
            }
            MessageAnimation(data) => {
                imp.badge.set_visible(true);
                imp.badge.set_label("GIF");

                self.set_aspect_ratio(data.animation.width as f64 / data.animation.height as f64);
                self.show_preview(
                    data.animation.thumbnail,
                    data.animation.minithumbnail,
                    &session,
                );

                if data.animation.animation.local.is_downloading_completed
                    && Path::new(&data.animation.animation.local.path).exists()
                {
                    imp.downloaded_path
                        .replace(Some(data.animation.animation.local.path));
                } else {
                    self.fetch_media(data.animation.animation.id, &session, false);
                }
            }
            _ => {}
        }
    }

    fn set_aspect_ratio(&self, aspect_ratio: f64) {
        let aspect_ratio = if aspect_ratio.is_finite() && aspect_ratio > 0.0 {
            aspect_ratio
        } else {
            1.0
        };

        if self.imp().aspect_ratio.replace(aspect_ratio) != aspect_ratio {
            self.queue_resize();
        }
    }

    /// Shows the static thumbnail of a video or animation, starting with the
    /// blurry minithumbnail until the real one is downloaded.
    fn show_preview(
        &self,
        thumbnail: Option<tdlib::types::Thumbnail>,
        minithumbnail: Option<tdlib::types::Minithumbnail>,
        session: &model::ClientStateSession,
    ) {
        let Some(thumbnail) = thumbnail else {
            self.show_minithumbnail(minithumbnail);
            return;
        };

        if thumbnail.file.local.is_downloading_completed
            && Path::new(&thumbnail.file.local.path).exists()
        {
            self.load_image(thumbnail.file.local.path);
        } else {
            self.show_minithumbnail(minithumbnail);

            let file_id = thumbnail.file.id;
            let message_id = self.message_id();
            let generation = self.imp().generation.get();
            utils::spawn(clone!(#[weak(rename_to = obj)] self, #[weak] session, async move {
                if let Ok(file) = session.download_file(file_id).await {
                    if obj.message_id() == message_id && obj.imp().generation.get() == generation {
                        obj.load_image(file.local.path);
                    }
                }
            }));
        }
    }

    fn show_minithumbnail(&self, minithumbnail: Option<tdlib::types::Minithumbnail>) {
        self.imp().picture.set_paintable(
            minithumbnail
                .and_then(|m| {
                    gdk::Texture::from_bytes(&glib::Bytes::from_owned(glib::base64_decode(
                        &m.data,
                    )))
                    .ok()
                })
                .as_ref(),
        );
    }

    /// Downloads the message's media file, remembering its path for opening it
    /// on click. When `show` is set, the file is also displayed.
    fn fetch_media(&self, file_id: i32, session: &model::ClientStateSession, show: bool) {
        let message_id = self.message_id();
        let generation = self.imp().generation.get();

        utils::spawn(clone!(#[weak(rename_to = obj)] self, #[weak] session, async move {
            match session.download_file(file_id).await {
                Ok(file) => {
                    if obj.message_id() != message_id || obj.imp().generation.get() != generation {
                        return;
                    }

                    obj.imp().downloaded_path.replace(Some(file.local.path.clone()));
                    if show {
                        obj.load_image(file.local.path);
                    }
                }
                Err(e) => {
                    log::warn!("Failed to download an album media file: {e:?}");
                }
            }
        }));
    }

    fn load_image(&self, path: String) {
        let message_id = self.message_id();
        let generation = self.imp().generation.get();

        utils::spawn(clone!(#[weak(rename_to = obj)] self, async move {
            let result = gio::spawn_blocking(move || utils::decode_image_from_path(&path))
                .await
                .unwrap();

            // The cell may have been recycled for another message while the
            // image was being decoded.
            if obj.message_id() != message_id || obj.imp().generation.get() != generation {
                return;
            }

            match result {
                Ok(texture) => {
                    obj.imp().picture.set_paintable(Some(&texture));
                }
                Err(e) => {
                    log::warn!("Error decoding an album image: {e:?}");
                }
            }
        }));
    }

    fn open_media(&self) {
        if self.imp().spoiler.reveal() {
            return;
        }
        let Some(message) = self.imp().message.upgrade() else {
            return;
        };

        if let Some(window) = self.root().and_downcast::<ui::Window>() {
            window.media_viewer().show_message(&message);
        } else if let Some(path) = self.imp().downloaded_path.borrow().as_ref() {
            let file = gio::File::for_path(path);
            let launcher = gtk::FileLauncher::new(Some(&file));
            launcher.launch(gtk::Window::NONE, gio::Cancellable::NONE, |_| {});
        }
    }
}
