use std::cell::Cell;
use std::cell::RefCell;

use adw::prelude::*;
use glib::clone;
use gtk::gio;
use gtk::glib;
use gtk::subclass::prelude::*;

use super::super::audio::format_duration;
use crate::model;
use crate::ui;
use crate::utils;

mod imp {
    use super::*;

    #[derive(Debug, Default)]
    pub(crate) struct AlbumCell {
        pub(super) message: glib::WeakRef<model::Message>,
        pub(super) handler_id: RefCell<Option<glib::SignalHandlerId>>,
        pub(super) aspect_ratio: Cell<f64>,
        pub(super) picture: ui::MediaPreview,
        pub(super) download_button: ui::FileTransferButton,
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

            self.spoiler.set_child(Some(&self.picture));
            self.spoiler.set_parent(&*obj);

            self.badge.add_css_class("osd-indicator");
            self.badge.set_halign(gtk::Align::Start);
            self.badge.set_valign(gtk::Align::Start);
            self.badge.set_margin_start(6);
            self.badge.set_margin_top(6);
            self.badge.set_visible(false);
            self.badge.set_parent(&*obj);
            self.download_button.set_hide_when_ready(true);
            self.download_button.add_css_class("media-download");
            self.download_button.set_parent(&*obj);
            self.picture.connect_load_error(clone!(
                #[weak]
                obj,
                move |_, error| {
                    if let Some(transfer) = obj.imp().download_button.transfer() {
                        if transfer.is_ready() {
                            transfer.fail(error);
                        }
                    }
                }
            ));
            self.download_button.connect_transfer_changed(clone!(
                #[weak]
                obj,
                move |_| obj.sync_transfer()
            ));

            let click = gtk::GestureClick::builder().button(1).build();
            click.connect_released(clone!(
                #[weak]
                obj,
                move |_, _, _, _| {
                    obj.open_media();
                }
            ));
            self.spoiler.add_controller(click);
        }

        fn dispose(&self) {
            if let Some(message) = self.message.upgrade() {
                if let Some(handler) = self.handler_id.take() {
                    message.disconnect(handler);
                }
            }
            self.picture.reset();
            self.download_button
                .set_transfer(None::<&model::FileTransfer>);
            self.spoiler.unparent();
            self.badge.unparent();
            self.download_button.unparent();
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
        if imp.message.upgrade().as_ref() == Some(message) {
            return;
        }

        if let Some(old_message) = imp.message.upgrade() {
            if let Some(handler_id) = imp.handler_id.take() {
                old_message.disconnect(handler_id);
            }
        }

        imp.message.set(Some(message));
        imp.spoiler.set_message(Some(message));
        imp.picture.reset();
        imp.download_button
            .set_transfer(None::<&model::FileTransfer>);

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

    fn update_content(&self, message: &model::Message) {
        use tdlib::enums::MessageContent::*;

        let imp = self.imp();
        let session = message.chat_().session_();

        match message.content().0 {
            MessagePhoto(data) => {
                imp.badge.set_visible(false);
                let photo_size = utils::select_photo_size(data.photo.sizes, self.scale_factor());
                if let Some(size) = &photo_size {
                    imp.picture.set_source_file(&size.photo);
                }
                imp.picture.show_minithumbnail(data.photo.minithumbnail);
                let Some(photo_size) = photo_size else {
                    self.set_aspect_ratio(1.0);
                    imp.download_button
                        .set_transfer(None::<&model::FileTransfer>);
                    imp.download_button.set_visible(false);
                    return;
                };

                self.set_aspect_ratio(photo_size.width as f64 / photo_size.height as f64);
                imp.download_button.set_visible(true);
                imp.download_button.set_file(message, &photo_size.photo);
            }
            MessageVideo(data) => {
                imp.badge.set_visible(true);
                imp.badge
                    .set_label(&format_duration(data.video.duration as i64));

                self.set_aspect_ratio(data.video.width as f64 / data.video.height as f64);
                imp.picture.set_source_file(&data.video.video);
                imp.picture.show_thumbnail(
                    data.video.thumbnail,
                    data.video.minithumbnail,
                    &session,
                );

                imp.download_button.set_file(message, &data.video.video);
            }
            MessageAnimation(data) => {
                imp.badge.set_visible(true);
                imp.badge.set_label("GIF");

                self.set_aspect_ratio(data.animation.width as f64 / data.animation.height as f64);
                imp.picture.set_source_file(&data.animation.animation);
                imp.picture.show_thumbnail(
                    data.animation.thumbnail,
                    data.animation.minithumbnail,
                    &session,
                );

                imp.download_button
                    .set_file(message, &data.animation.animation);
            }
            _ => {}
        }
        self.sync_transfer();
    }

    fn sync_transfer(&self) {
        let imp = self.imp();
        let path = imp.download_button.preview_path();
        imp.picture.set_downloaded(path.is_some());
        if let Some(path) = path {
            if imp.message.upgrade().is_some_and(|m| {
                matches!(m.content().0, tdlib::enums::MessageContent::MessagePhoto(_))
            }) {
                imp.picture.load_file(path, false);
            }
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

    fn open_media(&self) {
        if self.imp().spoiler.reveal() {
            return;
        }
        if self.imp().download_button.handle_transfer() {
            return;
        }
        let Some(message) = self.imp().message.upgrade() else {
            return;
        };

        if let Some(window) = self.root().and_downcast::<ui::Window>() {
            window.media_viewer().show_message(&message);
        } else if let Some(path) = self.imp().download_button.ready_path().as_ref() {
            let file = gio::File::for_path(path);
            let launcher = gtk::FileLauncher::new(Some(&file));
            launcher.launch(gtk::Window::NONE, gio::Cancellable::NONE, |_| {});
        }
    }
}
