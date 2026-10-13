mod math;
mod render;

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::path::Path;
use std::time::Duration;

use adw::prelude::*;
use gettextrs::gettext;
use glib::clone;
use gtk::CompositeTemplate;
use gtk::gdk;
use gtk::gio;
use gtk::glib;
use gtk::pango;
use gtk::prelude::*;
use gtk::subclass::prelude::*;

use crate::i18n::{gettext_f, ngettext_f};
use crate::model;
use crate::ui;
use crate::utils;

use self::render::{Block, TextBlockKind};

const OBJECT_REPLACEMENT_CHARACTER: char = '\u{FFFC}';
const TRAILING_SPACING: i32 = 6;
const MAX_REMOTE_IMAGE_BYTES: usize = 12 * 1024 * 1024;
const TELEGRAM_URL_PREFIXES: [&str; 8] = [
    "https://t.me/",
    "http://t.me/",
    "https://t.dog/",
    "http://t.dog/",
    "https://telegram.me/",
    "http://telegram.me/",
    "https://telegram.dog/",
    "http://telegram.dog/",
];

#[derive(Clone, Debug)]
enum Content {
    Formatted(tdlib::types::FormattedText),
    Telegram {
        text: tdlib::enums::RichText,
        session: glib::WeakRef<model::ClientStateSession>,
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
        pub(super) trailing_space: Cell<Option<(i32, i32)>>,
        pub(super) trailing_label: RefCell<Option<(glib::WeakRef<gtk::Label>, String)>>,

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

    pub(crate) fn plain_text(&self) -> String {
        match self.imp().content.borrow().as_ref() {
            Some(Content::Formatted(text)) => text.text.clone(),
            Some(Content::Telegram { text, .. }) => render::telegram_blocks(text)
                .into_iter()
                .filter_map(|block| match block {
                    Block::Text { plain, .. } => Some(plain),
                    _ => None,
                })
                .collect(),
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
        self.imp().content.replace(Some(content));
        self.imp().revealed_spoilers.borrow_mut().clear();
        self.imp().expanded_quotes.borrow_mut().clear();
        self.rebuild();
    }

    fn rebuild(&self) {
        let imp = self.imp();
        while let Some(child) = imp.blocks.first_child() {
            imp.blocks.remove(&child);
        }
        imp.trailing_label.borrow_mut().take();

        let Some(content) = imp.content.borrow().clone() else {
            return;
        };
        let (blocks, image_session) = match content {
            Content::Formatted(text) => (
                render::formatted_blocks(&text, &imp.revealed_spoilers.borrow()),
                None,
            ),
            Content::Telegram { text, session } => {
                (render::telegram_blocks(&text), session.upgrade())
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

    fn new_label(&self, markup: &str, plain: &str) -> gtk::Label {
        let label = gtk::Label::builder()
            .use_markup(true)
            .wrap(true)
            .wrap_mode(pango::WrapMode::WordChar)
            .selectable(true)
            .xalign(if is_rtl(plain) { 1.0 } else { 0.0 })
            .yalign(0.0)
            .build();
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

    fn build_remote_image(&self, alt: &str, url: &str) -> gtk::Widget {
        let overlay = gtk::Overlay::new();
        overlay.add_css_class("rich-text-image");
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
            move |_, _, _, _| obj.open_external_uri(&url)
        ));
        picture.add_controller(click);

        overlay.upcast()
    }

    fn build_telegram_image(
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

        if uri.starts_with("paper-plane-media-timestamp:") {
            // The renderer deliberately doesn't own a media pipeline. A future
            // message-content action can consume this without changing parsing.
            return glib::Propagation::Stop;
        }

        if is_telegram_uri(uri) {
            self.open_telegram_uri(uri.to_owned());
        } else {
            self.open_external_uri(uri);
        }
        glib::Propagation::Stop
    }

    fn open_telegram_uri(&self, uri: String) {
        let Some(session_view) = self
            .ancestor(ui::Session::static_type())
            .and_downcast::<ui::Session>()
        else {
            self.open_external_uri(&uri);
            return;
        };
        let Some(session) = session_view.model() else {
            return;
        };
        let client_id = session.client_().id();

        utils::spawn(clone!(
            #[weak(rename_to = obj)]
            self,
            async move {
                if let Some(user_id) = telegram_user_id(&uri) {
                    let _ = obj.activate_action("session.show-chat", Some(&user_id.to_variant()));
                    return;
                }

                let invite_link =
                    match tdlib::functions::get_internal_link_type(uri.clone(), client_id).await {
                        Ok(tdlib::enums::InternalLinkType::ChatInvite(info)) => {
                            Some(info.invite_link)
                        }
                        _ => chat_invite_link_from_uri(&uri),
                    };
                if let Some(invite_link) = invite_link {
                    obj.open_chat_invite(&session, invite_link, uri.clone(), client_id)
                        .await;
                    return;
                }

                let target = public_telegram_target(&uri);
                if looks_like_message_link(&uri) {
                    if let Ok(tdlib::enums::MessageLinkInfo::MessageLinkInfo(info)) =
                        tdlib::functions::get_message_link_info(uri.clone(), client_id).await
                    {
                        if info.chat_id != 0 {
                            // Reuse the existing show-message action even if the
                            // queued chat update is unusually late; it already
                            // knows how to fetch a missing chat.
                            let chat_is_known = wait_for_chat(&session, info.chat_id).await;
                            if let Some(message) = info.message {
                                let _ = obj.activate_action(
                                    "session.show-message",
                                    Some(&(info.chat_id, message.id).to_variant()),
                                );
                            } else if chat_is_known {
                                let _ = obj.activate_action(
                                    "session.show-chat",
                                    Some(&info.chat_id.to_variant()),
                                );
                            } else {
                                obj.open_external_uri(&uri);
                            }
                            return;
                        }
                    }
                }

                if let Some((username, message_id)) = target {
                    if let Ok(tdlib::enums::Chat::Chat(chat)) =
                        tdlib::functions::search_public_chat(username, client_id).await
                    {
                        let chat_is_known = wait_for_chat(&session, chat.id).await;
                        if let Some(message_id) = message_id {
                            let _ = obj.activate_action(
                                "session.show-message",
                                Some(&(chat.id, message_id).to_variant()),
                            );
                        } else if chat_is_known {
                            let _ = obj
                                .activate_action("session.show-chat", Some(&chat.id.to_variant()));
                        } else {
                            obj.open_external_uri(&uri);
                        }
                        return;
                    }
                }

                obj.open_external_uri(&uri);
            }
        ));
    }

    async fn open_chat_invite(
        &self,
        session: &model::ClientStateSession,
        invite_link: String,
        original_uri: String,
        client_id: i32,
    ) {
        let info =
            match tdlib::functions::check_chat_invite_link(invite_link.clone(), client_id).await {
                Ok(tdlib::enums::ChatInviteLinkInfo::ChatInviteLinkInfo(info)) => info,
                Err(error) => {
                    utils::show_toast(
                        self,
                        gettext_f(
                            "Failed to check invite link: {error}",
                            &[("error", &error.message)],
                        ),
                    );
                    return;
                }
            };

        if info.chat_id != 0 {
            self.show_invited_chat(session, info.chat_id, client_id)
                .await;
            return;
        }

        if info.subscription_info.is_some() {
            utils::show_toast(
                self,
                gettext("Paid subscription invite links are not supported."),
            );
            return;
        }

        let Some(parent) = self.root().and_downcast::<gtk::Window>() else {
            self.open_external_uri(&original_uri);
            return;
        };

        let member_count = ngettext_f(
            "{num} member",
            "{num} members",
            info.member_count.max(0) as u32,
            &[("num", &info.member_count.to_string())],
        );
        let body = if info.description.is_empty() {
            member_count
        } else {
            format!("{}\n\n{member_count}", info.description)
        };
        let heading = if info.title.is_empty() {
            gettext("Join chat?")
        } else {
            info.title
        };
        let dialog = adw::MessageDialog::new(Some(&parent), Some(&heading), Some(&body));
        dialog.add_responses(&[("cancel", &gettext("_Cancel")), ("join", &gettext("_Join"))]);
        dialog.set_default_response(Some("cancel"));
        dialog.set_close_response("cancel");
        dialog.set_response_appearance("join", adw::ResponseAppearance::Suggested);

        if dialog.choose_future().await != "join" {
            return;
        }

        match tdlib::functions::join_chat_by_invite_link(invite_link, client_id).await {
            Ok(tdlib::enums::Chat::Chat(chat)) => {
                self.show_invited_chat(session, chat.id, client_id).await;
            }
            Err(error) if error.message == "INVITE_REQUEST_SENT" => {
                utils::show_toast(self, gettext("Join request sent."));
            }
            Err(error) => {
                utils::show_toast(
                    self,
                    gettext_f("Failed to join chat: {error}", &[("error", &error.message)]),
                );
            }
        }
    }

    async fn show_invited_chat(
        &self,
        session: &model::ClientStateSession,
        chat_id: i64,
        client_id: i32,
    ) {
        if session.try_chat(chat_id).is_none() {
            if let Err(error) = tdlib::functions::get_chat(chat_id, client_id).await {
                log::warn!("Failed to fetch invited chat {chat_id}: {error:?}");
                utils::show_toast(
                    self,
                    gettext_f("Failed to open chat: {error}", &[("error", &error.message)]),
                );
                return;
            }

            if !wait_for_chat(session, chat_id).await {
                log::warn!("Invited chat {chat_id} did not become available");
                utils::show_toast(self, gettext("Failed to open chat."));
                return;
            }
        }

        let _ = self.activate_action("session.show-chat", Some(&chat_id.to_variant()));
    }

    fn open_external_uri(&self, uri: &str) {
        let scheme = uri
            .split(':')
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        if !matches!(scheme.as_str(), "http" | "https" | "mailto" | "tel" | "tg") {
            log::warn!("Refusing unsupported rich-text URI scheme: {scheme}");
            return;
        }

        let parent = self.root().and_downcast::<gtk::Window>();
        gtk::UriLauncher::new(uri).launch(parent.as_ref(), gio::Cancellable::NONE, |result| {
            if let Err(error) = result {
                log::warn!("Failed to open rich-text link: {error}");
            }
        });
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

fn load_local_image(picture: &gtk::Picture, path: String) {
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

fn is_telegram_uri(uri: &str) -> bool {
    let lower = uri.to_ascii_lowercase();
    lower.starts_with("tg://")
        || TELEGRAM_URL_PREFIXES
            .iter()
            .any(|prefix| lower.starts_with(prefix))
}

fn chat_invite_link_from_uri(uri: &str) -> Option<String> {
    if let Some(query) = uri.strip_prefix("tg://join?") {
        let hash = query_value(query, "invite")?;
        return (!hash.is_empty()).then(|| format!("https://t.me/+{hash}"));
    }

    let lower = uri.to_ascii_lowercase();
    let prefix = TELEGRAM_URL_PREFIXES
        .iter()
        .find(|prefix| lower.starts_with(**prefix))?;
    let path = uri[prefix.len()..]
        .split(['?', '#'])
        .next()
        .unwrap_or_default();
    let mut parts = path.split('/').filter(|part| !part.is_empty());
    let first = parts.next()?;
    let hash = if let Some(hash) = first.strip_prefix('+') {
        hash
    } else if first.eq_ignore_ascii_case("join") || first.eq_ignore_ascii_case("joinchat") {
        parts.next()?
    } else {
        return None;
    };
    if hash.is_empty() || parts.next().is_some() {
        return None;
    }

    Some(format!("https://t.me/+{hash}"))
}

fn telegram_user_id(uri: &str) -> Option<i64> {
    let query = uri.strip_prefix("tg://user?")?;
    query_value(query, "id")?.parse().ok()
}

fn public_telegram_target(uri: &str) -> Option<(String, Option<i64>)> {
    if let Some(query) = uri.strip_prefix("tg://resolve?") {
        let username = query_value(query, "domain")?.trim_start_matches('@');
        if username.is_empty() {
            return None;
        }
        let message_id = query_value(query, "post").and_then(|id| id.parse().ok());
        return Some((username.to_owned(), message_id));
    }

    let lower = uri.to_ascii_lowercase();
    let prefix = TELEGRAM_URL_PREFIXES
        .iter()
        .find(|prefix| lower.starts_with(**prefix))?;
    let path = uri[prefix.len()..]
        .split(['?', '#'])
        .next()
        .unwrap_or_default();
    let mut parts = path.split('/').filter(|part| !part.is_empty());
    let mut username = parts.next()?;
    if username == "s" {
        username = parts.next()?;
    }
    if ["c", "join", "joinchat", "share"]
        .iter()
        .any(|name| username.eq_ignore_ascii_case(name))
        || username.starts_with('+')
    {
        return None;
    }
    let message_id = parts.next().and_then(|part| part.parse().ok());
    Some((username.trim_start_matches('@').to_owned(), message_id))
}

fn looks_like_message_link(uri: &str) -> bool {
    if let Some(query) = uri.strip_prefix("tg://resolve?") {
        return query_value(query, "post").is_some();
    }

    let lower = uri.to_ascii_lowercase();
    let Some(prefix) = TELEGRAM_URL_PREFIXES
        .iter()
        .find(|prefix| lower.starts_with(**prefix))
    else {
        return false;
    };
    let path = uri[prefix.len()..]
        .split(['?', '#'])
        .next()
        .unwrap_or_default();
    let parts = path
        .split('/')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>();
    parts.len() >= 2 && parts.last().is_some_and(|part| part.parse::<i64>().is_ok())
}

fn query_value<'a>(query: &'a str, name: &str) -> Option<&'a str> {
    query.split('&').find_map(|item| {
        let (key, value) = item.split_once('=')?;
        (key == name).then_some(value)
    })
}

async fn wait_for_chat(session: &model::ClientStateSession, chat_id: i64) -> bool {
    // Function responses can overtake the updateNewChat queued for the GLib
    // main context. Yield briefly so the existing Session navigation receives a
    // fully constructed model instead of duplicating chat construction here.
    for _ in 0..20 {
        if session.try_chat(chat_id).is_some() {
            return true;
        }
        glib::timeout_future(Duration::from_millis(25)).await;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_public_telegram_targets() {
        assert_eq!(
            public_telegram_target("https://t.me/example/42"),
            Some(("example".into(), Some(42)))
        );
        assert_eq!(
            public_telegram_target("tg://resolve?domain=example&post=7"),
            Some(("example".into(), Some(7)))
        );
        assert_eq!(public_telegram_target("https://t.me/+invite"), None);
        assert!(looks_like_message_link("https://t.me/c/123/456"));
        assert!(looks_like_message_link("https://t.me/example/42"));
        assert!(!looks_like_message_link("https://t.me/example"));
    }

    #[test]
    fn parses_chat_invite_link_formats() {
        for (uri, expected) in [
            (
                "https://t.me/+qXFlDTUosFJhN2U0",
                "https://t.me/+qXFlDTUosFJhN2U0",
            ),
            (
                "https://t.me/join/qXFlDTUosFJhN2U0",
                "https://t.me/+qXFlDTUosFJhN2U0",
            ),
            (
                "http://telegram.me/joinchat/qXFlDTUosFJhN2U0",
                "https://t.me/+qXFlDTUosFJhN2U0",
            ),
            (
                "tg://join?invite=qXFlDTUosFJhN2U0",
                "https://t.me/+qXFlDTUosFJhN2U0",
            ),
            (
                "https://telegram.dog/+qXFlDTUosFJhN2U0?single",
                "https://t.me/+qXFlDTUosFJhN2U0",
            ),
        ] {
            assert_eq!(chat_invite_link_from_uri(uri).as_deref(), Some(expected));
        }

        assert_eq!(chat_invite_link_from_uri("https://t.me/publicchat"), None);
    }
}
