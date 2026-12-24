use std::cell::Cell;
use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use adw::prelude::*;
use adw::subclass::prelude::*;
use glib::clone;
use gtk::gdk;
use gtk::gio;
use gtk::glib;
use gtk::CompositeTemplate;

use crate::model;
use crate::ui;
use crate::utils;

mod imp {
    use super::*;

    #[derive(Debug, Default, CompositeTemplate)]
    #[template(resource = "/app/drey/paper-plane/ui/media/viewer.ui")]
    pub(crate) struct MediaViewer {
        /// Messages in chronological order, populated as neighbors are fetched.
        pub(super) messages: RefCell<Vec<model::Message>>,
        pub(super) sponsored_message: RefCell<Option<model::SponsoredMessage>>,
        pub(super) current: Cell<usize>,
        pub(super) chat_handler: RefCell<Option<(model::Chat, glib::SignalHandlerId)>>,
        /// Bumped on every navigation/close so stale async loads are dropped.
        pub(super) generation: Cell<u64>,
        #[template_child]
        pub(super) stack: TemplateChild<gtk::Stack>,
        #[template_child]
        pub(super) picture: TemplateChild<gtk::Picture>,
        #[template_child]
        pub(super) spoiler: TemplateChild<ui::SpoilerBin>,
        #[template_child]
        pub(super) video: TemplateChild<gtk::Video>,
        #[template_child]
        pub(super) counter: TemplateChild<gtk::Label>,
        #[template_child]
        pub(super) previous_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub(super) next_button: TemplateChild<gtk::Button>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for MediaViewer {
        const NAME: &'static str = "PaplMediaViewer";
        type Type = super::MediaViewer;
        type ParentType = adw::Bin;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
            klass.bind_template_callbacks();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for MediaViewer {
        fn dispose(&self) {
            self.obj().disconnect_chat();
            self.obj().stop_video();
        }
    }
    impl WidgetImpl for MediaViewer {}
    impl BinImpl for MediaViewer {}

    #[gtk::template_callbacks]
    impl MediaViewer {
        #[template_callback]
        fn on_picture_clicked(&self, _n_press: i32, _x: f64, _y: f64) {
            self.spoiler.reveal();
        }

        #[template_callback]
        fn on_key_pressed(
            &self,
            key: gdk::Key,
            _: u32,
            _: gdk::ModifierType,
            _: &gtk::EventControllerKey,
        ) -> glib::Propagation {
            let obj = self.obj();

            match key {
                gdk::Key::Escape => obj.close(),
                gdk::Key::Left => obj.show_previous(),
                gdk::Key::Right => obj.show_next(),
                _ => return glib::Propagation::Proceed,
            }

            glib::Propagation::Stop
        }

        #[template_callback]
        fn on_close_clicked(&self) {
            self.obj().close();
        }

        #[template_callback]
        fn on_previous_clicked(&self) {
            self.obj().show_previous();
        }

        #[template_callback]
        fn on_next_clicked(&self) {
            self.obj().show_next();
        }
    }
}

glib::wrapper! {
    /// Fullscreen media viewer with navigation between photos and videos.
    pub(crate) struct MediaViewer(ObjectSubclass<imp::MediaViewer>)
        @extends gtk::Widget, adw::Bin,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl MediaViewer {
    /// Shows the message and loads neighboring media for navigation.
    pub(crate) fn show_message(&self, message: &model::Message) {
        let imp = self.imp();
        self.disconnect_chat();
        let chat = message.chat_();
        let handler = chat.connect_message_send_updated(clone!(
            #[weak(rename_to = obj)]
            self,
            move |_, message, old_id| {
                let mut messages = obj.imp().messages.borrow_mut();
                for cached in messages.iter_mut() {
                    if cached.id() == old_id || cached.id() == message.id() {
                        *cached = message.clone();
                    }
                }
                let current = messages.get(obj.imp().current.get()).cloned();
                drop(messages);
                obj.imp().spoiler.set_message(current.as_ref());
            }
        ));
        imp.chat_handler.replace(Some((chat, handler)));

        imp.sponsored_message.replace(None);
        imp.messages.replace(vec![message.clone()]);
        imp.current.set(0);

        self.set_visible(true);
        self.grab_focus();
        self.update_navigation();
        self.display_current();
        self.fetch_neighbors(message);
    }

    /// Shows a sponsored message photo, video, or animation without neighbor navigation.
    pub(crate) fn show_sponsored_message(&self, message: &model::SponsoredMessage) {
        let imp = self.imp();
        self.disconnect_chat();

        imp.messages.replace(Vec::new());
        imp.sponsored_message.replace(Some(message.clone()));
        imp.current.set(0);

        self.set_visible(true);
        self.grab_focus();
        self.update_navigation();
        self.display_current();
    }

    fn disconnect_chat(&self) {
        if let Some((chat, handler)) = self.imp().chat_handler.take() {
            chat.disconnect(handler);
        }
    }

    pub(crate) fn close(&self) {
        self.disconnect_chat();
        let imp = self.imp();

        imp.generation.set(imp.generation.get().wrapping_add(1));
        self.stop_video();
        imp.picture.set_paintable(gdk::Paintable::NONE);
        imp.spoiler.set_message(None);
        imp.messages.replace(Vec::new());
        imp.sponsored_message.replace(None);
        self.set_visible(false);
    }

    fn show_previous(&self) {
        let imp = self.imp();
        let current = imp.current.get();

        if current > 0 {
            imp.current.set(current - 1);
            self.update_navigation();
            self.display_current();
        }
    }

    fn show_next(&self) {
        let imp = self.imp();
        let current = imp.current.get();

        if current + 1 < imp.messages.borrow().len() {
            imp.current.set(current + 1);
            self.update_navigation();
            self.display_current();
        }
    }

    fn current_message(&self) -> Option<model::Message> {
        let imp = self.imp();
        imp.messages.borrow().get(imp.current.get()).cloned()
    }

    fn update_navigation(&self) {
        let imp = self.imp();
        let len = imp.messages.borrow().len();
        let current = imp.current.get();

        imp.counter.set_label(&format!("{} / {}", current + 1, len));
        imp.counter.set_visible(len > 1);
        imp.previous_button.set_visible(len > 1);
        imp.next_button.set_visible(len > 1);
        imp.previous_button.set_sensitive(current > 0);
        imp.next_button.set_sensitive(current + 1 < len);
    }

    fn display_current(&self) {
        use tdlib::enums::MessageContent::*;

        let imp = self.imp();
        let generation = imp.generation.get().wrapping_add(1);
        imp.generation.set(generation);

        self.stop_video();

        let (content, session) = if let Some(message) = self.current_message() {
            imp.spoiler.set_message(Some(&message));
            (message.content().0, message.chat_().session_())
        } else if let Some(sponsored) = imp.sponsored_message.borrow().clone() {
            imp.spoiler.set_message(None);
            (sponsored.content().0, sponsored.chat().session_())
        } else {
            return;
        };
        imp.picture.set_paintable(gdk::Paintable::NONE);

        match content {
            MessagePhoto(data) => {
                let photo_size = utils::select_photo_size(data.photo.sizes, self.scale_factor());
                self.show_minithumbnail(data.photo.minithumbnail);
                let Some(photo_size) = photo_size else {
                    return;
                };

                if photo_size.photo.local.is_downloading_completed
                    && Path::new(&photo_size.photo.local.path).exists()
                {
                    self.load_photo(photo_size.photo.local.path, generation);
                } else {
                    let file_id = photo_size.photo.id;
                    utils::spawn(clone!(
                        #[weak(rename_to = obj)]
                        self,
                        #[weak]
                        session,
                        async move {
                            match session.download_file(file_id).await {
                                Ok(file) => obj.load_photo(file.local.path, generation),
                                Err(e) => log::warn!("Failed to download a photo: {e:?}"),
                            }
                        }
                    ));
                }
            }
            MessageVideo(data) => {
                self.show_minithumbnail(data.video.minithumbnail);
                self.load_video(data.video.video, false, generation, &session);
            }
            MessageAnimation(data) => {
                self.show_minithumbnail(data.animation.minithumbnail);
                self.load_video(data.animation.animation, true, generation, &session);
            }
            MessageVideoNote(data) => {
                self.show_minithumbnail(data.video_note.minithumbnail);
                self.load_video(data.video_note.video, false, generation, &session);
            }
            _ => {}
        }
    }

    fn show_minithumbnail(&self, minithumbnail: Option<tdlib::types::Minithumbnail>) {
        let imp = self.imp();

        imp.picture.set_paintable(
            minithumbnail
                .and_then(|m| {
                    gdk::Texture::from_bytes(&glib::Bytes::from_owned(glib::base64_decode(&m.data)))
                        .ok()
                })
                .as_ref(),
        );
        imp.stack.set_visible_child_name("picture");
    }

    fn load_photo(&self, path: String, generation: u64) {
        utils::spawn(clone!(
            #[weak(rename_to = obj)]
            self,
            async move {
                let result = gio::spawn_blocking(move || utils::decode_image_from_path(&path))
                    .await
                    .unwrap();

                if obj.imp().generation.get() != generation {
                    return;
                }

                match result {
                    Ok(texture) => {
                        obj.imp().picture.set_paintable(Some(&texture));
                    }
                    Err(e) => {
                        log::warn!("Error decoding a photo: {e:?}");
                    }
                }
            }
        ));
    }

    fn load_video(
        &self,
        file: tdlib::types::File,
        is_animation: bool,
        generation: u64,
        session: &model::ClientStateSession,
    ) {
        if file.local.is_downloading_completed && Path::new(&file.local.path).exists() {
            self.play_video(&file.local.path, is_animation);
        } else {
            let file_id = file.id;
            utils::spawn(clone!(
                #[weak(rename_to = obj)]
                self,
                #[weak]
                session,
                async move {
                    match session.download_file(file_id).await {
                        Ok(file) => {
                            if obj.imp().generation.get() == generation {
                                obj.play_video(&file.local.path, is_animation);
                            }
                        }
                        Err(e) => log::warn!("Failed to download a video: {e:?}"),
                    }
                }
            ));
        }
    }

    fn play_video(&self, path: &str, is_animation: bool) {
        let imp = self.imp();

        let media = gtk::MediaFile::for_filename(path);
        media.set_loop(is_animation);
        if is_animation {
            media.set_muted(true);
        } else {
            // Workaround for PulseAudio/PipeWire stream restore: toggle mute/volume
            // after playback to force real updates and rewrite saved state.
            let asserted = Rc::new(Cell::new(false));
            media.connect_timestamp_notify(clone!(
                #[strong]
                asserted,
                move |media| {
                    if !asserted.replace(true) {
                        media.set_muted(true);
                        media.set_muted(false);
                        media.set_volume(0.99);
                        media.set_volume(1.0);
                    }
                }
            ));
        }

        imp.video.set_media_stream(Some(&media));
        imp.stack.set_visible_child_name("video");
    }

    fn stop_video(&self) {
        let imp = self.imp();

        if let Some(stream) = imp.video.media_stream() {
            stream.set_playing(false);
            // Clear the file to ensure GStreamer pipeline shuts down properly.
            if let Ok(media) = stream.downcast::<gtk::MediaFile>() {
                media.clear();
            }
        }
        imp.video.set_media_stream(None::<&gtk::MediaStream>);
        imp.stack.set_visible_child_name("picture");
    }

    /// Fetches neighboring media messages for navigation.
    fn fetch_neighbors(&self, message: &model::Message) {
        use tdlib::enums::MessageContent::*;

        let filter = match message.content().0 {
            MessagePhoto(_) | MessageVideo(_) => tdlib::enums::SearchMessagesFilter::PhotoAndVideo,
            MessageAnimation(_) => tdlib::enums::SearchMessagesFilter::Animation,
            MessageVideoNote(_) => tdlib::enums::SearchMessagesFilter::VideoNote,
            _ => return,
        };

        let chat = message.chat_();
        let message_id = message.id();
        let topic = message.forum_message_topic();
        let generation = self.imp().generation.get();

        utils::spawn(clone!(
            #[weak(rename_to = obj)]
            self,
            async move {
                match chat
                    .search_media_messages_around(filter, message_id, topic)
                    .await
                {
                    Ok(mut messages) => {
                        let imp = obj.imp();

                        // Ignore if viewer was closed or switched to another message.
                        if !obj.is_visible()
                            || imp.generation.get() != generation
                            || imp.messages.borrow().len() != 1
                            || imp.messages.borrow()[0].id() != message_id
                        {
                            return;
                        }

                        // TDLib returns results newest-first.
                        messages.reverse();

                        let anchor = imp.messages.borrow()[0].clone();
                        for message in &mut messages {
                            if message.id() == message_id {
                                *message = anchor.clone();
                            } else if let Some(cached) = chat.message(message.id()) {
                                *message = cached;
                            }
                        }

                        if let Some(pos) = messages.iter().position(|m| m.id() == message_id) {
                            imp.messages.replace(messages);
                            imp.current.set(pos);
                            obj.update_navigation();
                        }
                    }
                    Err(e) => log::warn!("Failed to search chat media: {e:?}"),
                }
            }
        ));
    }
}
