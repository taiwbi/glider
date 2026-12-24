use std::cell::Cell;
use std::cell::RefCell;
use std::path::Path;

use adw::prelude::*;
use adw::subclass::prelude::*;
use glib::clone;
use gtk::gdk;
use gtk::gio;
use gtk::glib;
use gtk::prelude::*;

use crate::model;
use crate::ui;
use crate::utils;

mod imp {
    use super::*;

    #[derive(Debug, Default, glib::Properties)]
    #[properties(wrapper_type = super::Sticker)]
    pub(crate) struct Sticker {
        pub(super) file_id: Cell<i32>,
        pub(super) aspect_ratio: Cell<f64>,
        pub(super) child: RefCell<Option<gtk::Widget>>,
        pub(super) session: glib::WeakRef<model::ClientStateSession>,
        pub(super) hovered: Cell<bool>,
        pub(super) hover_play: Cell<bool>,
        pub(super) is_video: Cell<bool>,
        pub(super) video_path: RefCell<Option<String>>,
        pub(super) thumbnail: RefCell<Option<gdk::Texture>>,
        pub(super) player: RefCell<Option<ui::SoftwareVideoPlayer>>,

        #[property(get, set = Self::set_longer_side_size)]
        pub(super) longer_side_size: Cell<i32>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Sticker {
        const NAME: &'static str = "PaplSticker";
        type Type = super::Sticker;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for Sticker {
        fn properties() -> &'static [glib::ParamSpec] {
            Self::derived_properties()
        }

        fn set_property(&self, id: usize, value: &glib::Value, pspec: &glib::ParamSpec) {
            Self::derived_set_property(self, id, value, pspec)
        }

        fn property(&self, id: usize, pspec: &glib::ParamSpec) -> glib::Value {
            Self::derived_property(self, id, pspec)
        }

        fn dispose(&self) {
            self.obj().clear_player();
            if let Some(child) = self.child.replace(None) {
                child.unparent()
            }
        }
    }

    impl WidgetImpl for Sticker {
        fn measure(&self, orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            let size = self.longer_side_size.get();
            let aspect_ratio = self.aspect_ratio.get();

            let min_size = 1;

            let size = if let gtk::Orientation::Horizontal = orientation {
                if aspect_ratio >= 1.0 {
                    size
                } else {
                    (size as f64 * aspect_ratio) as i32
                }
            } else if aspect_ratio >= 1.0 {
                (size as f64 / aspect_ratio) as i32
            } else {
                size
            }
            .max(min_size);

            (size, size, -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            if let Some(child) = &*self.child.borrow() {
                child.allocate(width, height, baseline, None);
            }
        }
    }

