use std::cell::Cell;
use std::cell::RefCell;
use std::path::Path;
use std::path::PathBuf;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
use std::time::SystemTime;
use std::time::UNIX_EPOCH;

use adw::subclass::prelude::*;
use anyhow::anyhow;
use anyhow::Result;
use glib::clone;
use gtk::gdk;
use gtk::gio;
use gtk::glib;
use gtk::prelude::*;
use gtk::CompositeTemplate;

use crate::model;
use crate::ui;
use crate::utils;

pub(crate) const PHOTO_MIME_TYPES: &[&str] = &["image/png", "image/jpeg"];
pub(crate) const VIDEO_MIME_TYPES: &[&str] = &[
    "video/mp4",
    "video/ogg",
    "video/webm",
    "video/quicktime",
    "video/x-matroska",
];

const MAX_GROUPED_MEDIA: usize = 10;
static CLIPBOARD_FILE_SEQUENCE: AtomicU64 = AtomicU64::new(0);

mod imp {
    use super::*;

    #[derive(Debug, Default, CompositeTemplate)]
    #[template(resource = "/app/drey/paper-plane/ui/session/content/send_media_window.ui")]
    pub(crate) struct SendMediaWindow {
        pub(super) chat: glib::WeakRef<model::Chat>,
        pub(super) paths: RefCell<Vec<String>>,
        pub(super) reply_to: Cell<i64>,
        pub(super) chat_handler: RefCell<Option<glib::SignalHandlerId>>,
        pub(super) topic: RefCell<Option<tdlib::enums::MessageTopic>>,
        pub(super) sending: Cell<bool>,
        pub(super) emoji_chooser: RefCell<Option<gtk::EmojiChooser>>,
        #[template_child]
        pub(super) toast_overlay: TemplateChild<adw::ToastOverlay>,
        #[template_child]
        pub(super) media_scroller: TemplateChild<gtk::ScrolledWindow>,
        #[template_child]
        pub(super) media_strip: TemplateChild<gtk::Box>,
        #[template_child]
        pub(super) add_media_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub(super) send_button: TemplateChild<adw::SplitButton>,
        #[template_child]
        pub(super) caption_entry: TemplateChild<ui::MessageEntry>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for SendMediaWindow {
        const NAME: &'static str = "PaplSendMediaWindow";
        type Type = super::SendMediaWindow;
        type ParentType = adw::Window;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
            klass.bind_template_callbacks();

            klass.install_action_async(
                "send-media-window.send-message",
                None,
                |widget, _, _| async move {
                    widget.send_message(false, false, true).await;
                },
            );
            klass.install_action_async(
                "send-media-window.send-as-file",
                None,
                |widget, _, _| async move {
                    widget.send_message(true, false, false).await;
                },
            );
            klass.install_action_async(
                "send-media-window.send-as-video-note",
                None,
                |widget, _, _| async move {
                    widget.send_message(false, true, false).await;
                },
            );
            klass.install_action_async(
                "send-media-window.send-without-grouping",
                None,
                |widget, _, _| async move {
                    widget.send_message(false, false, false).await;
                },
            );
            klass.install_action_async(
                "send-media-window.add-media",
                None,
                |widget, _, _| async move {
                    widget.add_files().await;
                },
            );
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for SendMediaWindow {
        fn constructed(&self) {
            self.parent_constructed();

            let obj = self.obj();
            self.add_media_button
                .update_property(&[gtk::accessible::Property::Label(&gettextrs::gettext(
                    "Add Media",
                ))]);

            self.caption_entry.connect_activate(clone!(
                #[weak]
                obj,
                move |_| {
                    obj.activate_action("send-media-window.send-message", None)
                        .unwrap()
                }
            ));

            self.caption_entry.connect_emoji_button_press(clone!(
                #[weak]
                obj,
                move |_, button| {
                    obj.show_emoji_chooser(&button);
                }
            ));

            self.caption_entry.connect_paste_clipboard(clone!(
                #[weak]
                obj,
                move |_| {
                    utils::spawn(clone!(
                        #[weak]
                        obj,
                        async move {
                            if let Err(e) = obj.append_clipboard_image().await {
                                log::warn!(
                                    "Error on pasting an image into the media composer: {e:?}"
                                );
                            }
                        }
                    ));
                }
            ));
        }

        fn dispose(&self) {
            if let (Some(chat), Some(handler)) = (self.chat.upgrade(), self.chat_handler.take()) {
                chat.disconnect(handler);
            }
            if let Some(emoji_chooser) = self.emoji_chooser.take() {
                emoji_chooser.unparent();
            }
        }
    }

    impl WidgetImpl for SendMediaWindow {}
    impl WindowImpl for SendMediaWindow {}
    impl AdwWindowImpl for SendMediaWindow {}

    #[gtk::template_callbacks]
    impl SendMediaWindow {
        #[template_callback]
        fn on_key_pressed(
            &self,
            key: gdk::Key,
            _: u32,
            modifier: gdk::ModifierType,
            _: &gtk::EventControllerKey,
        ) -> glib::Propagation {
            if key == gdk::Key::Escape
                || (key == gdk::Key::w && modifier == gdk::ModifierType::CONTROL_MASK)
            {
                self.obj().close();
            }

            glib::Propagation::Proceed
        }
    }
}

glib::wrapper! {
    pub(crate) struct SendMediaWindow(ObjectSubclass<imp::SendMediaWindow>)
        @extends gtk::Widget, gtk::Window, adw::Window,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::Native, gtk::Root, gtk::ShortcutManager;
}

impl SendMediaWindow {
    pub(crate) fn new(
        parent: &gtk::Window,
        chat: &model::Chat,
        paths: Vec<String>,
        reply_to: i64,
        topic: Option<tdlib::enums::MessageTopic>,
    ) -> Self {
        let obj: Self = glib::Object::builder()
            .property("transient-for", parent)
            .build();
        let imp = obj.imp();

        imp.caption_entry.set_chat(Some(chat.clone()));
        imp.chat.set(Some(chat));
        imp.reply_to.set(reply_to);
        let handler = chat.connect_message_send_updated(clone!(
            #[weak]
            obj,
            move |_, message, old_id| {
                if obj.imp().reply_to.get() == old_id {
                    obj.imp().reply_to.set(message.id());
                }
            }
        ));
        imp.chat_handler.replace(Some(handler));
        imp.topic.replace(topic);
        obj.add_media_paths(paths);
        obj.update_controls();
        obj
    }

