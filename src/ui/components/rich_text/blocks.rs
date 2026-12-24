//! Widget builders for TDLib `PageBlock` trees inside rich messages.

use std::path::Path;

use gettextrs::gettext;
use glib::clone;
use gtk::gdk;
use gtk::gio;
use gtk::glib;
use gtk::pango;
use gtk::prelude::*;
use gtk::subclass::prelude::*;

use super::math;
use super::render;
use super::RichTextView;
use crate::model;
use crate::ui;
use crate::utils;

const RICH_CONTENT_MAX_WIDTH: i32 = 520;
const SLIDESHOW_REF_WIDTH: f64 = 480.0;
const SLIDESHOW_MIN_HEIGHT: i32 = 180;
const SLIDESHOW_MAX_HEIGHT: i32 = 340;

pub(super) fn append_page_blocks(
    view: &RichTextView,
    container: &gtk::Box,
    blocks: &[tdlib::enums::PageBlock],
    session: Option<&model::ClientStateSession>,
    source_message: Option<&model::Message>,
    is_rtl: bool,
    spoiler_id: &mut usize,
) {
    let mut i = 0;
    while i < blocks.len() {
        // Group consecutive captionless visual photos into an album mosaic.
        if is_groupable_photo(&blocks[i]) {
            let mut end = i + 1;
            while end < blocks.len() && is_groupable_photo(&blocks[end]) {
                end += 1;
            }
            if end - i > 1 {
                container.append(&build_collage(
                    view,
                    &blocks[i..end],
                    None,
                    session,
                    source_message,
                    is_rtl,
                    spoiler_id,
                ));
                i = end;
                continue;
            }
        }

        if let Some(widget) = build_page_block(
            view,
            &blocks[i],
            session,
            source_message,
            is_rtl,
            spoiler_id,
        ) {
            container.append(&widget);
        }
        i += 1;
    }
}

fn is_groupable_photo(block: &tdlib::enums::PageBlock) -> bool {
    matches!(
        block,
        tdlib::enums::PageBlock::Photo(data) if data.photo.is_some() && data.caption.is_none()
    )
}

fn build_page_block(
    view: &RichTextView,
    block: &tdlib::enums::PageBlock,
    session: Option<&model::ClientStateSession>,
    source_message: Option<&model::Message>,
    is_rtl: bool,
    spoiler_id: &mut usize,
) -> Option<gtk::Widget> {
    use tdlib::enums::PageBlock::*;

    match block {
        Anchor(_) => None,
        Divider => {
            let sep = gtk::Separator::new(gtk::Orientation::Horizontal);
            sep.add_css_class("rich-text-divider");
            Some(sep.upcast())
        }
        Title(data) => Some(rich_text_widget(
            view,
            &data.title,
            session,
            is_rtl,
            spoiler_id,
            &["rich-text-title"],
        )),
        Subtitle(data) => Some(rich_text_widget(
            view,
            &data.subtitle,
            session,
            is_rtl,
            spoiler_id,
            &["rich-text-subtitle", "dim-label"],
        )),
        Header(data) => Some(rich_text_widget(
            view,
            &data.header,
            session,
            is_rtl,
            spoiler_id,
            &["rich-text-h2"],
        )),
        Subheader(data) => Some(rich_text_widget(
            view,
            &data.subheader,
            session,
            is_rtl,
            spoiler_id,
            &["rich-text-h3"],
        )),
        SectionHeading(data) => {
            let class = match data.size {
                ..=1 => "rich-text-h1",
                2 => "rich-text-h2",
                3 => "rich-text-h3",
                4 => "rich-text-h4",
                5 => "rich-text-h5",
                _ => "rich-text-h6",
            };
            Some(rich_text_widget(
                view,
                &data.text,
                session,
                is_rtl,
                spoiler_id,
                &[class],
            ))
        }
        Kicker(data) => Some(rich_text_widget(
            view,
            &data.kicker,
            session,
            is_rtl,
            spoiler_id,
            &["rich-text-kicker", "caption-heading", "dim-label"],
        )),
        AuthorDate(data) => {
            let box_ = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(6)
                .build();
            box_.set_direction(if is_rtl {
                gtk::TextDirection::Rtl
            } else {
                gtk::TextDirection::Ltr
            });
            box_.append(&rich_text_widget(
                view,
                &data.author,
                session,
                is_rtl,
                spoiler_id,
                &["caption", "dim-label"],
            ));
            if data.publish_date > 0 {
                if let Ok(dt) = glib::DateTime::from_unix_utc(data.publish_date as i64)
                    .and_then(|t| t.to_local())
                    .and_then(|t| t.format("%Y-%m-%d"))
                {
                    let date_label = gtk::Label::new(Some(&dt));
                    date_label.add_css_class("caption");
                    date_label.add_css_class("dim-label");
                    box_.append(&date_label);
                }
            }
            Some(box_.upcast())
        }
        Paragraph(data) => Some(rich_text_widget(
            view,
            &data.text,
            session,
            is_rtl,
            spoiler_id,
            &[],
        )),
        Footer(data) => Some(rich_text_widget(
            view,
            &data.footer,
            session,
            is_rtl,
            spoiler_id,
            &["caption", "dim-label"],
        )),
        Thinking(data) => Some(rich_text_widget(
            view,
            &data.text,
            session,
            is_rtl,
            spoiler_id,
            &["rich-text-thinking", "dim-label"],
        )),
        Preformatted(data) => Some(build_code_block(
            view,
            &data.text,
            &data.language,
            session,
            spoiler_id,
        )),
        MathematicalExpression(data) => {
            let markup = math::equation_markup(&data.expression);
            let scroller = gtk::ScrolledWindow::builder()
                .hscrollbar_policy(gtk::PolicyType::Automatic)
                .vscrollbar_policy(gtk::PolicyType::Never)
                .propagate_natural_width(true)
                .propagate_natural_height(true)
                .max_content_width(RICH_CONTENT_MAX_WIDTH)
                .valign(gtk::Align::Start)
                .build();
            let label = view.new_label(&markup, &data.expression);
            label.add_css_class("rich-text-equation");
            label.set_wrap(false);
            label.set_xalign(0.5);
            scroller.set_child(Some(&label));
            Some(scroller.upcast())
        }
        List(data) => Some(build_list(
            view,
            &data.items,
            session,
            source_message,
            is_rtl,
            spoiler_id,
        )),
        BlockQuote(data) => Some(build_quote_blocks(
            view,
            &data.blocks,
            data.credit.as_ref(),
            false,
            session,
            source_message,
            is_rtl,
            spoiler_id,
        )),
        ExpandableBlockQuote(data) => Some(build_quote_blocks(
            view,
            &data.blocks,
            data.credit.as_ref(),
            true,
            session,
            source_message,
            is_rtl,
            spoiler_id,
        )),
        PullQuote(data) => {
            let box_ = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(4)
                .build();
            box_.add_css_class("rich-text-pull-quote");
            let text = rich_text_widget(view, &data.text, session, is_rtl, spoiler_id, &[]);
            box_.append(&text);
            if let Some(credit) = &data.credit {
                box_.append(&rich_text_widget(
                    view,
                    credit,
                    session,
                    is_rtl,
                    spoiler_id,
                    &["caption", "dim-label"],
                ));
            }
            Some(box_.upcast())
        }
        Details(data) => Some(build_details(
            view,
            &data.header,
            &data.blocks,
            data.is_open,
            session,
            source_message,
            is_rtl,
            spoiler_id,
        )),
        Table(data) => Some(build_table(view, data, session, is_rtl, spoiler_id)),
        Photo(data) => Some(build_photo_block(
            view,
            data.photo.as_ref(),
            data.caption.as_ref(),
            (!data.url.is_empty()).then_some(data.url.as_str()),
            data.has_spoiler,
            session,
            source_message,
            is_rtl,
            spoiler_id,
            None,
        )),
        Animation(data) => Some(build_animation_card(
            view,
            data.animation.as_ref(),
            data.caption.as_ref(),
            session,
            source_message,
            is_rtl,
            spoiler_id,
        )),
        Video(data) => Some(build_video_card(
            view,
            data.video.as_ref(),
            data.caption.as_ref(),
            session,
            source_message,
            is_rtl,
            spoiler_id,
        )),
        Document(data) => {
            let name = if data.document.file_name.is_empty() {
                gettext("Document")
            } else {
                data.document.file_name.clone()
            };
            Some(build_file_card(
                view,
                "folder-documents-symbolic",
                &name,
                &data.document.document,
                model::AutoDownloadKind::Document,
                data.caption.as_ref(),
                session,
                source_message,
                is_rtl,
                spoiler_id,
            ))
        }
        Audio(data) => {
            let title = match (data.audio.title.is_empty(), data.audio.performer.is_empty()) {
                (false, false) => format!("{} — {}", data.audio.performer, data.audio.title),
                (false, true) => data.audio.title.clone(),
                (true, false) => data.audio.performer.clone(),
                (true, true) => gettext("Audio"),
            };
            Some(build_file_card(
                view,
                "audio-x-generic-symbolic",
                &title,
                &data.audio.audio,
                model::AutoDownloadKind::Audio,
                data.caption.as_ref(),
                session,
                source_message,
                is_rtl,
                spoiler_id,
            ))
        }
        VoiceNote(data) => {
            let title = format!(
                "{} ({})",
                gettext("Voice message"),
                utils::human_friendly_duration(data.voice_note.duration)
            );
            Some(build_file_card(
                view,
                "audio-x-generic-symbolic",
                &title,
                &data.voice_note.voice,
                model::AutoDownloadKind::VoiceAndVideoMessages,
                data.caption.as_ref(),
                session,
                source_message,
                is_rtl,
                spoiler_id,
            ))
        }
        Cover(data) => build_page_block(
            view,
            &data.cover,
            session,
            source_message,
            is_rtl,
            spoiler_id,
        ),
        Collage(data) => Some(build_collage(
            view,
            &data.blocks,
            data.caption.as_ref(),
            session,
            source_message,
            is_rtl,
            spoiler_id,
        )),
        Slideshow(data) => Some(build_slideshow(
            view,
            &data.blocks,
            data.caption.as_ref(),
            session,
            source_message,
            is_rtl,
            spoiler_id,
        )),
        EmbeddedPost(data) => {
            let card = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(6)
                .build();
            card.add_css_class("rich-text-card");
            if !data.author.is_empty() {
                let author = gtk::Label::new(Some(&data.author));
                author.add_css_class("caption-heading");
                apply_label_direction(&author, is_rtl, &data.author);
                card.append(&author);
            }
            append_page_blocks(
                view,
                &card,
                &data.blocks,
                session,
                source_message,
                is_rtl,
                spoiler_id,
            );
            if let Some(caption) = &data.caption {
                append_caption(view, &card, caption, session, is_rtl, spoiler_id);
            }
            Some(card.upcast())
        }
        Embedded(data) => {
            let card = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(4)
                .build();
            card.add_css_class("rich-text-card");
            if !data.url.is_empty() {
                let markup = render::link(&data.url, render::escape(&data.url));
                let label = view.new_label(&markup, &data.url);
                apply_label_direction(&label, is_rtl, &data.url);
                card.append(&label);
            } else {
                let label = gtk::Label::new(Some(&gettext("Embedded content")));
                label.add_css_class("dim-label");
                apply_label_direction(&label, is_rtl, &gettext("Embedded content"));
                card.append(&label);
            }
            if let Some(caption) = &data.caption {
                append_caption(view, &card, caption, session, is_rtl, spoiler_id);
            }
            Some(card.upcast())
        }
        ChatLink(data) => {
            let uri = format!("tg://resolve?domain={}", data.username);
            let button = gtk::Button::builder()
                .label(if data.title.is_empty() {
                    format!("@{}", data.username)
                } else {
                    data.title.clone()
                })
                .halign(gtk::Align::Start)
                .build();
            button.add_css_class("rich-text-inline-button");
            button.connect_clicked(clone!(
                #[weak]
                view,
                move |_| ui::links::open_link(&view, &uri)
            ));
            Some(button.upcast())
        }
        RelatedArticles(data) => {
            let box_ = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(4)
                .build();
            box_.add_css_class("rich-text-card");
            box_.append(&rich_text_widget(
                view,
                &data.header,
                session,
                is_rtl,
                spoiler_id,
                &["caption-heading"],
            ));
            for article in &data.articles {
                let title = if article.title.is_empty() {
                    article.url.as_str()
                } else {
                    article.title.as_str()
                };
                let markup = render::link(&article.url, render::escape(title));
                let label = view.new_label(&markup, title);
                apply_label_direction(&label, is_rtl, title);
                box_.append(&label);
            }
            Some(box_.upcast())
        }
        Map(data) => {
            let lat = data.location.latitude;
            let lon = data.location.longitude;
            let uri = format!("https://www.openstreetmap.org/?mlat={lat}&mlon={lon}");
            let card = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(4)
                .build();
            card.add_css_class("rich-text-card");
            let text = format!("{}: {lat:.5}, {lon:.5}", gettext("Location"));
            let markup = render::link(&uri, render::escape(&text));
            let label = view.new_label(&markup, &text);
            apply_label_direction(&label, is_rtl, &text);
            card.append(&label);
            if let Some(caption) = &data.caption {
                append_caption(view, &card, caption, session, is_rtl, spoiler_id);
            }
            Some(card.upcast())
        }
        ButtonRow(data) => Some(build_button_row(view, &data.buttons, data.align.as_ref())),
        Unsupported => {
            let label = gtk::Label::new(Some(&gettext("Unsupported block")));
            label.add_css_class("caption");
            label.add_css_class("dim-label");
            apply_label_direction(&label, is_rtl, &gettext("Unsupported block"));
            Some(label.upcast())
        }
    }
}

