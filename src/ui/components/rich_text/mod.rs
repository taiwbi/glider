mod blocks;
mod math;
mod render;

use std::cell::Cell;
use std::cell::RefCell;
use std::collections::HashSet;
use std::path::Path;

use adw::prelude::*;
use gettextrs::gettext;
use glib::clone;
use gtk::gdk;
use gtk::gio;
use gtk::glib;
use gtk::pango;
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::CompositeTemplate;

use self::render::Block;
use self::render::TextBlockKind;
use crate::model;
use crate::ui;
use crate::utils;

const OBJECT_REPLACEMENT_CHARACTER: char = '\u{FFFC}';
const TRAILING_SPACING: i32 = 6;
const MAX_REMOTE_IMAGE_BYTES: usize = 12 * 1024 * 1024;

#[derive(Clone, Debug)]
enum Content {
    Formatted(tdlib::types::FormattedText),
    Telegram {
        text: tdlib::enums::RichText,
        session: glib::WeakRef<model::ClientStateSession>,
    },
    RichMessage {
        message: tdlib::types::RichMessage,
        session: glib::WeakRef<model::ClientStateSession>,
        source_message: glib::WeakRef<model::Message>,
        chat_id: i64,
        message_id: i64,
    },
}

mod imp {
    use super::*;

    #[derive(Debug, Default, CompositeTemplate)]
    #[template(resource = "/app/drey/paper-plane/ui/components/rich_text.ui")]
    pub(crate) struct RichTextView {
        pub(super) content: RefCell<Option<Content>>,
        pub(super) revealed_spoilers: RefCell<HashSet<usize>>,
        pub(super) expanded_quotes: RefCell<HashSet<usize>>,
        pub(super) copy_texts: RefCell<Vec<String>>,
        pub(super) trailing_space: Cell<Option<(i32, i32)>>,
        pub(super) trailing_label: RefCell<Option<(glib::WeakRef<gtk::Label>, String)>>,
        pub(super) load_generation: Cell<u64>,