    pub(crate) async fn choose_files(parent: &gtk::Window) -> Option<Vec<String>> {
        let dialog = gtk::FileDialog::new();
        let filter = gtk::FileFilter::new();
        let filters = gio::ListStore::new::<gtk::FileFilter>();

        filter.set_name(Some(&gettextrs::gettext("Images & Videos")));
        for mime in PHOTO_MIME_TYPES.iter().chain(VIDEO_MIME_TYPES) {
            filter.add_mime_type(mime);
        }
        filters.append(&filter);
        dialog.set_filters(Some(&filters));

        let files = dialog.open_multiple_future(Some(parent)).await.ok()?;
        let mut paths = Vec::new();
        for index in 0..files.n_items() {
            if let Some(path) = files
                .item(index)
                .and_downcast::<gio::File>()
                .and_then(|file| file.path())
            {
                paths.push(path.to_string_lossy().into_owned());
            }
        }

        (!paths.is_empty()).then_some(paths)
    }

    pub(crate) async fn save_clipboard_image(clipboard: &gdk::Clipboard) -> Result<Option<String>> {
        let Ok((stream, mime)) = clipboard
            .read_future(PHOTO_MIME_TYPES, glib::Priority::DEFAULT)
            .await
        else {
            return Ok(None);
        };

        let extension = match mime.as_str() {
            "image/png" => "png",
            "image/jpeg" | "image/jpg" => "jpg",
            _ => return Ok(None),
        };

        let temp_dir =
            utils::temp_dir().ok_or_else(|| anyhow!("The temporary directory doesn't exist"))?;
        let path = unique_clipboard_path(&temp_dir, extension)?;
        save_stream_to_file(stream, &path).await?;

        Ok(Some(path.to_string_lossy().into_owned()))
    }