fn apply_label_direction(label: &gtk::Label, is_rtl: bool, plain: &str) {
    let rtl = is_rtl || super::is_rtl(plain);
    // In GTK 4, both `xalign` and `justify` are logical (mirrored by widget
    // direction), so `xalign = 0.0` + `Justification::Left` aligns to physical
    // right in RTL and physical left in LTR.
    label.set_direction(if rtl {
        gtk::TextDirection::Rtl
    } else {
        gtk::TextDirection::Ltr
    });
    label.set_xalign(0.0);
    label.set_justify(gtk::Justification::Left);
    label.set_hexpand(true);
}

fn with_rtl_mark(markup: &str, is_rtl: bool, plain: &str) -> String {
    if is_rtl && !super::is_rtl(plain) && !plain.is_empty() {
        format!("\u{200F}{markup}")
    } else {
        markup.to_owned()
    }
}

fn button_style_class(
    style: &tdlib::enums::ButtonStyle,
    action: &tdlib::enums::InlineKeyboardButtonType,
) -> &'static str {
    match (style, action) {
        (tdlib::enums::ButtonStyle::Primary, _) => "rich-btn-primary",
        (tdlib::enums::ButtonStyle::Success, _) => "rich-btn-success",
        (tdlib::enums::ButtonStyle::Danger, _) => "rich-btn-danger",
        (tdlib::enums::ButtonStyle::Link, _) => "rich-btn-link",
        (tdlib::enums::ButtonStyle::Default, tdlib::enums::InlineKeyboardButtonType::Url(_)) => {
            "rich-btn-primary"
        }
        (
            tdlib::enums::ButtonStyle::Default,
            tdlib::enums::InlineKeyboardButtonType::CopyText(_),
        ) => "rich-btn-success",
        _ => "rich-btn-default",
    }
}

fn make_inline_badge_button(
    view: &RichTextView,
    label: &str,
    style: &tdlib::enums::ButtonStyle,
    action: &tdlib::enums::InlineKeyboardButtonType,
) -> gtk::Button {
    let display = match action {
        tdlib::enums::InlineKeyboardButtonType::Url(_) => format!("{label} ↗"),
        tdlib::enums::InlineKeyboardButtonType::CopyText(_) => format!("{label} ⧉"),
        _ => label.to_owned(),
    };
    let btn = gtk::Button::with_label(&display);
    btn.add_css_class("rich-btn-badge");
    btn.add_css_class(button_style_class(style, action));
    btn.set_valign(gtk::Align::Center);
    match action {
        tdlib::enums::InlineKeyboardButtonType::Url(url) => {
            let url = url.url.clone();
            btn.connect_clicked(clone!(
                #[weak]
                view,
                move |_| ui::links::open_link(&view, &url)
            ));
        }
        tdlib::enums::InlineKeyboardButtonType::CopyText(copy) => {
            let text = copy.text.clone();
            btn.connect_clicked(clone!(
                #[weak]
                view,
                move |_| {
                    view.clipboard().set_text(&text);
                    utils::show_toast(&view, gettext("Copied to clipboard"));
                }
            ));
        }
        tdlib::enums::InlineKeyboardButtonType::User(user) => {
            let uri = format!("tg://user?id={}", user.user_id);
            btn.connect_clicked(clone!(
                #[weak]
                view,
                move |_| ui::links::open_link(&view, &uri)
            ));
        }
        _ => btn.set_sensitive(false),
    }
    btn
}