        #[template_child]
        pub(super) blocks: TemplateChild<gtk::Box>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for RichTextView {
        const NAME: &'static str = "PaplRichTextView";
        type Type = super::RichTextView;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
            klass.set_css_name("richtext");
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for RichTextView {
        fn dispose(&self) {
            self.blocks.unparent();
        }
    }

    impl WidgetImpl for RichTextView {}
}

glib::wrapper! {
    /// Reusable renderer for message `FormattedText` and TDLib instant-view
    /// `RichText` trees.
    pub(crate) struct RichTextView(ObjectSubclass<imp::RichTextView>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl RichTextView {
    pub(crate) fn set_formatted_text(&self, text: tdlib::types::FormattedText) {
        self.set_content(Content::Formatted(text));
    }

    pub(crate) fn set_plain_text(&self, text: impl Into<String>) {
        self.set_formatted_text(tdlib::types::FormattedText {
            text: text.into(),
            entities: Vec::new(),
        });
    }

    /// Renders the recursive rich-text type used by Telegram instant views,
    /// including `RichTextIcon` documents downloaded through `session`.
    pub(crate) fn set_telegram_rich_text(
        &self,
        text: tdlib::enums::RichText,
        session: Option<&model::ClientStateSession>,
    ) {
        let weak_session = glib::WeakRef::new();
        weak_session.set(session);
        self.set_content(Content::Telegram {
            text,
            session: weak_session,
        });
    }

    /// Renders a TDLib `RichMessage` block tree (headings, lists, tables,
    /// quotes, collapsible details, code blocks, math, and embedded media).
    pub(crate) fn set_rich_message(
        &self,
        message: tdlib::types::RichMessage,
        session: Option<&model::ClientStateSession>,
        source_message: Option<&model::Message>,
        chat_id: i64,
        message_id: i64,
    ) {
        let weak_session = glib::WeakRef::new();
        weak_session.set(session);
        let weak_message = glib::WeakRef::new();
        weak_message.set(source_message);
        self.set_content(Content::RichMessage {
            message,
            session: weak_session,
            source_message: weak_message,
            chat_id,
            message_id,
        });
    }

    pub(crate) fn rich_message_preview(message: &tdlib::types::RichMessage) -> String {
        blocks::page_block_preview(&message.blocks)
    }

    pub(crate) fn has_content(&self) -> bool {
        match self.imp().content.borrow().as_ref() {
            Some(Content::Formatted(text)) => !text.text.is_empty(),
            Some(Content::Telegram { .. }) => true,
            Some(Content::RichMessage { message, .. }) => !message.blocks.is_empty(),
            None => false,
        }
    }

    pub(crate) fn plain_text(&self) -> String {
        match self.imp().content.borrow().as_ref() {
            Some(Content::Formatted(text)) => text.text.clone(),
            Some(Content::Telegram { text, .. }) => render::rich_text_plain(text),
            Some(Content::RichMessage { message, .. }) => blocks::page_block_preview(&message.blocks),
            None => String::new(),
        }
    }

    pub(crate) fn set_trailing_space(&self, size: Option<(i32, i32)>) {
        if self.imp().trailing_space.replace(size) != size {
            if size.is_none() || !self.apply_trailing_space() {
                self.rebuild();
            }
        }
    }

    pub(crate) fn add_content_class(&self, class: &str) {
        self.add_css_class(class);
    }

    fn set_content(&self, content: Content) {
        let imp = self.imp();
        imp.load_generation
            .set(imp.load_generation.get().wrapping_add(1));
        imp.content.replace(Some(content));
        imp.revealed_spoilers.borrow_mut().clear();
        imp.expanded_quotes.borrow_mut().clear();
        self.rebuild();
    }

    fn rebuild(&self) {
        let imp = self.imp();
        while let Some(child) = imp.blocks.first_child() {
            imp.blocks.remove(&child);
        }
        imp.trailing_label.borrow_mut().take();
        imp.copy_texts.borrow_mut().clear();

        let Some(content) = imp.content.borrow().clone() else {
            return;
        };

        imp.blocks.set_direction(gtk::TextDirection::None);
        self.remove_css_class("rich-message");

        let (blocks, image_session) = match content {
            Content::Formatted(text) => (
                render::formatted_blocks(&text, &imp.revealed_spoilers.borrow()),
                None,
            ),
            Content::Telegram { text, session } => {
                let mut spoiler_id = 0;
                let mut copy_texts = imp.copy_texts.borrow_mut();
                (
                    render::telegram_blocks(
                        &text,
                        &imp.revealed_spoilers.borrow(),
                        &mut spoiler_id,
                        &mut copy_texts,
                    ),
                    session.upgrade(),
                )
            }
            Content::RichMessage {
                message,
                session,
                source_message,
                chat_id,
                message_id,
            } => {
                self.add_css_class("rich-message");
                imp.blocks.set_direction(if message.is_rtl {
                    gtk::TextDirection::Rtl
                } else {
                    gtk::TextDirection::Ltr
                });
                let upgraded_session = session.upgrade();
                let upgraded_source = source_message.upgrade();
                let mut spoiler_id = 0;
                blocks::append_page_blocks(
                    self,
                    &imp.blocks,
                    &message.blocks,
                    upgraded_session.as_ref(),
                    upgraded_source.as_ref(),
                    message.is_rtl,
                    &mut spoiler_id,
                );

                if !message.is_full && chat_id != 0 && message_id != 0 {
                    if let Some(session_ref) = upgraded_session.as_ref() {
                        let generation = imp.load_generation.get();
                        let button = gtk::Button::builder()
                            .label(gettext("Show full message"))
                            .halign(gtk::Align::Start)
                            .margin_top(4)
                            .build();
                        button.add_css_class("pill");
                        button.connect_clicked(clone!(
                            #[weak(rename_to = obj)]
                            self,
                            #[weak]
                            session_ref,
                            #[strong]
                            source_message,
                            move |btn| {
                                btn.set_sensitive(false);
                                btn.set_label(&gettext("Loading…"));
                                let client_id = session_ref.client_().id();
                                utils::spawn(clone!(
                                    #[weak]
                                    obj,
                                    #[weak]
                                    btn,
                                    #[weak]
                                    session_ref,
                                    #[strong]
                                    source_message,
                                    async move {
                                        if obj.imp().load_generation.get() != generation {
                                            return;
                                        }
                                        match tdlib::functions::get_full_rich_message(
                                            chat_id,
                                            message_id,
                                            client_id,
                                        )
                                        .await
                                        {
                                            Ok(tdlib::enums::RichMessage::RichMessage(full)) => {
                                                if obj.imp().load_generation.get() == generation {
                                                    obj.set_rich_message(
                                                        full,
                                                        Some(&session_ref),
                                                        source_message.upgrade().as_ref(),
                                                        chat_id,
                                                        message_id,
                                                    );
                                                }
                                            }
                                            Err(error) => {
                                                log::warn!(
                                                    "Failed to load full rich message: {error:?}"
                                                );
                                                btn.set_label(&gettext("Try again"));
                                                btn.set_sensitive(true);
                                            }
                                        }
                                    }
                                ));
                            }
                        ));
                        imp.blocks.append(&button);
                    }
                }

                self.append_trailing_space();
                return;
            }
        };

        for block in blocks {
            match block {
                Block::Text {
                    markup,
                    plain,
                    kind,
                } => {
                    let widget = self.build_text_block(&markup, &plain, kind);
                    imp.blocks.append(&widget);
                }
                Block::RemoteImage { alt, url } => {
                    imp.blocks.append(&self.build_remote_image(&alt, &url));
                }
                Block::TelegramImage {
                    document,
                    width,
                    height,
                } => {
                    imp.blocks.append(&self.build_telegram_image(
                        document,
                        width,
                        height,
                        image_session.as_ref(),
                    ));
                }
            }
        }

        self.append_trailing_space();
    }

    fn append_trailing_space(&self) {
        let imp = self.imp();
        // Keep timestamps/read indicators on their own footer line. Appending
        // logical trailing space to RTL text puts that space on the left while
        // the indicator overlay remains on the right, which lets them overlap.
        if imp.trailing_space.get().is_some() {
            let label = self.new_label("", "");
            imp.blocks.append(&label);
            let weak_label = glib::WeakRef::new();
            weak_label.set(Some(&label));
            imp.trailing_label
                .replace(Some((weak_label, String::new())));
            self.apply_trailing_space();
        }
    }

    fn apply_trailing_space(&self) -> bool {
        let imp = self.imp();
        let trailing_label = imp.trailing_label.borrow();
        let Some((weak_label, markup)) = trailing_label.as_ref() else {
            return false;
        };
        let Some(label) = weak_label.upgrade() else {
            return false;
        };

        if let Some((width, height)) = imp.trailing_space.get() {
            reserve_trailing_space(&label, markup, width, height);
        } else {
            label.set_markup(markup);
            label.set_attributes(None);
        }
        true
    }

    fn build_text_block(&self, markup: &str, plain: &str, kind: TextBlockKind) -> gtk::Widget {
        let label = self.new_label(markup, plain);

        match kind {
            TextBlockKind::Paragraph => label.upcast(),
            TextBlockKind::Code => {
                label.add_css_class("rich-text-code");
                label.upcast()
            }
            TextBlockKind::Equation => {
                label.add_css_class("rich-text-equation");
                label.set_xalign(0.5);
                label.upcast()
            }
            TextBlockKind::Quote { id, expandable } => {
                let quote = gtk::Box::builder()
                    .orientation(gtk::Orientation::Horizontal)
                    .spacing(8)
                    .build();
                quote.add_css_class("rich-text-quote");
                quote.set_direction(text_direction(plain));

                let bar = gtk::Separator::new(gtk::Orientation::Vertical);
                bar.add_css_class("rich-text-quote-bar");
                quote.append(&bar);

                let content = gtk::Box::builder()
                    .orientation(gtk::Orientation::Vertical)
                    .hexpand(true)
                    .build();
                content.append(&label);

                if expandable {
                    let expanded = self.imp().expanded_quotes.borrow().contains(&id);
                    if !expanded {
                        label.set_lines(3);
                        label.set_ellipsize(pango::EllipsizeMode::End);
                    }

                    let button = gtk::Button::from_icon_name(if expanded {
                        "go-up-symbolic"
                    } else {
                        "view-more-symbolic"
                    });
                    button.add_css_class("flat");
                    button.add_css_class("circular");
                    button.set_halign(gtk::Align::End);
                    button.set_tooltip_text(Some(&if expanded {
                        gettext("Collapse quote")
                    } else {
                        gettext("Show full quote")
                    }));
                    button.connect_clicked(clone!(
                        #[weak(rename_to = obj)]
                        self,
                        move |_| {
                            let mut expanded_quotes = obj.imp().expanded_quotes.borrow_mut();
                            if !expanded_quotes.insert(id) {
                                expanded_quotes.remove(&id);
                            }
                            drop(expanded_quotes);
                            obj.rebuild();
                        }
                    ));
                    content.append(&button);
                }
                quote.append(&content);

                quote.upcast()
            }
        }
    }

    pub(super) fn new_label(&self, markup: &str, plain: &str) -> gtk::Label {
        let rtl = is_rtl(plain);
        let label = gtk::Label::builder()
            .use_markup(true)
            .wrap(true)
            .wrap_mode(pango::WrapMode::WordChar)
            .selectable(true)
            .xalign(0.0)
            .yalign(0.0)
            .justify(gtk::Justification::Left)
            .build();
        label.set_direction(if rtl {
            gtk::TextDirection::Rtl
        } else {
            gtk::TextDirection::Ltr
        });
        label.set_markup(markup);
        label.connect_activate_link(clone!(
            #[weak(rename_to = obj)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, uri| obj.activate_link(uri)
        ));
        label
    }

    pub(super) fn build_remote_image(&self, alt: &str, url: &str) -> gtk::Widget {
        let overlay = gtk::Overlay::new();
        overlay.add_css_class("rich-text-image");
        overlay.set_overflow(gtk::Overflow::Hidden);
        overlay.set_tooltip_text((!alt.is_empty()).then_some(alt));

        let picture = gtk::Picture::builder()
            .content_fit(gtk::ContentFit::Contain)
            .can_shrink(true)
            .height_request(180)
            .build();
        overlay.set_child(Some(&picture));

        let button = gtk::Button::builder()
            .label(if alt.is_empty() {
                gettext("Load image")
            } else {
                alt.to_owned()
            })
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .build();
        button.add_css_class("pill");
        overlay.add_overlay(&button);

        let url = url.to_owned();
        let load_url = url.clone();
        button.connect_clicked(clone!(
            #[weak]
            picture,
            #[weak]
            button,
            move |_| {
                button.set_sensitive(false);
                button.set_label(&gettext("Loading image…"));
                let file = gio::File::for_uri(&load_url);
                utils::spawn(clone!(
                    #[weak]
                    picture,
                    #[weak]
                    button,
                    async move {
                        match file.load_bytes_future().await {
                            Ok((bytes, _)) if bytes.len() <= MAX_REMOTE_IMAGE_BYTES => {
                                match gdk::Texture::from_bytes(&bytes) {
                                    Ok(texture) => {
                                        picture.set_paintable(Some(&texture));
                                        button.set_visible(false);
                                    }
                                    Err(error) => {
                                        log::warn!("Failed to decode rich-text image: {error}");
                                        button.set_label(&gettext("Try again"));
                                        button.set_sensitive(true);
                                    }
                                }
                            }
                            Ok(_) => {
                                log::warn!("Refusing an oversized rich-text image");
                                button.set_label(&gettext("Image is too large"));
                            }
                            Err(error) => {
                                log::warn!("Failed to load rich-text image: {error}");
                                button.set_label(&gettext("Try again"));
                                button.set_sensitive(true);
                            }
                        }
                    }
                ));
            }
        ));

        let click = gtk::GestureClick::new();
        click.connect_released(clone!(
            #[weak(rename_to = obj)]
            self,
            move |_, _, _, _| ui::links::open_external_uri(&obj, &url)
        ));
        picture.add_controller(click);

        overlay.upcast()
    }

    pub(super) fn build_telegram_image(
        &self,
        document: tdlib::types::Document,
        width: i32,
        height: i32,
        session: Option<&model::ClientStateSession>,
    ) -> gtk::Widget {
        let picture = gtk::Picture::builder()
            .content_fit(gtk::ContentFit::Contain)
            .can_shrink(true)
            .width_request(width.clamp(48, 360))
            .height_request(height.clamp(48, 240))
            .build();
        picture.add_css_class("rich-text-image");
        picture.set_overflow(gtk::Overflow::Hidden);

        if let Some(minithumbnail) = &document.minithumbnail {
            if let Ok(texture) = gdk::Texture::from_bytes(&glib::Bytes::from_owned(
                glib::base64_decode(&minithumbnail.data),
            )) {
                picture.set_paintable(Some(&texture));
            }
        }

        let file = document.document;
        if file.local.is_downloading_completed && Path::new(&file.local.path).exists() {
            load_local_image(&picture, file.local.path);
        } else if let Some(session) = session {
            let file_id = file.id;
            utils::spawn(clone!(
                #[weak]
                picture,
                #[weak]
                session,
                async move {
                    match session.download_file(file_id).await {
                        Ok(file) => load_local_image(&picture, file.local.path),
                        Err(error) => {
                            log::warn!("Failed to download Telegram rich-text image: {error:?}")
                        }
                    }
                }
            ));
        }

        picture.upcast()
    }

    fn activate_link(&self, uri: &str) -> glib::Propagation {
        if let Some(id) = uri
            .strip_prefix("paper-plane-spoiler:")
            .and_then(|id| id.parse().ok())
        {
            self.imp().revealed_spoilers.borrow_mut().insert(id);
            self.rebuild();
            return glib::Propagation::Stop;
        }

        if let Some(id) = uri
            .strip_prefix("paper-plane-copy:")
            .and_then(|id| id.parse::<usize>().ok())
        {
            if let Some(text) = self.imp().copy_texts.borrow().get(id).cloned() {
                self.clipboard().set_text(&text);
                utils::show_toast(self, gettext("Copied to clipboard"));
            }
            return glib::Propagation::Stop;
        }

        if uri.starts_with("paper-plane-media-timestamp:") {
            // The renderer deliberately doesn't own a media pipeline. A future
            // message-content action can consume this without changing parsing.
            return glib::Propagation::Stop;
        }

        ui::links::open_link(self, uri);
        glib::Propagation::Stop
    }
}

fn reserve_trailing_space(label: &gtk::Label, markup: &str, width: i32, height: i32) {
    label.set_markup(&format!("{markup}{OBJECT_REPLACEMENT_CHARACTER}"));
    let Some(start) = label.text().rfind(OBJECT_REPLACEMENT_CHARACTER) else {
        return;
    };

    let attributes = pango::AttrList::new();
    let logical = pango::Rectangle::new(
        0,
        -(height - height / 4) * pango::SCALE,
        (width + TRAILING_SPACING) * pango::SCALE,
        height * pango::SCALE,
    );
    let mut shape = pango::AttrShape::new(&logical, &logical);
    shape.set_start_index(start as u32);
    shape.set_end_index((start + OBJECT_REPLACEMENT_CHARACTER.len_utf8()) as u32);
    attributes.insert(shape);
    label.set_attributes(Some(&attributes));
}

pub(super) fn load_local_image(picture: &gtk::Picture, path: String) {
    utils::spawn(clone!(
        #[weak]
        picture,
        async move {
            match gio::spawn_blocking(move || utils::decode_image_from_path(&path)).await {
                Ok(Ok(texture)) => picture.set_paintable(Some(&texture)),
                Ok(Err(error)) => log::warn!("Failed to decode Telegram rich-text image: {error}"),
                Err(_) => log::warn!("Rich-text image worker panicked"),
            }
        }
    ));
}

fn text_direction(text: &str) -> gtk::TextDirection {
    if is_rtl(text) {
        gtk::TextDirection::Rtl
    } else {
        gtk::TextDirection::Ltr
    }
}

fn is_rtl(text: &str) -> bool {
    matches!(
        pango::find_base_dir(text),
        pango::Direction::Rtl | pango::Direction::WeakRtl
    )
}