    fn show_emoji_chooser(&self, parent: &impl IsA<gtk::Widget>) {
        let imp = self.imp();
        let mut emoji_chooser = imp.emoji_chooser.borrow_mut();
        if emoji_chooser.is_none() {
            let chooser = gtk::EmojiChooser::new();
            chooser.set_parent(parent);
            chooser.connect_emoji_picked(clone!(
                #[weak(rename_to = obj)]
                self,
                move |_, emoji| {
                    obj.imp().caption_entry.insert_at_cursor(emoji);
                }
            ));
            chooser.connect_hide(clone!(
                #[weak(rename_to = obj)]
                self,
                move |_| {
                    obj.imp().caption_entry.grab_focus();
                }
            ));
            *emoji_chooser = Some(chooser);
        }
        emoji_chooser.as_ref().unwrap().popup();
    }

    async fn add_files(&self) {
        let parent: &gtk::Window = self.upcast_ref();
        if let Some(paths) = Self::choose_files(parent).await {
            self.add_media_paths(paths);
        }
    }

    async fn append_clipboard_image(&self) -> Result<()> {
        if let Some(path) = Self::save_clipboard_image(&self.clipboard()).await? {
            if self.add_media_paths(vec![path.clone()]) == 0 {
                let _ = std::fs::remove_file(path);
            }
        }

        Ok(())
    }

    /// Adds paths in their supplied order and returns how many were added.
    fn add_media_paths(&self, paths: Vec<String>) -> usize {
        let imp = self.imp();
        if paths.is_empty() {
            return 0;
        }

        let accepted = paths.len();
        imp.paths.borrow_mut().extend(paths);
        self.update_preview();
        self.update_controls();

        accepted
    }

    fn remove_media(&self, index: usize) {
        let imp = self.imp();
        let mut paths = imp.paths.borrow_mut();
        if index >= paths.len() {
            return;
        }
        paths.remove(index);
        if paths.is_empty() {
            drop(paths);
            self.close();
            return;
        }

        drop(paths);
        self.update_preview();
        self.update_controls();
    }

    fn update_preview(&self) {
        let imp = self.imp();
        while let Some(child) = imp.media_strip.first_child() {
            imp.media_strip.remove(&child);
        }

        let paths = imp.paths.borrow();
        for (album_index, album_paths) in paths.chunks(MAX_GROUPED_MEDIA).enumerate() {
            let grid = gtk::Grid::builder()
                .column_homogeneous(true)
                .column_spacing(2)
                .row_spacing(2)
                .hexpand(true)
                .build();
            grid.add_css_class("media-preview-grid");

            let row_counts = preview_row_counts(album_paths.len());
            let mut path_index = 0;
            for (row, row_count) in row_counts.into_iter().enumerate() {
                let span = 6 / row_count as i32;
                let tile_width =
                    (MEDIA_PREVIEW_WIDTH - 2 * (row_count as i32 - 1)) / row_count as i32;
                let tile_height = if album_paths.len() == 1 {
                    300
                } else {
                    ((tile_width as f64 / 1.6) as i32).clamp(96, 170)
                };

                for column in 0..row_count {
                    let path = &album_paths[path_index];
                    let cell = media_preview_cell(
                        self,
                        path,
                        path_index + album_index * MAX_GROUPED_MEDIA,
                        tile_height,
                    );
                    grid.attach(&cell, column as i32 * span, row as i32, span, 1);
                    path_index += 1;
                }
            }

            let frame = gtk::Frame::new(None);
            frame.add_css_class("card");
            frame.add_css_class("media-preview-album");
            frame.set_overflow(gtk::Overflow::Hidden);
            frame.set_child(Some(&grid));
            imp.media_strip.append(&frame);
        }
    }