fn strip_anchor_tags(markup: &str) -> String {
    let mut out = String::with_capacity(markup.len());
    let mut rest = markup;
    while let Some(pos) = rest.find("<a ") {
        out.push_str(&rest[..pos]);
        if let Some(end) = rest[pos..].find('>') {
            rest = &rest[pos + end + 1..];
        } else {
            rest = "";
            break;
        }
    }
    out.push_str(rest);
    out.replace("</a>", "")
}

fn rich_text_with_inline_buttons(
    view: &RichTextView,
    text: &tdlib::enums::RichText,
    session: Option<&model::ClientStateSession>,
    is_rtl: bool,
    spoiler_id: &mut usize,
    classes: &[&str],
) -> gtk::Widget {
    let segments = {
        let imp = view.imp();
        let mut copy_texts = imp.copy_texts.borrow_mut();
        render::telegram_segments(
            text,
            &imp.revealed_spoilers.borrow(),
            spoiler_id,
            &mut copy_texts,
        )
    };

    let plain = render::rich_text_plain(text);
    let rtl = is_rtl || super::is_rtl(&plain);
    let text_view = gtk::TextView::builder()
        .editable(false)
        .cursor_visible(false)
        .wrap_mode(gtk::WrapMode::WordChar)
        .hexpand(true)
        // `GtkTextView` mirrors `Justification::Left` using Pango base_dir.
        .justification(gtk::Justification::Left)
        .build();
    text_view.set_direction(if rtl {
        gtk::TextDirection::Rtl
    } else {
        gtk::TextDirection::Ltr
    });
    text_view.add_css_class("rich-text-inline-view");
    for class in classes {
        text_view.add_css_class(class);
    }

    let buffer = text_view.buffer();
    if is_rtl && !super::is_rtl(&plain) && !plain.is_empty() {
        let mut iter = buffer.end_iter();
        buffer.insert(&mut iter, "\u{200F}");
    }
    for segment in segments {
        match segment {
            render::RichSegment::Text { markup, .. } => {
                let mut iter = buffer.end_iter();
                let safe_markup = strip_anchor_tags(&markup);
                buffer.insert_markup(&mut iter, &safe_markup);
            }
            render::RichSegment::Button {
                label,
                style,
                action,
            } => {
                let mut iter = buffer.end_iter();
                let anchor = buffer.create_child_anchor(&mut iter);
                let button = make_inline_badge_button(view, &label, &style, &action);
                text_view.add_child_at_anchor(&button, &anchor);
            }
            render::RichSegment::Image {
                document,
                width,
                height,
            } => {
                let mut iter = buffer.end_iter();
                let anchor = buffer.create_child_anchor(&mut iter);
                let img = view.build_telegram_image(document, width, height, session);
                text_view.add_child_at_anchor(&img, &anchor);
            }
        }
    }

    text_view.upcast()
}

fn rich_text_widget(
    view: &RichTextView,
    text: &tdlib::enums::RichText,
    session: Option<&model::ClientStateSession>,
    is_rtl: bool,
    spoiler_id: &mut usize,
    classes: &[&str],
) -> gtk::Widget {
    if render::contains_inline_button(text) {
        return rich_text_with_inline_buttons(view, text, session, is_rtl, spoiler_id, classes);
    }

    let blocks = {
        let imp = view.imp();
        let mut copy_texts = imp.copy_texts.borrow_mut();
        render::telegram_blocks(
            text,
            &imp.revealed_spoilers.borrow(),
            spoiler_id,
            &mut copy_texts,
        )
    };
    if blocks.len() == 1 {
        if let render::Block::Text { markup, plain, .. } = &blocks[0] {
            let directed = with_rtl_mark(markup, is_rtl, plain);
            let label = view.new_label(&directed, plain);
            apply_label_direction(&label, is_rtl, plain);
            for class in classes {
                label.add_css_class(class);
            }
            return label.upcast();
        }
    }

    let box_ = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(4)
        .hexpand(true)
        .build();
    for class in classes {
        box_.add_css_class(class);
    }
    for block in blocks {
        match block {
            render::Block::Text { markup, plain, .. } => {
                let directed = with_rtl_mark(&markup, is_rtl, &plain);
                let label = view.new_label(&directed, &plain);
                apply_label_direction(&label, is_rtl, &plain);
                box_.append(&label);
            }
            render::Block::RemoteImage { alt, url } => {
                box_.append(&view.build_remote_image(&alt, &url));
            }
            render::Block::TelegramImage {
                document,
                width,
                height,
            } => {
                box_.append(&view.build_telegram_image(document, width, height, session));
            }
        }
    }
    box_.upcast()
}

fn build_code_block(
    view: &RichTextView,
    text: &tdlib::enums::RichText,
    language: &str,
    session: Option<&model::ClientStateSession>,
    spoiler_id: &mut usize,
) -> gtk::Widget {
    let outer = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(0)
        .hexpand(true)
        .valign(gtk::Align::Start)
        .build();
    outer.add_css_class("rich-text-code-block");
    outer.set_overflow(gtk::Overflow::Hidden);
    outer.set_direction(gtk::TextDirection::Ltr);

    let plain = render::rich_text_plain(text);

    // Header bar with language label + Copy button (matches Telegram Desktop).
    let header = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(8)
        .build();
    header.add_css_class("rich-text-code-header");
    let lang_label = gtk::Label::new(Some(if language.is_empty() {
        "code"
    } else {
        language
    }));
    lang_label.add_css_class("caption");
    lang_label.add_css_class("rich-text-code-lang");
    lang_label.set_xalign(0.0);
    lang_label.set_hexpand(true);
    header.append(&lang_label);

    let copy_btn = gtk::Button::with_label(&gettext("Copy"));
    copy_btn.add_css_class("flat");
    copy_btn.add_css_class("caption");
    copy_btn.add_css_class("rich-text-code-copy");
    let copy_text = plain.clone();
    copy_btn.connect_clicked(clone!(
        #[weak]
        view,
        move |btn| {
            view.clipboard().set_text(&copy_text);
            btn.set_label(&gettext("Copied"));
            utils::show_toast(&view, gettext("Copied to clipboard"));
            let weak_btn = btn.downgrade();
            glib::timeout_add_seconds_local_once(2, move || {
                if let Some(btn) = weak_btn.upgrade() {
                    btn.set_label(&gettext("Copy"));
                }
            });
        }
    ));
    header.append(&copy_btn);
    outer.append(&header);

    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Automatic)
        .vscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_width(true)
        .propagate_natural_height(true)
        .max_content_width(RICH_CONTENT_MAX_WIDTH)
        .valign(gtk::Align::Start)
        .vexpand(false)
        .build();
    let blocks = {
        let imp = view.imp();
        let mut copy_texts = imp.copy_texts.borrow_mut();
        render::telegram_blocks(
            text,
            &imp.revealed_spoilers.borrow(),
            spoiler_id,
            &mut copy_texts,
        )
    };
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .build();
    content.add_css_class("rich-text-code-body");
    if blocks.len() == 1 {
        if let render::Block::Text { markup, .. } = &blocks[0] {
            let label = view.new_label(markup, &plain);
            label.add_css_class("rich-text-code");
            label.set_direction(gtk::TextDirection::Ltr);
            label.set_wrap(false);
            label.set_xalign(0.0);
            content.append(&label);
        }
    } else {
        for block in blocks {
            match block {
                render::Block::Text { markup, plain, .. } => {
                    let label = view.new_label(&markup, &plain);
                    label.add_css_class("rich-text-code");
                    label.set_direction(gtk::TextDirection::Ltr);
                    label.set_wrap(false);
                    label.set_xalign(0.0);
                    content.append(&label);
                }
                render::Block::RemoteImage { alt, url } => {
                    content.append(&view.build_remote_image(&alt, &url));
                }
                render::Block::TelegramImage {
                    document,
                    width,
                    height,
                } => {
                    content.append(&view.build_telegram_image(document, width, height, session));
                }
            }
        }
    }
    scroller.set_child(Some(&content));
    outer.append(&scroller);
    outer.upcast()
}

