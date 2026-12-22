use std::cell::Cell;
use std::cell::RefCell;
use std::path::Path;

use adw::subclass::prelude::*;
use gettextrs::gettext;
use glib::clone;
use gtk::gio;
use gtk::glib;
use gtk::prelude::*;
use gtk::CompositeTemplate;

use super::super::audio::format_duration;
use crate::model;
use crate::model::FileTransferState;
use crate::ui;
use crate::utils;

mod imp {
    use super::*;

    #[derive(Debug, Default, CompositeTemplate)]
    #[template(
        resource = "/app/drey/paper-plane/ui/session/content/message_row/media_group/file_row.ui"
    )]
    pub(crate) struct AlbumFileRow {
        pub(super) message: glib::WeakRef<model::Message>,
        pub(super) handler_id: RefCell<Option<glib::SignalHandlerId>>,
        pub(super) player_handlers: RefCell<Vec<glib::SignalHandlerId>>,
        pub(super) duration: Cell<i32>,
        pub(super) is_audio: Cell<bool>,
        pub(super) downloaded_path: RefCell<Option<String>>,
        #[template_child]
        pub(super) file_box: TemplateChild<gtk::Box>,
        #[template_child]
        pub(super) click: TemplateChild<gtk::GestureClick>,
        #[template_child]
        pub(super) thumbnail_picture: TemplateChild<ui::MediaPreview>,
        #[template_child]
        pub(super) status_indicator: TemplateChild<ui::FileTransferButton>,
        #[template_child]
        pub(super) title_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub(super) performer_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub(super) subtitle_label: TemplateChild<gtk::Label>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for AlbumFileRow {
        const NAME: &'static str = "PaplAlbumFileRow";
        type Type = super::AlbumFileRow;
        type ParentType = adw::Bin;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for AlbumFileRow {
        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();
            obj.connect_player();
            self.click.connect_released(clone!(
                #[weak]
                obj,
                move |_, _, _, _| {
                    if !obj.imp().status_indicator.handle_transfer() {
                        obj.open_file();
                    }
                }
            ));
            self.status_indicator.connect_ready_activated(clone!(
                #[weak]
                obj,
                move |_| obj.open_file()
            ));
            self.status_indicator.connect_transfer_changed(clone!(
                #[weak]
                obj,
                move |_| obj.sync_transfer()
            ));
        }

        fn dispose(&self) {
            self.obj().disconnect_player();
            if let Some(message) = self.message.upgrade() {
                if let Some(handler) = self.handler_id.take() {
                    message.disconnect(handler);
                }
            }
            self.status_indicator
                .set_transfer(None::<&model::FileTransfer>);
            self.thumbnail_picture.reset();
            self.dispose_template();
        }
    }

    impl WidgetImpl for AlbumFileRow {}
    impl BinImpl for AlbumFileRow {}
}