    fn update_controls(&self) {
        let imp = self.imp();
        let paths = imp.paths.borrow();
        let count = paths.len();
        let selected_video = count == 1 && is_video_path(&paths[0]);

        self.action_set_enabled("send-media-window.send-without-grouping", count > 1);
        self.action_set_enabled(
            "send-media-window.send-as-video-note",
            count == 1 && selected_video,
        );
        let title = if count > 1 {
            gettextrs::gettext("Send Media")
        } else if selected_video {
            gettextrs::gettext("Send Video")
        } else {
            gettextrs::gettext("Send Image")
        };
        self.set_title(Some(&title));
    }

    async fn send_message(&self, send_as_file: bool, send_as_video_note: bool, group_media: bool) {
        let imp = self.imp();
        if imp.sending.replace(true) {
            return;
        }
        imp.send_button.set_sensitive(false);
        imp.add_media_button.set_sensitive(false);
        imp.media_scroller.set_sensitive(false);
        imp.caption_entry.set_sensitive(false);

        let result = self
            .send_batch(send_as_file, send_as_video_note, group_media)
            .await;

        imp.sending.set(false);
        imp.send_button.set_sensitive(true);
        imp.add_media_button.set_sensitive(true);
        imp.media_scroller.set_sensitive(true);
        imp.caption_entry.set_sensitive(true);
        match result {
            Ok(()) => self.close(),
            Err(message) => self.show_toast(message),
        }
    }

    async fn send_batch(
        &self,
        send_as_file: bool,
        send_as_video_note: bool,
        group_media: bool,
    ) -> std::result::Result<(), String> {
        use tdlib::enums::*;
        use tdlib::types::*;

        let imp = self.imp();
        let paths = imp.paths.borrow().clone();
        if paths.is_empty() {
            return Err(gettextrs::gettext("No media selected"));
        }
        if send_as_video_note && (paths.len() != 1 || !is_video_path(&paths[0])) {
            return Err(gettextrs::gettext(
                "Video messages can only be sent one at a time",
            ));
        }

        let caption = imp.caption_entry.as_markdown().await;
        let chat = imp
            .chat
            .upgrade()
            .ok_or_else(|| gettextrs::gettext("Chat is no longer available"))?;
        let chat_id = chat.id();
        let client_id = chat.session_().client_().id();
        let topic = imp.topic.borrow().clone();
        let message_id = imp.reply_to.get();
        let reply_to = (message_id != 0).then(|| {
            InputMessageReplyTo::Message(InputMessageReplyToMessage {
                message_id,
                quote: None,
                checklist_task_id: 0,
                poll_option_id: String::new(),
            })
        });

        let grouped = group_media && paths.len() > 1 && !send_as_file && !send_as_video_note;

        if grouped {
            let mut sent_count = 0;
            for (album_index, album_paths) in paths.chunks(MAX_GROUPED_MEDIA).enumerate() {
                if album_paths.len() == 1 {
                    let path = &album_paths[0];
                    let index = album_index * MAX_GROUPED_MEDIA;
                    let dimensions = self.media_dimensions_for(path).await;
                    let content = input_media_content(
                        path,
                        dimensions,
                        if index == 0 { caption.clone() } else { None },
                        false,
                        false,
                    );

                    match tdlib::functions::send_message(
                        chat_id,
                        topic.clone(),
                        reply_to.clone(),
                        None,
                        content,
                        client_id,
                    )
                    .await
                    {
                        Ok(_) => sent_count += 1,
                        Err(e) => {
                            self.remove_sent_prefix(sent_count, caption.is_some());
                            return Err(e.message);
                        }
                    }
                } else {
                    let mut contents = Vec::with_capacity(album_paths.len());
                    for (index, path) in album_paths.iter().enumerate() {
                        let dimensions = self.media_dimensions_for(path).await;
                        contents.push(input_media_content(
                            path,
                            dimensions,
                            if sent_count == 0 && index == 0 {
                                caption.clone()
                            } else {
                                None
                            },
                            false,
                            false,
                        ));
                    }

                    match tdlib::functions::send_message_album(
                        chat_id,
                        topic.clone(),
                        reply_to.clone(),
                        None,
                        contents,
                        client_id,
                    )
                    .await
                    {
                        Ok(_) => sent_count += album_paths.len(),
                        Err(e) => {
                            self.remove_sent_prefix(sent_count, caption.is_some());
                            return Err(e.message);
                        }
                    }
                }
            }

            Ok(())
        } else {
            let mut sent_count = 0;
            for (index, path) in paths.iter().enumerate() {
                let dimensions = self.media_dimensions_for(path).await;
                let content = input_media_content(
                    path,
                    dimensions,
                    if index == 0 { caption.clone() } else { None },
                    send_as_file,
                    send_as_video_note,
                );

                match tdlib::functions::send_message(
                    chat_id,
                    topic.clone(),
                    reply_to.clone(),
                    None,
                    content,
                    client_id,
                )
                .await
                {
                    Ok(_) => sent_count += 1,
                    Err(e) => {
                        self.remove_sent_prefix(sent_count, caption.is_some());
                        return Err(e.message);
                    }
                }
            }

            Ok(())
        }
    }