fn build_list(
    view: &RichTextView,
    items: &[tdlib::types::PageBlockListItem],
    session: Option<&model::ClientStateSession>,
    source_message: Option<&model::Message>,
    is_rtl: bool,
    spoiler_id: &mut usize,
) -> gtk::Widget {
    let list_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(4)
        .hexpand(true)
        .build();
    list_box.add_css_class("rich-text-list");

    for item in items {
        let row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .hexpand(true)
            .build();
        row.set_direction(if is_rtl {
            gtk::TextDirection::Rtl
        } else {
            gtk::TextDirection::Ltr
        });

        let marker_text = if item.has_checkbox {
            if item.is_checked { "☑" } else { "☐" }.to_owned()
        } else if !item.label.is_empty() {
            item.label.clone()
        } else if item.r#type.is_empty() {
            "•".to_owned()
        } else {
            format_list_marker(item.value, &item.r#type)
        };
        let marker = gtk::Label::new(Some(&marker_text));
        marker.add_css_class("rich-text-list-marker");
        marker.set_valign(gtk::Align::Start);
        marker.set_xalign(0.5);
        row.append(&marker);

        let item_blocks = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(4)
            .hexpand(true)
            .build();
        append_page_blocks(
            view,
            &item_blocks,
            &item.blocks,
            session,
            source_message,
            is_rtl,
            spoiler_id,
        );
        row.append(&item_blocks);

        list_box.append(&row);
    }

    list_box.upcast()
}

fn format_list_marker(value: i32, kind: &str) -> String {
    match kind {
        "a" => format!("{}.", ((b'a' + ((value.max(1) - 1) % 26) as u8) as char)),
        "A" => format!("{}.", ((b'A' + ((value.max(1) - 1) % 26) as u8) as char)),
        "i" => format!("{}.", to_roman(value.max(1)).to_ascii_lowercase()),
        "I" => format!("{}.", to_roman(value.max(1))),
        _ => format!("{}.", value.max(1)),
    }
}