glib::wrapper! {
    pub(crate) struct AlbumFileRow(ObjectSubclass<imp::AlbumFileRow>)
        @extends gtk::Widget, adw::Bin,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for AlbumFileRow {
    fn default() -> Self {
        Self::new()
    }
}

impl AlbumFileRow {
    pub(crate) fn new() -> Self {
        glib::Object::new()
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
            imp.downloaded_path.replace(None);
        }

        imp.status_indicator
            .set_transfer(None::<&model::FileTransfer>);
        imp.thumbnail_picture.reset();
        imp.message.set(Some(message));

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
        let imp = self.imp();
        let session = message.chat_().session_();

        match message.content().0 {
            tdlib::enums::MessageContent::MessageAudio(data) => {
                imp.is_audio.set(true);

                let audio = data.audio;

                let title = if audio.title.is_empty() {
                    &audio.file_name
                } else {
                    &audio.title
                };
                imp.title_label.set_label(title);

                imp.performer_label.set_visible(!audio.performer.is_empty());
                imp.performer_label.set_label(&audio.performer);

                imp.duration.set(audio.duration);

                self.set_thumbnail(
                    audio.album_cover_thumbnail,
                    audio.album_cover_minithumbnail,
                    &session,
                );
                self.update_status(audio.audio, message);
            }
            tdlib::enums::MessageContent::MessageDocument(data) => {
                imp.is_audio.set(false);

                imp.title_label.set_label(&data.document.file_name);
                imp.performer_label.set_visible(false);

                self.set_thumbnail(
                    data.document.thumbnail,
                    data.document.minithumbnail,
                    &session,
                );
                self.update_status(data.document.document, message);
            }
            _ => {}
        }
    }

    fn update_status(&self, file: tdlib::types::File, message: &model::Message) {
        self.imp().status_indicator.set_file(message, &file);
        self.sync_transfer();
    }

    fn sync_transfer(&self) {
        let imp = self.imp();
        let Some(transfer) = imp.status_indicator.transfer() else {
            return;
        };
        let ready = transfer.state() == FileTransferState::Downloaded;
        imp.downloaded_path
            .replace(ready.then(|| transfer.local_path()));
        imp.thumbnail_picture.set_downloaded(ready);
        if ready && imp.is_audio.get() {
            self.sync_playback_state();
        } else if imp.is_audio.get()
            && !matches!(
                transfer.state(),
                FileTransferState::Downloading
                    | FileTransferState::Cancelling
                    | FileTransferState::Uploading
            )
        {
            imp.subtitle_label.set_label(&format!(
                "{} · {}",
                format_duration(imp.duration.get() as i64),
                transfer.size_label()
            ));
        } else {
            imp.subtitle_label.set_label(&transfer.size_label());
        }
    }

    fn open_file(&self) {
        if self.imp().is_audio.get() {
            self.play_from_here();
            return;
        }
        if let Some(path) = self.imp().status_indicator.ready_path() {
            let launcher = gtk::FileLauncher::new(Some(&gio::File::for_path(path)));
            launcher.launch(gtk::Window::NONE, gio::Cancellable::NONE, |_| {});
        }
    }

    fn set_thumbnail(
        &self,
        thumbnail: Option<tdlib::types::Thumbnail>,
        minithumbnail: Option<tdlib::types::Minithumbnail>,
        session: &model::ClientStateSession,
    ) {
        let imp = self.imp();
        let has_thumbnail = thumbnail.is_some() || minithumbnail.is_some();
        imp.thumbnail_picture.set_visible(has_thumbnail);
        if has_thumbnail {
            imp.file_box.add_css_class("with-thumbnail");
        } else {
            imp.file_box.remove_css_class("with-thumbnail");
        }
        imp.thumbnail_picture
            .show_thumbnail(thumbnail, minithumbnail, session);
    }

    fn connect_player(&self) {
        let player = ui::MediaPlayer::default();
        let mut handlers = Vec::new();

        handlers.push(player.connect_notify_local(
            Some("playing"),
            clone!(
                #[weak(rename_to = obj)]
                self,
                move |_, _| obj.sync_playback_state()
            ),
        ));
        handlers.push(player.connect_notify_local(
            Some("position"),
            clone!(
                #[weak(rename_to = obj)]
                self,
                move |_, _| obj.sync_playback_state()
            ),
        ));
        handlers.push(player.connect_current_changed(clone!(
            #[weak(rename_to = obj)]
            self,
            move |_| obj.sync_playback_state()
        )));

        self.imp().player_handlers.replace(handlers);
    }

    fn disconnect_player(&self) {
        let player = ui::MediaPlayer::default();
        for handler in self.imp().player_handlers.take() {
            player.disconnect(handler);
        }
    }

    /// Plays this album track through the global player, then expands the queue
    /// with the rest of the chat's music.
    fn play_from_here(&self) {
        let imp = self.imp();
        let Some(message) = imp.message.upgrade() else {
            return;
        };
        let chat = message.chat_();
        let player = ui::MediaPlayer::default();

        if player.is_current(chat.id(), message.id()) {
            player.toggle();
            return;
        }

        let Some(track) = ui::Track::for_audio(&message) else {
            return;
        };
        if let Some(path) = imp.downloaded_path.borrow().clone() {
            if Path::new(&path).exists() {
                track.set_path(Some(path));
            }
        }
        player.play_tracks(vec![track], 0);
        let topic = message.forum_message_topic();
        let message_id = message.id();

        utils::spawn(clone!(
            #[weak]
            player,
            async move {
                if let Ok(mut messages) = chat.search_audio_in_topic(topic).await {
                    if !player.is_current(chat.id(), message_id) {
                        return;
                    }
                    messages.reverse();
                    let tracks: Vec<ui::Track> =
                        messages.iter().filter_map(ui::Track::for_audio).collect();
                    player.set_queue_keep_current(tracks);
                }
            }
        ));
    }

    fn sync_playback_state(&self) {
        let imp = self.imp();
        if !imp.is_audio.get() {
            return;
        }

        let downloaded = imp
            .downloaded_path
            .borrow()
            .as_ref()
            .map(|path| Path::new(path).exists())
            .unwrap_or(false);
        if !downloaded {
            return;
        }

        let Some(message) = imp.message.upgrade() else {
            return;
        };
        let player = ui::MediaPlayer::default();
        let is_current = player.is_current(message.chat_().id(), message.id());
        let playing = is_current && player.is_playing();

        imp.status_indicator.set_ready_action(
            if playing {
                "media-playback-pause-symbolic"
            } else {
                "media-playback-start-symbolic"
            },
            &if playing {
                gettext("Pause")
            } else {
                gettext("Play")
            },
        );

        if is_current {
            let position = player.property::<f64>("position") as i64;
            let duration = player.property::<f64>("duration") as i64;
            let total = if duration > 0 {
                duration
            } else {
                imp.duration.get() as i64
            };
            imp.subtitle_label.set_label(&format!(
                "{} / {}",
                format_duration(position),
                format_duration(total)
            ));
        } else {
            imp.subtitle_label
                .set_label(&format_duration(imp.duration.get() as i64));
        }
    }
}