    async fn media_dimensions_for(&self, path: &str) -> (i32, i32) {
        if is_video_path(path) {
            return (480, 480);
        }

        let path = path.to_owned();
        match gio::spawn_blocking(move || utils::decode_image_from_path(&path)).await {
            Ok(Ok(texture)) => (texture.width(), texture.height()),
            _ => (480, 480),
        }
    }

    fn remove_sent_prefix(&self, sent_count: usize, caption_was_sent: bool) {
        if sent_count == 0 {
            return;
        }

        let imp = self.imp();
        let mut paths = imp.paths.borrow_mut();
        let remove_count = sent_count.min(paths.len());
        paths.drain(0..remove_count);
        drop(paths);

        if caption_was_sent {
            imp.caption_entry.set_formatted_text(None);
        }
        self.update_preview();
        self.update_controls();
    }

    fn show_toast(&self, message: impl AsRef<str>) {
        self.imp().toast_overlay.add_toast(
            adw::Toast::builder()
                .title(message.as_ref())
                .timeout(3)
                .priority(adw::ToastPriority::High)
                .build(),
        );
    }
}

const MEDIA_PREVIEW_WIDTH: i32 = 520;

fn media_preview_cell(
    window: &SendMediaWindow,
    path: &str,
    index: usize,
    height: i32,
) -> gtk::Widget {
    let cell = gtk::Overlay::new();
    cell.add_css_class("media-preview-cell");
    cell.set_overflow(gtk::Overflow::Hidden);
    cell.set_size_request(-1, height);

    if is_video_path(path) {
        let video_preview = gtk::Box::new(gtk::Orientation::Vertical, 0);
        video_preview.add_css_class("media-preview-video");
        video_preview.set_valign(gtk::Align::Fill);
        video_preview.set_halign(gtk::Align::Fill);

        let icon = gtk::Image::from_icon_name("video-x-generic-symbolic");
        icon.set_pixel_size(48);
        icon.set_halign(gtk::Align::Center);
        icon.set_valign(gtk::Align::Center);
        video_preview.append(&icon);
        cell.set_child(Some(&video_preview));
    } else {
        let picture = gtk::Picture::new();
        picture.set_can_shrink(true);
        picture.set_content_fit(gtk::ContentFit::Cover);
        picture.set_filename(Some(path));
        cell.set_child(Some(&picture));
    }

    let remove_button = gtk::Button::from_icon_name("window-close-symbolic");
    remove_button.add_css_class("flat");
    remove_button.add_css_class("circular");
    remove_button.add_css_class("media-preview-remove");
    let remove_label = gettextrs::gettext("Remove media");
    remove_button.set_tooltip_text(Some(&remove_label));
    remove_button.update_property(&[gtk::accessible::Property::Label(&remove_label)]);
    remove_button.set_halign(gtk::Align::End);
    remove_button.set_valign(gtk::Align::Start);
    remove_button.set_margin_top(6);
    remove_button.set_margin_end(6);
    remove_button.set_visible(false);
    remove_button.connect_clicked(clone!(
        #[weak(rename_to = obj)]
        window,
        move |_| {
            obj.remove_media(index);
        }
    ));
    cell.add_overlay(&remove_button);

    let motion = gtk::EventControllerMotion::new();
    motion.connect_enter(clone!(
        #[weak]
        remove_button,
        move |_, _, _| {
            remove_button.set_visible(true);
        }
    ));
    motion.connect_leave(clone!(
        #[weak]
        remove_button,
        move |_| {
            remove_button.set_visible(false);
        }
    ));
    cell.add_controller(motion);

    cell.upcast()
}

fn preview_row_counts(item_count: usize) -> Vec<usize> {
    match item_count {
        0 => vec![],
        1 => vec![1],
        2 => vec![2],
        3 => vec![1, 2],
        4 => vec![2, 2],
        count => {
            let mut rows = match count % 3 {
                1 => vec![2, 2],
                2 => vec![2],
                _ => vec![],
            };
            rows.extend(std::iter::repeat(3).take((count - rows.iter().sum::<usize>()) / 3));
            rows
        }
    }
}

fn input_media_content(
    path: &str,
    (width, height): (i32, i32),
    caption: Option<tdlib::types::FormattedText>,
    send_as_file: bool,
    send_as_video_note: bool,
) -> tdlib::enums::InputMessageContent {
    use tdlib::enums::InputFile;
    use tdlib::enums::InputMessageContent;
    use tdlib::types::*;

    let file = InputFile::Local(InputFileLocal {
        path: path.to_owned(),
    });
    if send_as_file {
        InputMessageContent::InputMessageDocument(InputMessageDocument {
            document: InputDocument {
                document: file,
                thumbnail: None,
                disable_content_type_detection: true,
            },
            caption,
        })
    } else if send_as_video_note {
        InputMessageContent::InputMessageVideoNote(InputMessageVideoNote {
            video_note: InputVideoNote {
                video_note: file,
                thumbnail: None,
                duration: 0,
                length: width.min(height),
            },
            self_destruct_type: None,
        })
    } else if is_video_path(path) {
        InputMessageContent::InputMessageVideo(InputMessageVideo {
            video: InputVideo {
                video: file,
                thumbnail: None,
                cover: None,
                start_timestamp: 0,
                added_sticker_file_ids: vec![],
                duration: 0,
                width,
                height,
                supports_streaming: true,
            },
            caption,
            show_caption_above_media: false,
            self_destruct_type: None,
            has_spoiler: false,
        })
    } else {
        InputMessageContent::InputMessagePhoto(InputMessagePhoto {
            photo: InputPhoto {
                photo: file,
                thumbnail: None,
                video: None,
                added_sticker_file_ids: vec![],
                width,
                height,
            },
            caption,
            show_caption_above_media: false,
            self_destruct_type: None,
            has_spoiler: false,
        })
    }
}

fn is_video_path(path: &str) -> bool {
    let path_lower = path.to_lowercase();
    path_lower.ends_with(".mp4")
        || path_lower.ends_with(".mkv")
        || path_lower.ends_with(".avi")
        || path_lower.ends_with(".mov")
        || path_lower.ends_with(".webm")
        || path_lower.ends_with(".ogg")
}

fn unique_clipboard_path(temp_dir: &Path, extension: &str) -> Result<PathBuf> {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| anyhow!("Failed to create a clipboard file name: {e}"))?
        .as_nanos();
    let sequence = CLIPBOARD_FILE_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    Ok(temp_dir.join(format!("clipboard-{timestamp}-{sequence}.{extension}")))
}

async fn save_stream_to_file(stream: gio::InputStream, path: &Path) -> Result<()> {
    let file = gio::File::for_path(path);
    let file_stream = file
        .replace_future(
            None,
            false,
            gio::FileCreateFlags::REPLACE_DESTINATION,
            glib::Priority::DEFAULT,
        )
        .await?;

    file_stream
        .splice_future(
            &stream,
            gio::OutputStreamSpliceFlags::CLOSE_SOURCE | gio::OutputStreamSpliceFlags::CLOSE_TARGET,
            glib::Priority::DEFAULT,
        )
        .await?;

    Ok(())
}