fn to_roman(mut num: i32) -> String {
    const MAP: &[(i32, &str)] = &[
        (1000, "M"),
        (900, "CM"),
        (500, "D"),
        (400, "CD"),
        (100, "C"),
        (90, "XC"),
        (50, "L"),
        (40, "XL"),
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ];
    let mut out = String::new();
    for &(value, symbol) in MAP {
        while num >= value {
            out.push_str(symbol);
            num -= value;
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn build_quote_blocks(
    view: &RichTextView,
    blocks: &[tdlib::enums::PageBlock],
    credit: Option<&tdlib::enums::RichText>,
    expandable: bool,
    session: Option<&model::ClientStateSession>,
    source_message: Option<&model::Message>,
    is_rtl: bool,
    spoiler_id: &mut usize,
) -> gtk::Widget {
    let quote = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(8)
        .hexpand(true)
        .build();
    quote.add_css_class("rich-text-quote");
    quote.set_direction(if is_rtl {
        gtk::TextDirection::Rtl
    } else {
        gtk::TextDirection::Ltr
    });

    let bar = gtk::Separator::new(gtk::Orientation::Vertical);
    bar.add_css_class("rich-text-quote-bar");
    quote.append(&bar);

    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(4)
        .hexpand(true)
        .build();

    if expandable && blocks.len() > 1 {
        if let Some(first) = build_page_block(
            view,
            &blocks[0],
            session,
            source_message,
            is_rtl,
            spoiler_id,
        ) {
            content.append(&first);
        }
        let rest_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(4)
            .build();
        append_page_blocks(
            view,
            &rest_box,
            &blocks[1..],
            session,
            source_message,
            is_rtl,
            spoiler_id,
        );
        let revealer = gtk::Revealer::builder()
            .child(&rest_box)
            .reveal_child(false)
            .build();
        content.append(&revealer);

        let button = gtk::Button::from_icon_name("view-more-symbolic");
        button.add_css_class("flat");
        button.add_css_class("circular");
        button.set_halign(gtk::Align::End);
        button.set_tooltip_text(Some(&gettext("Show full quote")));
        button.connect_clicked(clone!(
            #[weak]
            revealer,
            move |btn| {
                let next = !revealer.reveals_child();
                revealer.set_reveal_child(next);
                btn.set_icon_name(if next {
                    "go-up-symbolic"
                } else {
                    "view-more-symbolic"
                });
                btn.set_tooltip_text(Some(&if next {
                    gettext("Collapse quote")
                } else {
                    gettext("Show full quote")
                }));
            }
        ));
        content.append(&button);
    } else {
        append_page_blocks(
            view,
            &content,
            blocks,
            session,
            source_message,
            is_rtl,
            spoiler_id,
        );
    }

    if let Some(credit) = credit {
        content.append(&rich_text_widget(
            view,
            credit,
            session,
            is_rtl,
            spoiler_id,
            &["caption", "dim-label"],
        ));
    }

    quote.append(&content);
    quote.upcast()
}

#[allow(clippy::too_many_arguments)]
fn build_details(
    view: &RichTextView,
    header: &tdlib::enums::RichText,
    blocks: &[tdlib::enums::PageBlock],
    is_open: bool,
    session: Option<&model::ClientStateSession>,
    source_message: Option<&model::Message>,
    is_rtl: bool,
    spoiler_id: &mut usize,
) -> gtk::Widget {
    let header_widget = rich_text_widget(
        view,
        header,
        session,
        is_rtl,
        spoiler_id,
        &["rich-text-details-header"],
    );
    let body = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(4)
        .margin_top(6)
        .build();
    append_page_blocks(
        view,
        &body,
        blocks,
        session,
        source_message,
        is_rtl,
        spoiler_id,
    );

    let expander = gtk::Expander::builder()
        .label_widget(&header_widget)
        .child(&body)
        .expanded(is_open)
        .build();
    expander.add_css_class("rich-text-details");
    expander.upcast()
}

fn build_table(
    view: &RichTextView,
    data: &tdlib::types::PageBlockTable,
    session: Option<&model::ClientStateSession>,
    is_rtl: bool,
    spoiler_id: &mut usize,
) -> gtk::Widget {
    let outer = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(4)
        .valign(gtk::Align::Start)
        .vexpand(false)
        .hexpand(true)
        .build();

    let col_count = data
        .cells
        .iter()
        .map(|row| {
            row.iter()
                .map(|cell| cell.colspan.max(1) as usize)
                .sum::<usize>()
        })
        .max()
        .unwrap_or(0);
    let max_row_chars = data
        .cells
        .iter()
        .map(|row| {
            row.iter()
                .filter_map(|cell| cell.text.as_ref())
                .map(|t| render::rich_text_plain(t).chars().count())
                .sum::<usize>()
        })
        .max()
        .unwrap_or(0);
    // Avoid wrapping ordinary tables in a horizontal ScrolledWindow: in GTK 4,
    // a wrapping label inside a ScrolledWindow inflates vertical height based on
    // its 1-character minimum width. Only scroll genuinely wide non-compact
    // tables, and disable label wrapping inside the scroller so height stays exact.
    let use_scroller = !data.is_compact && (col_count > 4 || max_row_chars > 64);

    let grid = gtk::Grid::builder()
        .row_homogeneous(false)
        .column_homogeneous(false)
        .hexpand(true)
        .valign(gtk::Align::Start)
        .vexpand(false)
        .build();
    grid.add_css_class("rich-text-table");
    grid.set_overflow(gtk::Overflow::Hidden);
    // Telegram always renders table columns left-to-right even in RTL messages.
    grid.set_direction(gtk::TextDirection::Ltr);
    if data.is_bordered {
        grid.add_css_class("bordered");
    }
    if data.is_striped {
        grid.add_css_class("striped");
    }
    if data.is_compact {
        grid.add_css_class("compact");
    }

    for (row_idx, row) in data.cells.iter().enumerate() {
        let mut col_idx = 0i32;
        for cell in row {
            let colspan = cell.colspan.max(1);
            let rowspan = cell.rowspan.max(1);
            let Some(text) = &cell.text else {
                col_idx += colspan;
                continue;
            };

            let cell_box = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .hexpand(true)
                .vexpand(false)
                .valign(gtk::Align::Fill)
                .build();
            cell_box.set_direction(gtk::TextDirection::Ltr);
            cell_box.add_css_class("rich-text-table-cell");
            if cell.is_header {
                cell_box.add_css_class("header");
            } else if data.is_striped && row_idx % 2 == 1 {
                cell_box.add_css_class("striped-row");
            }

            let (halign, xalign, justify) = match cell.align {
                tdlib::enums::PageBlockHorizontalAlignment::Center => {
                    (gtk::Align::Center, 0.5, gtk::Justification::Center)
                }
                tdlib::enums::PageBlockHorizontalAlignment::Right => {
                    (gtk::Align::End, 1.0, gtk::Justification::Right)
                }
                tdlib::enums::PageBlockHorizontalAlignment::Left => {
                    (gtk::Align::Start, 0.0, gtk::Justification::Left)
                }
            };
            let valign = match cell.valign {
                tdlib::enums::PageBlockVerticalAlignment::Top => gtk::Align::Start,
                tdlib::enums::PageBlockVerticalAlignment::Bottom => gtk::Align::End,
                tdlib::enums::PageBlockVerticalAlignment::Middle => gtk::Align::Center,
            };

            // Pass `is_rtl: false` so cell alignment stays strictly physical
            // while Pango auto-dir still shapes Persian/Arabic text naturally.
            let widget = rich_text_widget(
                view,
                text,
                session,
                false,
                spoiler_id,
                if cell.is_header { &["heading"] } else { &[] },
            );
            widget.set_halign(halign);
            widget.set_valign(valign);
            widget.set_vexpand(true);
            if let Some(label) = widget.downcast_ref::<gtk::Label>() {
                label.set_direction(gtk::TextDirection::Ltr);
                label.set_xalign(xalign);
                label.set_justify(justify);
                label.set_wrap(!use_scroller);
                if !use_scroller {
                    label.set_wrap_mode(pango::WrapMode::WordChar);
                }
            }
            cell_box.append(&widget);

            grid.attach(&cell_box, col_idx, row_idx as i32, colspan, rowspan);
            col_idx += colspan;
        }
    }

    let table_wrap = table_container::TableContainer::new(&grid);
    if use_scroller {
        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Automatic)
            .vscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_width(true)
            .propagate_natural_height(true)
            .max_content_width(RICH_CONTENT_MAX_WIDTH)
            .valign(gtk::Align::Start)
            .vexpand(false)
            .build();
        scroller.set_child(Some(&table_wrap));
        outer.append(&scroller);
    } else {
        outer.append(&table_wrap);
    }

    if let Some(caption) = &data.caption {
        outer.append(&rich_text_widget(
            view,
            caption,
            session,
            is_rtl,
            spoiler_id,
            &["caption", "dim-label"],
        ));
    }

    outer.upcast()
}

fn collage_tile_aspect_ratio(block: &tdlib::enums::PageBlock) -> f64 {
    block_aspect_ratio(block)
        .filter(|r| *r > 0.0)
        .map(|h_over_w| (1.0 / h_over_w).clamp(0.4, 2.5))
        .unwrap_or(1.0)
}

fn is_collage_media_block(block: &tdlib::enums::PageBlock) -> bool {
    matches!(
        block,
        tdlib::enums::PageBlock::Photo(_)
            | tdlib::enums::PageBlock::Video(_)
            | tdlib::enums::PageBlock::Animation(_)
    )
}

#[allow(clippy::too_many_arguments)]
fn build_collage(
    view: &RichTextView,
    blocks: &[tdlib::enums::PageBlock],
    caption: Option<&tdlib::types::PageBlockCaption>,
    session: Option<&model::ClientStateSession>,
    source_message: Option<&model::Message>,
    is_rtl: bool,
    spoiler_id: &mut usize,
) -> gtk::Widget {
    if blocks.len() <= 1 || !blocks.iter().all(is_collage_media_block) {
        return build_grouped_blocks(
            view,
            blocks,
            caption,
            gtk::Orientation::Vertical,
            session,
            source_message,
            is_rtl,
            spoiler_id,
        );
    }

    let mosaic = ui::AlbumMosaic::new();
    mosaic.set_max_width(RICH_CONTENT_MAX_WIDTH);
    mosaic.set_direction(gtk::TextDirection::Ltr);
    mosaic.add_css_class("rich-text-collage");

    for block in blocks {
        let ratio = collage_tile_aspect_ratio(block);
        let tile = build_collage_tile(view, block, session, source_message);
        mosaic.add_widget(&tile, ratio);
    }

    if let Some(caption) = caption {
        let outer = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(4)
            .hexpand(true)
            .build();
        outer.append(&mosaic);
        append_caption(view, &outer, caption, session, is_rtl, spoiler_id);
        outer.upcast()
    } else {
        mosaic.upcast()
    }
}

fn build_collage_tile(
    view: &RichTextView,
    block: &tdlib::enums::PageBlock,
    session: Option<&model::ClientStateSession>,
    source_message: Option<&model::Message>,
) -> gtk::Widget {
    let overlay = gtk::Overlay::new();
    overlay.add_css_class("rich-text-collage-tile");
    overlay.set_overflow(gtk::Overflow::Hidden);

    let preview = ui::MediaPreview::default();
    preview.set_content_fit(gtk::ContentFit::Cover);
    preview.set_hexpand(true);
    preview.set_vexpand(true);
    overlay.set_child(Some(&preview));

    let (file, kind, link_url, badge_text) = match block {
        tdlib::enums::PageBlock::Photo(data) => {
            if let Some(photo) = &data.photo {
                preview.show_minithumbnail(photo.minithumbnail.clone());
                let file = photo.sizes.last().map(|s| &s.photo);
                if let Some(f) = file {
                    preview.set_source_file(f);
                }
                (
                    file,
                    model::AutoDownloadKind::Photo,
                    (!data.url.is_empty()).then_some(data.url.clone()),
                    None,
                )
            } else {
                (None, model::AutoDownloadKind::Photo, None, None)
            }
        }
        tdlib::enums::PageBlock::Video(data) => {
            if let Some(video) = &data.video {
                if let Some(session) = session {
                    preview.show_thumbnail(
                        video.thumbnail.clone(),
                        video.minithumbnail.clone(),
                        session,
                    );
                } else {
                    preview.show_minithumbnail(video.minithumbnail.clone());
                }
                preview.set_source_file(&video.video);
                let badge =
                    (video.duration > 0).then(|| utils::human_friendly_duration(video.duration));
                (
                    Some(&video.video),
                    model::AutoDownloadKind::Video,
                    None,
                    badge,
                )
            } else {
                (None, model::AutoDownloadKind::Video, None, None)
            }
        }
        tdlib::enums::PageBlock::Animation(data) => {
            if let Some(anim) = &data.animation {
                if let Some(session) = session {
                    preview.show_thumbnail(
                        anim.thumbnail.clone(),
                        anim.minithumbnail.clone(),
                        session,
                    );
                } else {
                    preview.show_minithumbnail(anim.minithumbnail.clone());
                }
                preview.set_source_file(&anim.animation);
                (
                    Some(&anim.animation),
                    model::AutoDownloadKind::Animation,
                    None,
                    Some("GIF".to_owned()),
                )
            } else {
                (None, model::AutoDownloadKind::Animation, None, None)
            }
        }
        _ => (None, model::AutoDownloadKind::Photo, None, None),
    };

    if let Some(badge_text) = badge_text {
        let badge = gtk::Label::new(Some(&badge_text));
        badge.add_css_class("osd-indicator");
        badge.add_css_class("caption");
        badge.set_halign(gtk::Align::Start);
        badge.set_valign(gtk::Align::Start);
        badge.set_margin_top(6);
        badge.set_margin_start(6);
        overlay.add_overlay(&badge);
    }

    if let Some(file) = file {
        let transfer_button = ui::FileTransferButton::default();
        let is_photo = kind == model::AutoDownloadKind::Photo;
        transfer_button.set_hide_when_ready(is_photo);
        if !is_photo {
            transfer_button.set_ready_action("media-playback-start-symbolic", &gettext("Open"));
        }
        attach_transfer_button(&transfer_button, file, kind, session, source_message);
        transfer_button.connect_transfer_changed(clone!(
            #[weak]
            preview,
            move |btn| {
                if let Some(path) = btn.ready_path() {
                    preview.set_downloaded(true);
                    if is_photo {
                        preview.load_file(path, false);
                    }
                } else {
                    preview.set_downloaded(false);
                }
            }
        ));
        if let Some(path) = transfer_button.ready_path() {
            preview.set_downloaded(true);
            if is_photo {
                preview.load_file(path, false);
            }
        } else if file.local.is_downloading_completed && Path::new(&file.local.path).exists() {
            preview.set_downloaded(true);
            if is_photo {
                preview.load_file(file.local.path.clone(), false);
            }
        } else {
            preview.set_downloaded(false);
        }

        if !is_photo {
            transfer_button.connect_ready_activated(clone!(
                #[weak]
                view,
                move |btn| {
                    if let Some(path) = btn.ready_path() {
                        let window = view.root().and_downcast::<gtk::Window>();
                        gtk::FileLauncher::new(Some(&gio::File::for_path(&path))).launch(
                            window.as_ref(),
                            gio::Cancellable::NONE,
                            |_| {},
                        );
                    }
                }
            ));
        }
        overlay.add_overlay(&transfer_button);

        let click = gtk::GestureClick::new();
        click.connect_released(clone!(
            #[weak]
            view,
            #[weak]
            transfer_button,
            move |_, _, _, _| {
                if let Some(url) = &link_url {
                    ui::links::open_link(&view, url);
                } else if let Some(path) = transfer_button.ready_path() {
                    let window = view.root().and_downcast::<gtk::Window>();
                    gtk::FileLauncher::new(Some(&gio::File::for_path(&path))).launch(
                        window.as_ref(),
                        gio::Cancellable::NONE,
                        |_| {},
                    );
                }
            }
        ));
        preview.add_controller(click);
    }

    overlay.upcast()
}

fn block_aspect_ratio(block: &tdlib::enums::PageBlock) -> Option<f64> {
    let (w, h) = match block {
        tdlib::enums::PageBlock::Photo(d) => d
            .photo
            .as_ref()
            .and_then(|p| p.sizes.last())
            .map(|s| (s.width, s.height))?,
        tdlib::enums::PageBlock::Video(d) => d.video.as_ref().map(|v| (v.width, v.height))?,
        tdlib::enums::PageBlock::Animation(d) => {
            d.animation.as_ref().map(|a| (a.width, a.height))?
        }
        _ => return None,
    };
    (w > 0 && h > 0).then(|| h as f64 / w as f64)
}

fn compute_slideshow_height(blocks: &[tdlib::enums::PageBlock]) -> i32 {
    let mut sum = 0.0;
    let mut count = 0usize;
    for block in blocks {
        if let Some(ratio) = block_aspect_ratio(block) {
            sum += ratio;
            count += 1;
        }
    }
    let avg_ratio = if count > 0 {
        sum / count as f64
    } else {
        9.0 / 16.0
    };
    (SLIDESHOW_REF_WIDTH * avg_ratio)
        .round()
        .clamp(SLIDESHOW_MIN_HEIGHT as f64, SLIDESHOW_MAX_HEIGHT as f64) as i32
}

#[allow(clippy::too_many_arguments)]
fn build_slideshow(
    view: &RichTextView,
    blocks: &[tdlib::enums::PageBlock],
    caption: Option<&tdlib::types::PageBlockCaption>,
    session: Option<&model::ClientStateSession>,
    source_message: Option<&model::Message>,
    is_rtl: bool,
    spoiler_id: &mut usize,
) -> gtk::Widget {
    let outer = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(4)
        .hexpand(true)
        .build();

    if blocks.is_empty() {
        return outer.upcast();
    }

    let slider_height = compute_slideshow_height(blocks);
    let overlay = gtk::Overlay::new();
    overlay.add_css_class("rich-text-slideshow");
    overlay.set_overflow(gtk::Overflow::Hidden);
    overlay.set_height_request(slider_height);
    overlay.set_direction(gtk::TextDirection::Ltr);

    let carousel = adw::Carousel::builder()
        .hexpand(true)
        .vexpand(true)
        .allow_scroll_wheel(true)
        .allow_mouse_drag(true)
        .build();

    let mut slide_count = 0u32;
    for block in blocks {
        let slide_widget = match block {
            tdlib::enums::PageBlock::Photo(data) => build_photo_block(
                view,
                data.photo.as_ref(),
                data.caption.as_ref(),
                (!data.url.is_empty()).then_some(data.url.as_str()),
                data.has_spoiler,
                session,
                source_message,
                is_rtl,
                spoiler_id,
                Some(slider_height),
            ),
            other => {
                match build_page_block(view, other, session, source_message, is_rtl, spoiler_id) {
                    Some(w) => w,
                    None => continue,
                }
            }
        };
        let slide = adw::Bin::builder()
            .hexpand(true)
            .vexpand(true)
            .height_request(slider_height)
            .child(&slide_widget)
            .build();
        slide.add_css_class("rich-text-slide");
        carousel.append(&slide);
        slide_count += 1;
    }

    overlay.set_child(Some(&carousel));

    if slide_count > 1 {
        let prev_btn = gtk::Button::from_icon_name("go-previous-symbolic");
        prev_btn.add_css_class("osd");
        prev_btn.add_css_class("circular");
        prev_btn.add_css_class("rich-text-slide-nav");
        prev_btn.set_halign(gtk::Align::Start);
        prev_btn.set_valign(gtk::Align::Center);
        prev_btn.set_margin_start(8);
        prev_btn.set_visible(false);

        let next_btn = gtk::Button::from_icon_name("go-next-symbolic");
        next_btn.add_css_class("osd");
        next_btn.add_css_class("circular");
        next_btn.add_css_class("rich-text-slide-nav");
        next_btn.set_halign(gtk::Align::End);
        next_btn.set_valign(gtk::Align::Center);
        next_btn.set_margin_end(8);

        let last_index = (slide_count - 1) as f64;
        carousel.connect_position_notify(clone!(
            #[weak]
            prev_btn,
            #[weak]
            next_btn,
            move |c| {
                let pos = c.position();
                prev_btn.set_visible(pos > 0.05);
                next_btn.set_visible(pos < last_index - 0.05);
            }
        ));

        prev_btn.connect_clicked(clone!(
            #[weak]
            carousel,
            move |_| {
                let target = (carousel.position().round() as i32 - 1).max(0) as u32;
                carousel.scroll_to(&carousel.nth_page(target), true);
            }
        ));
        next_btn.connect_clicked(clone!(
            #[weak]
            carousel,
            move |_| {
                let target =
                    (carousel.position().round() as i32 + 1).min(slide_count as i32 - 1) as u32;
                carousel.scroll_to(&carousel.nth_page(target), true);
            }
        ));

        overlay.add_overlay(&prev_btn);
        overlay.add_overlay(&next_btn);
    }

    outer.append(&overlay);

    if slide_count > 1 {
        let dots = adw::CarouselIndicatorDots::builder()
            .carousel(&carousel)
            .halign(gtk::Align::Center)
            .build();
        outer.append(&dots);
    }

    if let Some(caption) = caption {
        append_caption(view, &outer, caption, session, is_rtl, spoiler_id);
    }

    outer.upcast()
}

fn attach_transfer_button(
    button: &ui::FileTransferButton,
    file: &tdlib::types::File,
    kind: model::AutoDownloadKind,
    session: Option<&model::ClientStateSession>,
    source_message: Option<&model::Message>,
) {
    if let Some(msg) = source_message {
        button.set_file_with_kind(msg, file, kind);
    } else if let Some(session) = session {
        button.set_transfer(Some(session.file_transfer(file)));
    }
}

#[allow(clippy::too_many_arguments)]
fn build_photo_block(
    view: &RichTextView,
    photo: Option<&tdlib::types::Photo>,
    caption: Option<&tdlib::types::PageBlockCaption>,
    url: Option<&str>,
    has_spoiler: bool,
    session: Option<&model::ClientStateSession>,
    source_message: Option<&model::Message>,
    is_rtl: bool,
    spoiler_id: &mut usize,
    fixed_height: Option<i32>,
) -> gtk::Widget {
    let outer = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(4)
        .hexpand(true)
        .vexpand(fixed_height.is_some())
        .build();

    if let Some(photo) = photo {
        let largest = photo.sizes.last();
        let overlay = gtk::Overlay::new();
        overlay.add_css_class("rich-text-image");
        overlay.set_overflow(gtk::Overflow::Hidden);
        if let Some(h) = fixed_height {
            overlay.set_height_request(h);
            overlay.set_vexpand(true);
        } else {
            overlay.set_height_request(220);
        }

        let preview = ui::MediaPreview::default();
        preview.set_content_fit(gtk::ContentFit::Contain);
        preview.set_hexpand(true);
        preview.set_vexpand(true);
        preview.show_minithumbnail(photo.minithumbnail.clone());
        if let Some(size) = largest {
            preview.set_source_file(&size.photo);
        }
        overlay.set_child(Some(&preview));

        if let Some(size) = largest {
            let file = &size.photo;
            let transfer_button = ui::FileTransferButton::default();
            transfer_button.set_hide_when_ready(true);
            attach_transfer_button(
                &transfer_button,
                file,
                model::AutoDownloadKind::Photo,
                session,
                source_message,
            );
            transfer_button.connect_transfer_changed(clone!(
                #[weak]
                preview,
                move |btn| {
                    if let Some(path) = btn.ready_path() {
                        preview.set_downloaded(true);
                        preview.load_file(path, false);
                    } else {
                        preview.set_downloaded(false);
                    }
                }
            ));
            if let Some(path) = transfer_button.ready_path() {
                preview.set_downloaded(true);
                preview.load_file(path, false);
            } else if file.local.is_downloading_completed && Path::new(&file.local.path).exists() {
                preview.set_downloaded(true);
                preview.load_file(file.local.path.clone(), false);
            } else {
                preview.set_downloaded(false);
            }
            overlay.add_overlay(&transfer_button);

            let click = gtk::GestureClick::new();
            let link_url = url.map(str::to_owned);
            click.connect_released(clone!(
                #[weak]
                view,
                #[weak]
                transfer_button,
                move |_, _, _, _| {
                    if let Some(url) = &link_url {
                        ui::links::open_link(&view, url);
                    } else if let Some(path) = transfer_button.ready_path() {
                        let window = view.root().and_downcast::<gtk::Window>();
                        gtk::FileLauncher::new(Some(&gio::File::for_path(&path))).launch(
                            window.as_ref(),
                            gio::Cancellable::NONE,
                            |_| {},
                        );
                    }
                }
            ));
            preview.add_controller(click);
        }

        if has_spoiler {
            overlay.set_tooltip_text(Some(&gettext("Spoiler")));
        }

        outer.append(&overlay);
    }

    if let Some(caption) = caption {
        append_caption(view, &outer, caption, session, is_rtl, spoiler_id);
    }

    outer.upcast()
}

#[allow(clippy::too_many_arguments)]
fn build_animation_card(
    view: &RichTextView,
    animation: Option<&tdlib::types::Animation>,
    caption: Option<&tdlib::types::PageBlockCaption>,
    session: Option<&model::ClientStateSession>,
    source_message: Option<&model::Message>,
    is_rtl: bool,
    spoiler_id: &mut usize,
) -> gtk::Widget {
    let title = gettext("GIF");
    let mini = animation.and_then(|a| a.minithumbnail.clone());
    let thumb = animation.and_then(|a| a.thumbnail.clone());
    let file = animation.map(|a| &a.animation);
    build_media_card(
        view,
        &title,
        mini,
        thumb,
        file,
        model::AutoDownloadKind::Animation,
        caption,
        session,
        source_message,
        is_rtl,
        spoiler_id,
    )
}

#[allow(clippy::too_many_arguments)]
fn build_video_card(
    view: &RichTextView,
    video: Option<&tdlib::types::Video>,
    caption: Option<&tdlib::types::PageBlockCaption>,
    session: Option<&model::ClientStateSession>,
    source_message: Option<&model::Message>,
    is_rtl: bool,
    spoiler_id: &mut usize,
) -> gtk::Widget {
    let title = match video {
        Some(v) if !v.file_name.is_empty() => v.file_name.clone(),
        Some(v) if v.duration > 0 => format!(
            "{} ({})",
            gettext("Video"),
            utils::human_friendly_duration(v.duration)
        ),
        _ => gettext("Video"),
    };
    let mini = video.and_then(|v| v.minithumbnail.clone());
    let thumb = video.and_then(|v| v.thumbnail.clone());
    let file = video.map(|v| &v.video);
    build_media_card(
        view,
        &title,
        mini,
        thumb,
        file,
        model::AutoDownloadKind::Video,
        caption,
        session,
        source_message,
        is_rtl,
        spoiler_id,
    )
}

#[allow(clippy::too_many_arguments)]
fn build_media_card(
    view: &RichTextView,
    title: &str,
    minithumbnail: Option<tdlib::types::Minithumbnail>,
    thumbnail: Option<tdlib::types::Thumbnail>,
    file: Option<&tdlib::types::File>,
    kind: model::AutoDownloadKind,
    caption: Option<&tdlib::types::PageBlockCaption>,
    session: Option<&model::ClientStateSession>,
    source_message: Option<&model::Message>,
    is_rtl: bool,
    spoiler_id: &mut usize,
) -> gtk::Widget {
    let outer = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(4)
        .build();
    outer.add_css_class("rich-text-card");

    let header = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(8)
        .build();
    let preview = ui::MediaPreview::default();
    preview.set_size_request(44, 44);
    preview.set_downloaded(true);
    preview.add_css_class("rich-text-thumb");
    if let Some(session) = session {
        preview.show_thumbnail(thumbnail, minithumbnail, session);
    } else {
        preview.show_minithumbnail(minithumbnail);
    }
    header.append(&preview);

    let label = gtk::Label::builder()
        .label(title)
        .xalign(0.0)
        .ellipsize(pango::EllipsizeMode::End)
        .hexpand(true)
        .build();
    label.add_css_class("caption-heading");
    header.append(&label);

    if let Some(file) = file {
        let transfer_button = ui::FileTransferButton::default();
        transfer_button.set_ready_action("media-playback-start-symbolic", &gettext("Open"));
        attach_transfer_button(&transfer_button, file, kind, session, source_message);
        transfer_button.connect_ready_activated(clone!(
            #[weak]
            view,
            move |btn| {
                if let Some(path) = btn.ready_path() {
                    let window = view.root().and_downcast::<gtk::Window>();
                    gtk::FileLauncher::new(Some(&gio::File::for_path(&path))).launch(
                        window.as_ref(),
                        gio::Cancellable::NONE,
                        |_| {},
                    );
                }
            }
        ));
        header.append(&transfer_button);
    }
    outer.append(&header);

    if let Some(caption) = caption {
        append_caption(view, &outer, caption, session, is_rtl, spoiler_id);
    }
    outer.upcast()
}

#[allow(clippy::too_many_arguments)]
fn build_file_card(
    view: &RichTextView,
    icon_name: &str,
    title: &str,
    file: &tdlib::types::File,
    kind: model::AutoDownloadKind,
    caption: Option<&tdlib::types::PageBlockCaption>,
    session: Option<&model::ClientStateSession>,
    source_message: Option<&model::Message>,
    is_rtl: bool,
    spoiler_id: &mut usize,
) -> gtk::Widget {
    let outer = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(4)
        .build();
    outer.add_css_class("rich-text-card");

    let row = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(8)
        .build();
    let transfer_button = ui::FileTransferButton::default();
    transfer_button.set_ready_action(icon_name, &gettext("Open"));
    attach_transfer_button(&transfer_button, file, kind, session, source_message);
    transfer_button.connect_ready_activated(clone!(
        #[weak]
        view,
        move |btn| {
            if let Some(path) = btn.ready_path() {
                let window = view.root().and_downcast::<gtk::Window>();
                gtk::FileLauncher::new(Some(&gio::File::for_path(&path))).launch(
                    window.as_ref(),
                    gio::Cancellable::NONE,
                    |_| {},
                );
            }
        }
    ));
    row.append(&transfer_button);

    let label = gtk::Label::builder()
        .label(title)
        .xalign(0.0)
        .ellipsize(pango::EllipsizeMode::End)
        .hexpand(true)
        .build();
    row.append(&label);
    outer.append(&row);

    if let Some(caption) = caption {
        append_caption(view, &outer, caption, session, is_rtl, spoiler_id);
    }
    outer.upcast()
}

#[allow(clippy::too_many_arguments)]
fn build_grouped_blocks(
    view: &RichTextView,
    blocks: &[tdlib::enums::PageBlock],
    caption: Option<&tdlib::types::PageBlockCaption>,
    orientation: gtk::Orientation,
    session: Option<&model::ClientStateSession>,
    source_message: Option<&model::Message>,
    is_rtl: bool,
    spoiler_id: &mut usize,
) -> gtk::Widget {
    let container = gtk::Box::builder()
        .orientation(orientation)
        .spacing(6)
        .build();
    append_page_blocks(
        view,
        &container,
        blocks,
        session,
        source_message,
        is_rtl,
        spoiler_id,
    );
    if let Some(caption) = caption {
        let outer = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(4)
            .build();
        outer.append(&container);
        append_caption(view, &outer, caption, session, is_rtl, spoiler_id);
        outer.upcast()
    } else {
        container.upcast()
    }
}

fn append_caption(
    view: &RichTextView,
    container: &gtk::Box,
    caption: &tdlib::types::PageBlockCaption,
    session: Option<&model::ClientStateSession>,
    is_rtl: bool,
    spoiler_id: &mut usize,
) {
    let text = render::rich_text_plain(&caption.text);
    if !text.is_empty() {
        container.append(&rich_text_widget(
            view,
            &caption.text,
            session,
            is_rtl,
            spoiler_id,
            &["caption", "dim-label"],
        ));
    }
    if let Some(credit) = &caption.credit {
        let credit_plain = render::rich_text_plain(credit);
        if !credit_plain.is_empty() {
            container.append(&rich_text_widget(
                view,
                credit,
                session,
                is_rtl,
                spoiler_id,
                &["caption", "dim-label"],
            ));
        }
    }
}

fn build_button_row(
    view: &RichTextView,
    buttons: &[tdlib::types::InlineButton],
    align: Option<&tdlib::enums::PageBlockHorizontalAlignment>,
) -> gtk::Widget {
    let row = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(6)
        .homogeneous(align.is_none())
        .build();
    if let Some(align) = align {
        row.set_halign(match align {
            tdlib::enums::PageBlockHorizontalAlignment::Left => gtk::Align::Start,
            tdlib::enums::PageBlockHorizontalAlignment::Center => gtk::Align::Center,
            tdlib::enums::PageBlockHorizontalAlignment::Right => gtk::Align::End,
        });
    }

    for button in buttons {
        let label = render::rich_text_plain(&button.text);
        let btn = make_inline_badge_button(view, &label, &button.style, &button.r#type);
        btn.add_css_class("rich-text-inline-button");
        row.append(&btn);
    }

    row.upcast()
}

pub(crate) fn page_block_preview(blocks: &[tdlib::enums::PageBlock]) -> String {
    for block in blocks {
        use tdlib::enums::PageBlock::*;
        let text = match block {
            Title(d) => render::rich_text_plain(&d.title),
            Subtitle(d) => render::rich_text_plain(&d.subtitle),
            Header(d) => render::rich_text_plain(&d.header),
            Subheader(d) => render::rich_text_plain(&d.subheader),
            SectionHeading(d) => render::rich_text_plain(&d.text),
            Kicker(d) => render::rich_text_plain(&d.kicker),
            Paragraph(d) => render::rich_text_plain(&d.text),
            Preformatted(d) => render::rich_text_plain(&d.text),
            Footer(d) => render::rich_text_plain(&d.footer),
            Thinking(d) => render::rich_text_plain(&d.text),
            MathematicalExpression(d) => d.expression.clone(),
            PullQuote(d) => render::rich_text_plain(&d.text),
            BlockQuote(d) => page_block_preview(&d.blocks),
            ExpandableBlockQuote(d) => page_block_preview(&d.blocks),
            Details(d) => {
                let header = render::rich_text_plain(&d.header);
                if header.is_empty() {
                    page_block_preview(&d.blocks)
                } else {
                    header
                }
            }
            List(d) => d
                .items
                .iter()
                .map(|item| page_block_preview(&item.blocks))
                .find(|s| !s.is_empty())
                .unwrap_or_default(),
            Table(d) => d
                .caption
                .as_ref()
                .map(render::rich_text_plain)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| gettext("Table")),
            Photo(d) => d
                .caption
                .as_ref()
                .map(|c| render::rich_text_plain(&c.text))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| gettext("Photo")),
            Video(d) => d
                .caption
                .as_ref()
                .map(|c| render::rich_text_plain(&c.text))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| gettext("Video")),
            Animation(d) => d
                .caption
                .as_ref()
                .map(|c| render::rich_text_plain(&c.text))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| gettext("GIF")),
            Audio(d) => d
                .caption
                .as_ref()
                .map(|c| render::rich_text_plain(&c.text))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| gettext("Audio")),
            VoiceNote(d) => d
                .caption
                .as_ref()
                .map(|c| render::rich_text_plain(&c.text))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| gettext("Voice message")),
            Document(d) => d
                .caption
                .as_ref()
                .map(|c| render::rich_text_plain(&c.text))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| {
                    if d.document.file_name.is_empty() {
                        gettext("Document")
                    } else {
                        d.document.file_name.clone()
                    }
                }),
            Cover(d) => page_block_preview(std::slice::from_ref(&d.cover)),
            Collage(d) => page_block_preview(&d.blocks),
            Slideshow(d) => page_block_preview(&d.blocks),
            EmbeddedPost(d) => page_block_preview(&d.blocks),
            RelatedArticles(d) => render::rich_text_plain(&d.header),
            ChatLink(d) => d.title.clone(),
            Map(_) => gettext("Location"),
            ButtonRow(d) => d
                .buttons
                .first()
                .map(|b| render::rich_text_plain(&b.text))
                .unwrap_or_default(),
            AuthorDate(d) => render::rich_text_plain(&d.author),
            Embedded(_) | Divider | Anchor(_) | Unsupported => String::new(),
        };
        let trimmed = text.trim();
        if !trimmed.is_empty() {
            return trimmed.to_owned();
        }
    }
    gettext("Rich message")
}