    impl Sticker {
        fn set_longer_side_size(&self, size: i32) {
            self.longer_side_size.set(size);
            self.obj().queue_resize();
        }
    }
}

glib::wrapper! {
    pub(crate) struct Sticker(ObjectSubclass<imp::Sticker>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Sticker {
    pub(crate) fn update_sticker(
        &self,
        sticker: tdlib::types::Sticker,
        looped: bool,
        session: model::ClientStateSession,
    ) {
        self.imp().hover_play.set(false);
        self.update(sticker, looped, session);
    }

    pub(crate) fn update_sticker_thumbnail(
        &self,
        sticker: tdlib::types::Sticker,
        session: model::ClientStateSession,
    ) {
        let imp = self.imp();
        imp.hover_play.set(true);

        if !matches!(sticker.format, tdlib::enums::StickerFormat::Webm) {
            return self.update(sticker, false, session);
        }
        let Some(thumbnail) = sticker.thumbnail.clone() else {
            return self.update(sticker, false, session);
        };

        let file_id = sticker.sticker.id;
        if imp.file_id.replace(file_id) == file_id {
            return;
        }

        imp.session.set(Some(&session));
        imp.is_video.set(true);
        self.clear_player();
        imp.thumbnail.replace(None);
        imp.video_path.replace(
            (sticker.sticker.local.is_downloading_completed
                && Path::new(&sticker.sticker.local.path).exists())
            .then(|| sticker.sticker.local.path.clone()),
        );

        self.set_child(None);

        let aspect_ratio = sticker.width as f64 / sticker.height as f64;
        imp.aspect_ratio.set(aspect_ratio);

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
                            log::warn!("Failed to download a sticker thumbnail: {e:?}");
                            return;
                        }
                    }
                };

                obj.load_sticker(path, file_id, false, tdlib::enums::StickerFormat::Webp)
                    .await;
            }
        ));
    }

    fn update(
        &self,
        sticker: tdlib::types::Sticker,
        looped: bool,
        session: model::ClientStateSession,
    ) {
        let imp = self.imp();

        let file_id = sticker.sticker.id;
        if imp.file_id.replace(file_id) == file_id {
            return;
        }

        imp.session.set(Some(&session));
        imp.is_video.set(false);
        self.clear_player();
        imp.thumbnail.replace(None);
        imp.video_path.replace(None);

        // TODO: draw sticker outline with cairo
        self.set_child(None);

        let aspect_ratio = sticker.width as f64 / sticker.height as f64;
        imp.aspect_ratio.set(aspect_ratio);

        let format = sticker.format;

        utils::spawn(clone!(
            #[weak(rename_to = obj)]
            self,
            #[weak]
            session,
            async move {
                if sticker.sticker.local.is_downloading_completed
                    && Path::new(&sticker.sticker.local.path).exists()
                {
                    obj.load_sticker(sticker.sticker.local.path, file_id, looped, format)
                        .await;
                } else {
                    obj.download_sticker(file_id, &session, looped, format)
                        .await
                }
            }
        ));
    }

    pub(crate) fn set_hovered(&self, hovered: bool) {
        let imp = self.imp();
        if imp.hovered.replace(hovered) == hovered {
            return;
        }

        if imp.is_video.get() {
            if hovered {
                self.start_video();
            } else {
                self.stop_video();
            }
            return;
        }

        if let Some(child) = &*imp.child.borrow() {
            if let Some(animation) = child.downcast_ref::<rlt::Animation>() {
                if hovered {
                    if !animation.is_playing() {
                        animation.play();
                    }
                } else if animation.is_playing() {
                    animation.pause();
                }
            } else if let Some(player) = imp.player.borrow().as_ref() {
                if hovered {
                    player.play();
                } else {
                    player.pause();
                }
            }
        }
    }

    fn start_video(&self) {
        let imp = self.imp();

        if let Some(player) = imp.player.borrow().as_ref() {
            player.play();
            return;
        }

        let path = imp
            .video_path
            .borrow()
            .clone()
            .filter(|path| Path::new(path).exists());
        if let Some(path) = path {
            self.play_video(&path);
            return;
        }

        let file_id = imp.file_id.get();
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

                        imp.video_path.replace(Some(file.local.path.clone()));
                        if imp.hovered.get() {
                            obj.play_video(&file.local.path);
                        }
                    }
                    Err(e) => log::warn!("Failed to download a sticker: {e:?}"),
                }
            }
        ));
    }

    fn clear_player(&self) -> bool {
        if let Some(player) = self.imp().player.take() {
            player.shutdown();
            true
        } else {
            false
        }
    }

    fn play_video(&self, path: &str) {
        self.clear_player();
        let imp = self.imp();

        let player = match ui::SoftwareVideoPlayer::new(
            path,
            true,
            // Keep the thumbnail on screen until the first frame is decoded, so
            // that the sticker doesn't briefly go blank when the hover starts
            clone!(
                #[weak(rename_to = obj)]
                self,
                move |texture| {
                    let imp = obj.imp();
                    if !imp.hovered.get() {
                        return;
                    }
                    if let Some(child) = &*imp.child.borrow() {
                        if let Some(picture) = child.downcast_ref::<gtk::Picture>() {
                            picture.set_paintable(Some(texture));
                        }
                    };
                }
            ),
            clone!(
                #[weak(rename_to = obj)]
                self,
                move |error| {
                    log::warn!("Failed to play a sticker video: {error}");
                    obj.stop_video();
                }
            ),
        ) {
            Ok(player) => player,
            Err(e) => {
                log::warn!("Failed to create a sticker video player: {e:?}");
                return;
            }
        };

        if !player.play() {
            return;
        }

        imp.player.replace(Some(player));
    }

    fn stop_video(&self) {
        let imp = self.imp();

        if self.clear_player() {
            let thumbnail = imp.thumbnail.borrow().clone();
            if let Some(child) = &*imp.child.borrow() {
                if let Some(picture) = child.downcast_ref::<gtk::Picture>() {
                    picture.set_paintable(thumbnail.as_ref());
                }
            }
        }
    }

    pub(crate) fn play_animation(&self) {
        if let Some(child) = &*self.imp().child.borrow() {
            if let Some(animation) = child.downcast_ref::<rlt::Animation>() {
                if !animation.is_playing() {
                    animation.play();
                }
            } else if let Some(player) = self.imp().player.borrow().as_ref() {
                player.play();
            }
        }
    }

    async fn download_sticker(
        &self,
        file_id: i32,
        session: &model::ClientStateSession,
        looped: bool,
        format: tdlib::enums::StickerFormat,
    ) {
        match session.download_file(file_id).await {
            Ok(file) => {
                self.load_sticker(file.local.path, file_id, looped, format)
                    .await;
            }
            Err(e) => {
                log::warn!("Failed to download a sticker: {e:?}");
            }
        }
    }

    async fn load_sticker(
        &self,
        path: String,
        file_id: i32,
        looped: bool,
        format: tdlib::enums::StickerFormat,
    ) {
        // Skip before allocating animation or media resources if widget was recycled
        if self.imp().file_id.get() != file_id {
            return;
        }

        let widget: gtk::Widget = match format {
            tdlib::enums::StickerFormat::Tgs => {
                let animation = rlt::Animation::from_filename(&path);
                if self.imp().hover_play.get() {
                    // A never-played animation still renders its first frame,
                    // so unhovered stickers show up as static previews
                    animation.set_loop(true);
                    if self.imp().hovered.get() {
                        animation.play();
                    }
                } else {
                    animation.set_loop(looped);
                    animation.use_cache(looped);
                    animation.play();
                }
                animation.upcast()
            }
            tdlib::enums::StickerFormat::Webp => {
                let result = gio::spawn_blocking(move || utils::decode_image_from_path(&path))
                    .await
                    .unwrap();

                match result {
                    Ok(texture) => {
                        let texture = texture.upcast::<gdk::Texture>();
                        if self.imp().file_id.get() == file_id {
                            self.imp().thumbnail.replace(Some(texture.clone()));
                        }

                        let picture = gtk::Picture::new();
                        picture.set_paintable(Some(&texture));
                        picture.upcast()
                    }
                    Err(e) => {
                        log::warn!("Error decoding a sticker: {e:?}");
                        return;
                    }
                }
            }
            tdlib::enums::StickerFormat::Webm => {
                let picture = gtk::Picture::new();
                let hover_play = self.imp().hover_play.get();
                let player = match ui::SoftwareVideoPlayer::new(
                    &path,
                    hover_play || looped,
                    clone!(
                        #[weak]
                        picture,
                        move |texture| {
                            picture.set_paintable(Some(texture));
                        }
                    ),
                    clone!(
                        #[weak(rename_to = obj)]
                        self,
                        move |error| {
                            log::warn!("Failed to play a WebM sticker: {error}");
                            obj.clear_player();
                        }
                    ),
                ) {
                    Ok(player) => player,
                    Err(e) => {
                        log::warn!("Failed to create a WebM sticker player: {e:?}");
                        return;
                    }
                };
                if hover_play {
                    // Preroll the first frame for unhovered static previews
                    if self.imp().hovered.get() {
                        player.play();
                    } else {
                        player.preroll();
                    }
                } else {
                    player.play();
                }
                self.set_child(Some(picture.upcast()));
                self.imp().player.replace(Some(player));
                return;
            }
            _ => unimplemented!(),
        };

        // Skip if widget was recycled by ListView
        if self.imp().file_id.get() == file_id {
            self.set_child(Some(widget));
        }
    }

    fn set_child(&self, child: Option<gtk::Widget>) {
        let imp = self.imp();
        self.clear_player();

        if let Some(ref child) = child {
            child.set_parent(self);
        }

        if let Some(old) = imp.child.replace(child) {
            old.unparent()
        }
    }
}
