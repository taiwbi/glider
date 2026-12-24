use std::cell::Cell;
use std::cell::RefCell;
use std::path::Path;

use glib::clone;
use gtk::gdk;
use gtk::gio;
use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;

use crate::model;
use crate::ui;
use crate::utils;

const ITEM_SIZE: i32 = 104;

mod imp {
    use super::*;

    #[derive(Debug, Default)]
    pub(crate) struct GifItem {
        pub(super) file_id: Cell<i32>,
        pub(super) session: glib::WeakRef<model::ClientStateSession>,
        pub(super) animation_path: RefCell<Option<String>>,
        pub(super) minithumbnail: RefCell<Option<gdk::Texture>>,
        pub(super) thumbnail: RefCell<Option<gdk::Paintable>>,
        pub(super) player: RefCell<Option<ui::SoftwareVideoPlayer>>,
        pub(super) hovered: Cell<bool>,
        pub(super) picture: RefCell<Option<gtk::Picture>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for GifItem {
        const NAME: &'static str = "PaplGifItem";
        type Type = super::GifItem;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for GifItem {
        fn constructed(&self) {
            self.parent_constructed();

            let obj = self.obj();
            obj.set_overflow(gtk::Overflow::Hidden);
            obj.add_css_class("media-picker-gif");

            let picture = gtk::Picture::new();
            picture.set_content_fit(gtk::ContentFit::Cover);
            picture.set_parent(&*obj);
            self.picture.replace(Some(picture));

            let motion = gtk::EventControllerMotion::new();
            motion.connect_contains_pointer_notify(clone!(
                #[weak]
                obj,
                move |motion| {
                    if motion.contains_pointer() {
                        obj.start_playback();
                    } else {
                        obj.stop_playback();
                    }
                }
            ));
            obj.add_controller(motion);
        }

        fn dispose(&self) {
            if let Some(player) = self.player.take() {
                player.shutdown();
            }
            if let Some(picture) = self.picture.take() {
                picture.unparent();
            }
        }
    }

    impl WidgetImpl for GifItem {
        fn measure(&self, _orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            (ITEM_SIZE, ITEM_SIZE, -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            if let Some(picture) = &*self.picture.borrow() {
                picture.allocate(width, height, baseline, None);
            }
        }
    }
}

glib::wrapper! {
    pub(crate) struct GifItem(ObjectSubclass<imp::GifItem>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl GifItem {
    pub(crate) fn set_animation(
        &self,
        animation: tdlib::types::Animation,
        session: model::ClientStateSession,
    ) {
        let imp = self.imp();

        let file_id = animation.animation.id;
        if imp.file_id.replace(file_id) == file_id {
            return;
        }

        imp.session.set(Some(&session));
        if let Some(player) = imp.player.take() {
            player.shutdown();
        }
        imp.thumbnail.take();
        imp.animation_path.replace(
            animation
                .animation
                .local
                .is_downloading_completed
                .then(|| animation.animation.local.path)
                .filter(|path| Path::new(path).exists()),
        );

        // Show the blurred minithumbnail until the real thumbnail is ready
        let minithumbnail = animation.minithumbnail.and_then(|m| {
            gdk::Texture::from_bytes(&glib::Bytes::from_owned(glib::base64_decode(&m.data))).ok()
        });
        if let Some(picture) = imp.picture.borrow().clone() {
            picture.set_paintable(minithumbnail.as_ref());
        }
        imp.minithumbnail.replace(minithumbnail);

        let Some(thumbnail) = animation.thumbnail else {
            return;
        };

        if thumbnail.format == tdlib::enums::ThumbnailFormat::Mpeg4 {
            return;
        }
        if !matches!(
            thumbnail.format,
            tdlib::enums::ThumbnailFormat::Jpeg
                | tdlib::enums::ThumbnailFormat::Webp
                | tdlib::enums::ThumbnailFormat::Png
        ) {
            return;
        }

        utils::spawn(clone!(
            #[weak(rename_to = obj)]
            self,
            #[weak]
            session,
            async move {
                let path = if thumbnail.file.local.is_downloading_completed
                    && Path::new(&thumbnail.file.local.path).exists()
                {
                    thumbnail.file.local.path
                } else {
                    match session.download_file(thumbnail.file.id).await {
                        Ok(file) => file.local.path,
                        Err(e) => {
                            log::warn!("Failed to download an animation thumbnail: {e:?}");
                            return;
                        }
                    }
                };

                if obj.imp().file_id.get() != file_id {
                    return;
                }

                let result = gio::spawn_blocking(move || utils::decode_image_from_path(&path))
                    .await
                    .unwrap();
                match result {
                    Ok(texture) => obj.set_thumbnail(texture.upcast(), file_id),
                    Err(e) => log::warn!("Error decoding an animation thumbnail: {e:?}"),
                }
            }
        ));
    }

    fn set_thumbnail(&self, thumbnail: gdk::Paintable, file_id: i32) {
        let imp = self.imp();
        if imp.file_id.get() != file_id {
            return;
        }

        imp.thumbnail.replace(Some(thumbnail.clone()));
        if imp.player.borrow().is_none() {
            if let Some(picture) = imp.picture.borrow().clone() {
                picture.set_paintable(Some(&thumbnail));
            }
        }
    }

    fn start_playback(&self) {
        let imp = self.imp();
        imp.hovered.set(true);

        if let Some(player) = imp.player.borrow().as_ref() {
            player.play();
            return;
        }

        let file_id = imp.file_id.get();
        if file_id == 0 {
            return;
        }

        let path = imp
            .animation_path
            .borrow()
            .clone()
            .filter(|path| Path::new(path).exists());
        if let Some(path) = path {
            self.load_media(&path);
            return;
        }

        let Some(session) = imp.session.upgrade() else {
            return;
        };
        utils::spawn(clone!(
            #[weak(rename_to = obj)]
            self,
            async move {
                match session.download_file(file_id).await {
                    Ok(file) => {
                        let imp = obj.imp();
                        if imp.file_id.get() != file_id {
                            return;
                        }

                        imp.animation_path.replace(Some(file.local.path.clone()));
                        if imp.hovered.get() {
                            obj.load_media(&file.local.path);
                        }
                    }
                    Err(e) => log::warn!("Failed to download an animation: {e:?}"),
                }
            }
        ));
    }

    fn stop_playback(&self) {
        let imp = self.imp();
        imp.hovered.set(false);

        if let Some(player) = imp.player.take() {
            player.shutdown();
            let thumbnail = imp
                .thumbnail
                .borrow()
                .clone()
                .or_else(|| imp.minithumbnail.borrow().clone().map(|t| t.upcast()));
            if let Some(picture) = imp.picture.borrow().clone() {
                picture.set_paintable(thumbnail.as_ref());
            }
        }
    }

    fn load_media(&self, path: &str) {
        let imp = self.imp();
        if let Some(player) = imp.player.take() {
            player.shutdown();
        }

        let player = match ui::SoftwareVideoPlayer::new(
            path,
            true,
            clone!(
                #[weak(rename_to = obj)]
                self,
                move |texture| {
                    let imp = obj.imp();
                    if !imp.hovered.get() {
                        return;
                    }
                    if let Some(picture) = imp.picture.borrow().clone() {
                        picture.set_paintable(Some(texture));
                    };
                }
            ),
            clone!(
                #[weak(rename_to = obj)]
                self,
                move |error| {
                    log::warn!("Failed to play a GIF: {error}");
                    obj.imp().animation_path.take();
                    obj.stop_playback();
                }
            ),
        ) {
            Ok(player) => player,
            Err(e) => {
                log::warn!("Failed to create a GIF player: {e:?}");
                imp.animation_path.take();
                return;
            }
        };

        if !player.play() {
            imp.animation_path.take();
            return;
        }

        imp.player.replace(Some(player));
    }
}