mod table_container {
    use gtk::glib;
    use gtk::prelude::*;
    use gtk::subclass::prelude::*;

    mod imp {
        use super::*;

        #[derive(Debug, Default)]
        pub(crate) struct TableContainer;

        #[glib::object_subclass]
        impl ObjectSubclass for TableContainer {
            const NAME: &'static str = "PaplRichTableContainer";
            type Type = super::TableContainer;
            // Subclass `gtk::Widget` directly (not `adw::Bin`) so GTK 4 does
            // not bypass `WidgetImpl::measure` with `AdwBin`'s `GtkBinLayout`.
            type ParentType = gtk::Widget;
        }

        impl ObjectImpl for TableContainer {
            fn dispose(&self) {
                while let Some(child) = self.obj().first_child() {
                    child.unparent();
                }
            }
        }

        impl WidgetImpl for TableContainer {
            fn request_mode(&self) -> gtk::SizeRequestMode {
                gtk::SizeRequestMode::HeightForWidth
            }

            fn measure(
                &self,
                orientation: gtk::Orientation,
                for_size: i32,
            ) -> (i32, i32, i32, i32) {
                let Some(child) = self.obj().first_child() else {
                    return (0, 0, -1, -1);
                };
                // GTK 4's GtkGridLayout allocates columns at their 1-character
                // minimum width when measured vertically with `for_size == -1`,
                // inflating minimum height above the real height at normal
                // widths and causing horizontal GtkBox ancestors (like
                // PaplMessageRow) to leave empty space at the bottom of the row.
                if orientation == gtk::Orientation::Vertical && for_size < 0 {
                    let (_, nat_width, _, _) = child.measure(gtk::Orientation::Horizontal, -1);
                    return child.measure(gtk::Orientation::Vertical, nat_width.max(1));
                }
                child.measure(orientation, for_size)
            }

            fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
                if let Some(child) = self.obj().first_child() {
                    child.allocate(width, height, baseline, None);
                }
            }
        }
    }

    glib::wrapper! {
        pub(crate) struct TableContainer(ObjectSubclass<imp::TableContainer>)
            @extends gtk::Widget,
            @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
    }

    impl TableContainer {
        pub(super) fn new(child: &impl IsA<gtk::Widget>) -> Self {
            let obj: Self = glib::Object::new();
            obj.set_hexpand(true);
            obj.set_vexpand(false);
            obj.set_valign(gtk::Align::Start);
            child.set_parent(&obj);
            obj
        }
    }
}
