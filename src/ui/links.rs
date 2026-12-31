use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use gettextrs::gettext;
use glib::clone;
use gtk::gio;
use gtk::glib;

use crate::i18n::gettext_f;
use crate::i18n::ngettext_f;
use crate::model;
use crate::ui;
use crate::utils;

const TELEGRAM_URL_PREFIXES: [&str; 16] = [
    "https://t.me/",
    "http://t.me/",
    "https://www.t.me/",
    "http://www.t.me/",
    "https://t.dog/",
    "http://t.dog/",
    "https://www.t.dog/",
    "http://www.t.dog/",
    "https://telegram.me/",
    "http://telegram.me/",
    "https://www.telegram.me/",
    "http://www.telegram.me/",
    "https://telegram.dog/",
    "http://telegram.dog/",
    "https://www.telegram.dog/",
    "http://www.telegram.dog/",
];

const RESERVED_TELEGRAM_PATHS: [&str; 20] = [
    "c",
    "s",
    "join",
    "joinchat",
    "share",
    "addstickers",
    "addemoji",
    "addlist",
    "proxy",
    "socks",
    "m",
    "iv",
    "invoice",
    "boost",
    "giftcode",
    "bg",
    "addtheme",
    "setlanguage",
    "contact",
    "login",
];

#[derive(Debug, PartialEq, Eq)]
enum DirectTarget {
    User {
        user_id: i64,
        message_id: Option<i64>,
    },
    Chat {
        chat_id: i64,
        message_id: Option<i64>,
    },
}

pub(crate) fn open_link(widget: &impl IsA<gtk::Widget>, uri: &str) {
    let uri = uri.trim();
    if is_telegram_uri(uri) {
        if let Some(session_view) = resolve_session_view(widget.as_ref()) {
            open_telegram_uri_in_session(&session_view, uri.to_owned(), true);
        } else if is_preauth_telegram_uri(uri) {
            if let Some((target_widget, client)) = resolve_active_client(widget.as_ref()) {
                open_preauth_telegram_uri(&target_widget, &client, uri.to_owned());
                return;
            }
            fallback_or_unsupported(widget.as_ref(), uri, None, true);
        } else {
            fallback_or_unsupported(widget.as_ref(), uri, None, true);
        }
    } else {
        open_external_uri(widget, uri);
    }
}

pub(crate) fn open_external_telegram_uri(session_view: &ui::Session, uri: String) {
    open_telegram_uri_in_session(session_view, uri, false);
}

pub(crate) fn is_preauth_telegram_uri(uri: &str) -> bool {
    looks_like_proxy_uri(uri) || auth_code_from_uri(uri).is_some()
}

pub(crate) fn open_preauth_telegram_uri(widget: &gtk::Widget, client: &model::Client, uri: String) {
    let client_id = client.id();
    let normalized_uri = normalize_telegram_uri(&uri);

    utils::spawn(clone!(
        #[weak(rename_to = obj)]
        widget,
        #[weak]
        client,
        async move {
            let internal_link =
                tdlib::functions::get_internal_link_type(normalized_uri.clone(), client_id).await;
            match internal_link {
                Ok(tdlib::enums::InternalLinkType::Proxy(info)) => {
                    show_proxy_from_internal_link(&obj, &client, info.proxy);
                    return;
                }
                Ok(tdlib::enums::InternalLinkType::AuthenticationCode(info)) => {
                    submit_auth_code(&obj, &client, info.code).await;
                    return;
                }
                _ => {}
            }

            if looks_like_proxy_uri(&normalized_uri) {
                if let Some(proxy) = proxy_from_uri(&normalized_uri) {
                    ui::ProxyLinkDialog::show(&obj, &client, proxy);
                } else {
                    show_toast(&obj, gettext("Invalid or unsupported proxy link."));
                }
                return;
            }

            if let Some(code) = auth_code_from_uri(&normalized_uri) {
                submit_auth_code(&obj, &client, code).await;
                return;
            }

            fallback_or_unsupported(&obj, &uri, None, false);
        }
    ));
}

fn resolve_session_view(widget: &gtk::Widget) -> Option<ui::Session> {
    if let Some(session_view) = widget
        .ancestor(ui::Session::static_type())
        .and_downcast::<ui::Session>()
    {
        return Some(session_view);
    }

    resolve_main_window(widget)?
        .client_manager_view()
        .active_session_view()
}

fn resolve_active_client(widget: &gtk::Widget) -> Option<(gtk::Widget, model::Client)> {
    let main_window = resolve_main_window(widget)?;
    let cmv = main_window.client_manager_view();
    let client = cmv.active_client()?;
    Some((cmv.clone().upcast(), client))
}

fn resolve_main_window(widget: &gtk::Widget) -> Option<ui::Window> {
    let root_window = widget.root().and_downcast::<gtk::Window>()?;
    root_window
        .clone()
        .downcast::<ui::Window>()
        .ok()
        .or_else(|| root_window.transient_for().and_downcast::<ui::Window>())
}

fn show_toast(widget: &impl IsA<gtk::Widget>, title: impl Into<glib::GString>) {
    let title = title.into();
    if let Some(overlay) = widget
        .ancestor(adw::ToastOverlay::static_type())
        .and_downcast::<adw::ToastOverlay>()
    {
        overlay.add_toast(
            adw::Toast::builder()
                .title(title)
                .timeout(3)
                .priority(adw::ToastPriority::High)
                .build(),
        );
    } else if let Some(window) = resolve_main_window(widget.as_ref()) {
        window.show_toast(&title);
    } else {
        log::warn!("Skipping toast without ToastOverlay: {title}");
    }
}

fn show_proxy_from_internal_link(
    widget: &gtk::Widget,
    client: &model::Client,
    proxy: Option<tdlib::types::Proxy>,
) {
    match proxy {
        Some(proxy) if ui::proxy_dialog_helpers::is_supported_proxy(&proxy) => {
            ui::ProxyLinkDialog::show(widget, client, proxy);
        }
        _ => {
            show_toast(
                widget,
                gettext("Only SOCKS5 and MTProto proxies are supported."),
            );
        }
    }
}

async fn submit_auth_code(widget: &gtk::Widget, client: &model::Client, code: String) {
    let auth_code = client
        .state()
        .and_downcast::<model::ClientStateAuth>()
        .and_then(|auth| auth.state())
        .and_downcast::<model::ClientStateAuthCode>();

    let Some(auth_code) = auth_code else {
        show_toast(
            widget,
            gettext("Enter your phone number before using a login code link."),
        );
        return;
    };

    if let Err(error) = auth_code.send_code(code).await {
        show_toast(widget, error.message);
    }
}

fn open_telegram_uri_in_session(
    session_view: &ui::Session,
    uri: String,
    allow_external_fallback: bool,
) {
    let Some(session) = session_view.model() else {
        return;
    };
    let client_id = session.client_().id();
    let normalized_uri = normalize_telegram_uri(&uri);

    utils::spawn(clone!(
        #[weak(rename_to = obj)]
        session_view,
        async move {
            if let Some(target) = direct_target_from_uri(&normalized_uri) {
                open_direct_target(&obj, &session, target, client_id).await;
                return;
            }

            let internal_link =
                tdlib::functions::get_internal_link_type(normalized_uri.clone(), client_id).await;
            match internal_link {
                Ok(tdlib::enums::InternalLinkType::Proxy(info)) => {
                    show_proxy_from_internal_link(obj.upcast_ref(), &session.client_(), info.proxy);
                    return;
                }
                Ok(tdlib::enums::InternalLinkType::ChatInvite(info)) => {
                    open_chat_invite(
                        obj.upcast_ref(),
                        &session,
                        info.invite_link,
                        uri,
                        client_id,
                        allow_external_fallback,
                    )
                    .await;
                    return;
                }
                Ok(tdlib::enums::InternalLinkType::ChatFolderInvite(info)) => {
                    open_chat_folder_invite(obj.upcast_ref(), info.invite_link, client_id).await;
                    return;
                }
                Ok(tdlib::enums::InternalLinkType::Message(info)) => {
                    if !open_message_link(
                        &obj,
                        &session,
                        info.url,
                        &uri,
                        client_id,
                        allow_external_fallback,
                    )
                    .await
                    {
                        fallback_or_unsupported(
                            obj.upcast_ref(),
                            &uri,
                            None,
                            allow_external_fallback,
                        );
                    }
                    return;
                }
                Ok(tdlib::enums::InternalLinkType::MessageDraft(info)) => {
                    open_message_draft(&obj, &session, info.text, client_id);
                    return;
                }
                Ok(tdlib::enums::InternalLinkType::PublicChat(info)) => {
                    open_public_chat(
                        &obj,
                        &session,
                        info,
                        &uri,
                        client_id,
                        allow_external_fallback,
                    )
                    .await;
                    return;
                }
                Ok(tdlib::enums::InternalLinkType::BotStart(info)) => {
                    open_bot_start(
                        &obj,
                        &session,
                        info,
                        &uri,
                        client_id,
                        allow_external_fallback,
                    )
                    .await;
                    return;
                }
                Ok(tdlib::enums::InternalLinkType::StickerSet(info)) => {
                    open_sticker_set(&obj, &session, info.sticker_set_name, client_id).await;
                    return;
                }
                Ok(tdlib::enums::InternalLinkType::UserPhoneNumber(info)) => {
                    open_user_phone_number(
                        &obj,
                        &session,
                        info,
                        &uri,
                        client_id,
                        allow_external_fallback,
                    )
                    .await;
                    return;
                }
                Ok(tdlib::enums::InternalLinkType::UserToken(info)) => {
                    open_user_token(
                        &obj,
                        &session,
                        info,
                        &uri,
                        client_id,
                        allow_external_fallback,
                    )
                    .await;
                    return;
                }
                Ok(tdlib::enums::InternalLinkType::BusinessChat(info)) => {
                    open_business_chat(
                        &obj,
                        &session,
                        info.link_name,
                        &uri,
                        client_id,
                        allow_external_fallback,
                    )
                    .await;
                    return;
                }
                Ok(tdlib::enums::InternalLinkType::DirectMessagesChat(info)) => {
                    open_direct_messages_chat(
                        &obj,
                        &session,
                        info.channel_username,
                        &uri,
                        client_id,
                        allow_external_fallback,
                    )
                    .await;
                    return;
                }
                Ok(tdlib::enums::InternalLinkType::SavedMessages) => {
                    obj.push_chat_by_id(session.me_().id(), None);
                    return;
                }
                Ok(tdlib::enums::InternalLinkType::Search) => {
                    obj.begin_chats_search();
                    return;
                }
                Ok(tdlib::enums::InternalLinkType::ContactsPage(_)) => {
                    let _ = obj.activate_action("session.show-contacts", None);
                    return;
                }
                Ok(tdlib::enums::InternalLinkType::Settings(info)) => {
                    open_settings(&obj, info.section);
                    return;
                }
                Ok(tdlib::enums::InternalLinkType::MyProfilePage(_)) => {
                    obj.show_preferences_page(Some("profile"));
                    return;
                }
                Ok(tdlib::enums::InternalLinkType::InstantView(info)) => {
                    if !info.fallback_url.is_empty()
                        && is_supported_uri(&info.fallback_url)
                        && !is_tg_scheme(&info.fallback_url)
                    {
                        open_external_uri(&obj, &info.fallback_url);
                    } else {
                        fallback_or_unsupported(
                            obj.upcast_ref(),
                            &uri,
                            None,
                            allow_external_fallback,
                        );
                    }
                    return;
                }
                Ok(tdlib::enums::InternalLinkType::QrCodeAuthentication) => {
                    show_qr_auth_notice(obj.upcast_ref());
                    return;
                }
                Ok(tdlib::enums::InternalLinkType::AuthenticationCode(_)) => {
                    show_toast(&obj, gettext("You are already logged in to this account."));
                    return;
                }
                Ok(tdlib::enums::InternalLinkType::UnknownDeepLink(info)) => {
                    open_unknown_deep_link(
                        obj.upcast_ref(),
                        info.link,
                        &uri,
                        client_id,
                        allow_external_fallback,
                    )
                    .await;
                    return;
                }
                Ok(_) => {
                    fallback_or_unsupported(obj.upcast_ref(), &uri, None, allow_external_fallback);
                    return;
                }
                Err(_) => {}
            }

            if looks_like_proxy_uri(&normalized_uri) {
                if let Some(proxy) = proxy_from_uri(&normalized_uri) {
                    ui::ProxyLinkDialog::show(&obj, &session.client_(), proxy);
                } else {
                    show_toast(&obj, gettext("Invalid or unsupported proxy link."));
                }
                return;
            }

            if let Some(sticker_set_name) = sticker_set_name_from_uri(&normalized_uri) {
                open_sticker_set(&obj, &session, sticker_set_name, client_id).await;
                return;
            }

            if let Some(phone_number) = phone_number_from_uri(&normalized_uri) {
                open_user_phone_number(
                    &obj,
                    &session,
                    tdlib::types::InternalLinkTypeUserPhoneNumber {
                        phone_number,
                        draft_text: String::new(),
                        open_profile: false,
                        unpaid_messages_token: String::new(),
                    },
                    &uri,
                    client_id,
                    allow_external_fallback,
                )
                .await;
                return;
            }

            if let Some(invite_link) = chat_invite_link_from_uri(&normalized_uri) {
                open_chat_invite(
                    obj.upcast_ref(),
                    &session,
                    invite_link,
                    uri,
                    client_id,
                    allow_external_fallback,
                )
                .await;
                return;
            }

            if looks_like_message_link(&normalized_uri)
                && open_message_link(
                    &obj,
                    &session,
                    normalized_uri.clone(),
                    &uri,
                    client_id,
                    allow_external_fallback,
                )
                .await
            {
                return;
            }

            if let Some((username, message_id)) = public_telegram_target(&normalized_uri) {
                if let Ok(tdlib::enums::Chat::Chat(chat)) =
                    tdlib::functions::search_public_chat(username, client_id).await
                {
                    let chat_is_known = wait_for_chat(&session, chat.id).await;
                    if let Some(message_id) = message_id {
                        obj.show_message(chat.id, message_id);
                    } else if chat_is_known {
                        obj.push_chat_by_id(chat.id, None);
                    } else {
                        fallback_or_unsupported(
                            obj.upcast_ref(),
                            &uri,
                            None,
                            allow_external_fallback,
                        );
                    }
                    return;
                }
            }

            fallback_or_unsupported(obj.upcast_ref(), &uri, None, allow_external_fallback);
        }
    ));
}

async fn open_direct_target(
    session_view: &ui::Session,
    session: &model::ClientStateSession,
    target: DirectTarget,
    client_id: i32,
) {
    match target {
        DirectTarget::User {
            user_id,
            message_id,
        } => {
            if let Some(message_id) = message_id {
                let chat_id = match tdlib::functions::create_private_chat(user_id, false, client_id)
                    .await
                {
                    Ok(tdlib::enums::Chat::Chat(chat)) => chat.id,
                    Err(error) => {
                        log::warn!("Failed to open private chat for user {user_id}: {error:?}");
                        show_toast(
                            session_view,
                            gettext_f("Failed to open chat: {error}", &[("error", &error.message)]),
                        );
                        return;
                    }
                };
                if wait_for_chat(session, chat_id).await {
                    session_view.show_message(chat_id, message_id);
                } else {
                    show_toast(session_view, gettext("Failed to open chat."));
                }
            } else {
                session_view.push_chat_by_id(user_id, None);
            }
        }
        DirectTarget::Chat {
            chat_id,
            message_id,
        } => {
            if !ensure_chat(session, chat_id, client_id).await {
                show_toast(session_view, gettext("Failed to open chat."));
                return;
            }
            if let Some(message_id) = message_id {
                session_view.show_message(chat_id, message_id);
            } else {
                session_view.push_chat_by_id(chat_id, None);
            }
        }
    }
}

async fn open_message_link(
    session_view: &ui::Session,
    session: &model::ClientStateSession,
    url: String,
    original_uri: &str,
    client_id: i32,
    allow_external_fallback: bool,
) -> bool {
    let info = match tdlib::functions::get_message_link_info(url, client_id).await {
        Ok(tdlib::enums::MessageLinkInfo::MessageLinkInfo(info)) => info,
        Err(error) => {
            log::warn!("Failed to resolve message link: {error:?}");
            if !allow_external_fallback || is_tg_scheme(original_uri) {
                show_toast(
                    session_view,
                    gettext_f("Failed to open link: {error}", &[("error", &error.message)]),
                );
                return true;
            }
            return false;
        }
    };

    if info.chat_id == 0 {
        if !allow_external_fallback || is_tg_scheme(original_uri) {
            show_toast(session_view, gettext("Message not found."));
            return true;
        }
        return false;
    }

    let chat_is_known = ensure_chat(session, info.chat_id, client_id).await;
    if let Some(message) = info.message {
        session_view.show_message(info.chat_id, message.id);
        return true;
    }

    if let Some(topic) = info.topic_id {
        match topic {
            tdlib::enums::MessageTopic::Forum(forum) => {
                session_view.show_forum_topic(info.chat_id, forum.forum_topic_id, None);
                return true;
            }
            tdlib::enums::MessageTopic::DirectMessages(dm) if chat_is_known => {
                session_view
                    .push_direct_messages_topic(info.chat_id, dm.direct_messages_chat_topic_id);
                return true;
            }
            _ => {}
        }
    }

    if chat_is_known {
        session_view.push_chat_by_id(info.chat_id, None);
        return true;
    }

    if !allow_external_fallback || is_tg_scheme(original_uri) {
        show_toast(session_view, gettext("Failed to open chat."));
        return true;
    }
    false
}

fn open_message_draft(
    session_view: &ui::Session,
    session: &model::ClientStateSession,
    text: tdlib::types::FormattedText,
    client_id: i32,
) {
    let dialog = adw::Dialog::builder()
        .title(gettext("Share to Chat"))
        .content_width(420)
        .content_height(520)
        .build();
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&adw::HeaderBar::new());

    let header_box = gtk::Box::new(gtk::Orientation::Vertical, 8);
    header_box.set_margin_bottom(6);
    header_box.set_margin_start(12);
    header_box.set_margin_end(12);

    let search = gtk::SearchEntry::builder()
        .placeholder_text(gettext("Search chats"))
        .build();
    header_box.append(&search);

    let preview_text = text.text.trim();
    if !preview_text.is_empty() {
        let preview = gtk::Label::builder()
            .label(preview_text)
            .lines(2)
            .wrap(true)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .xalign(0.0)
            .css_classes(["dim-label", "caption"])
            .build();
        header_box.append(&preview);
    }

    let header_clamp = adw::Clamp::builder().child(&header_box).build();
    toolbar.add_top_bar(&header_clamp);

    let query = Rc::new(RefCell::new(String::new()));
    let filter_query = Rc::clone(&query);
    let filter = gtk::CustomFilter::new(move |item| {
        let Some(item) = item.downcast_ref::<model::ChatListItem>() else {
            return false;
        };
        let Some(chat) = item.chat() else {
            return false;
        };
        if !can_share_to_chat(&chat) {
            return false;
        }
        let needle = filter_query.borrow();
        if needle.is_empty() {
            return true;
        }
        chat_display_text(&chat)
            .to_lowercase()
            .contains(needle.as_str())
    });

    search.connect_search_changed(clone!(
        #[strong]
        query,
        #[weak]
        filter,
        move |entry| {
            query.replace(entry.text().trim().to_lowercase());
            filter.changed(gtk::FilterChange::Different);
        }
    ));

    let filter_model = gtk::FilterListModel::new(Some(session.main_chat_list()), Some(filter));
    let selection_model = gtk::NoSelection::new(Some(filter_model));

    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, list_item| {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 9);
        row.set_margin_top(6);
        row.set_margin_bottom(6);

        let avatar = ui::Avatar::new();
        avatar.set_size(32);
        row.append(&avatar);

        let label = gtk::Label::builder()
            .hexpand(true)
            .halign(gtk::Align::Start)
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .build();
        row.append(&label);

        list_item
            .downcast_ref::<gtk::ListItem>()
            .unwrap()
            .set_child(Some(&row));
    });
    factory.connect_bind(|_, list_item| {
        let list_item = list_item.downcast_ref::<gtk::ListItem>().unwrap();
        let Some(chat) = list_item
            .item()
            .and_downcast::<model::ChatListItem>()
            .and_then(|item| item.chat())
        else {
            return;
        };
        let row = list_item.child().and_downcast::<gtk::Box>().unwrap();
        let avatar = row.first_child().and_downcast::<ui::Avatar>().unwrap();
        let label = avatar.next_sibling().and_downcast::<gtk::Label>().unwrap();
        avatar.set_item(Some(chat.clone().upcast()));
        label.set_label(&chat_display_text(&chat));
    });
    factory.connect_unbind(|_, list_item| {
        let list_item = list_item.downcast_ref::<gtk::ListItem>().unwrap();
        if let Some(row) = list_item.child().and_downcast::<gtk::Box>() {
            if let Some(avatar) = row.first_child().and_downcast::<ui::Avatar>() {
                avatar.set_item(None);
                if let Some(label) = avatar.next_sibling().and_downcast::<gtk::Label>() {
                    label.set_label("");
                }
            }
        }
    });

    let list_view = gtk::ListView::builder()
        .model(&selection_model)
        .factory(&factory)
        .single_click_activate(true)
        .css_classes(["navigation-sidebar"])
        .build();

    list_view.connect_activate(clone!(
        #[weak]
        dialog,
        #[weak]
        session_view,
        #[weak]
        session,
        move |list_view, position| {
            let Some(chat) = list_view
                .model()
                .and_then(|model| model.item(position))
                .and_downcast::<model::ChatListItem>()
                .and_then(|item| item.chat())
            else {
                return;
            };
            dialog.close();
            let text = text.clone();
            let chat_id = chat.id();
            utils::spawn(async move {
                set_chat_draft_formatted_text(&session, chat_id, text, client_id).await;
                session_view.push_chat_by_id(chat_id, None);
            });
        }
    ));

    let clamp = adw::ClampScrollable::builder().child(&list_view).build();
    let scrolled = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .child(&clamp)
        .build();
    let main_chat_list = session.main_chat_list();
    scrolled.connect_edge_reached(clone!(
        #[weak]
        main_chat_list,
        move |_, edge| {
            if edge == gtk::PositionType::Bottom
                && !main_chat_list.is_fully_loaded()
                && !main_chat_list.is_loading()
            {
                utils::spawn(async move {
                    let _ = main_chat_list
                        .load_more(model::ChatList::PAGE_LOAD_LIMIT)
                        .await;
                });
            }
        }
    ));

    toolbar.set_content(Some(&scrolled));
    dialog.set_child(Some(&toolbar));
    dialog.set_focus(Some(&search));

    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    keys.connect_key_pressed(clone!(
        #[weak]
        dialog,
        #[upgrade_or]
        glib::Propagation::Proceed,
        move |_, key, _, _| {
            if key == gtk::gdk::Key::Escape {
                dialog.close();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        }
    ));
    dialog.add_controller(keys);

    dialog.present(Some(session_view));
}

fn chat_display_text(chat: &model::Chat) -> String {
    if chat.is_own_chat() {
        gettext("Saved Messages")
    } else if matches!(
        chat.chat_type(),
        model::ChatType::Private(user) if user.user_type().0 == tdlib::enums::UserType::Deleted
    ) {
        gettext("Deleted Account")
    } else {
        chat.title()
    }
}

fn can_share_to_chat(chat: &model::Chat) -> bool {
    if chat.is_forum() {
        return false;
    }

    match chat.chat_type() {
        model::ChatType::Private(user) => user.user_type().0 != tdlib::enums::UserType::Deleted,
        model::ChatType::Secret(_) => true,
        model::ChatType::BasicGroup(group) => can_send_in_group(chat, &group.status().0),
        model::ChatType::Supergroup(supergroup) => {
            if supergroup.is_channel() {
                match supergroup.status().0 {
                    tdlib::enums::ChatMemberStatus::Creator(_) => true,
                    tdlib::enums::ChatMemberStatus::Administrator(admin) => {
                        admin.rights.can_post_messages
                    }
                    _ => false,
                }
            } else {
                can_send_in_group(chat, &supergroup.status().0)
            }
        }
    }
}

fn can_send_in_group(chat: &model::Chat, status: &tdlib::enums::ChatMemberStatus) -> bool {
    use tdlib::enums::ChatMemberStatus::*;

    match status {
        Creator(_) | Administrator(_) => true,
        Member(_) => chat.permissions().0.can_send_basic_messages,
        Restricted(data) => {
            chat.permissions().0.can_send_basic_messages && data.permissions.can_send_basic_messages
        }
        Left | Banned(_) => false,
    }
}

async fn open_public_chat(
    session_view: &ui::Session,
    session: &model::ClientStateSession,
    info: tdlib::types::InternalLinkTypePublicChat,
    original_uri: &str,
    client_id: i32,
    allow_external_fallback: bool,
) {
    let tdlib::enums::Chat::Chat(chat) =
        match tdlib::functions::search_public_chat(info.chat_username, client_id).await {
            Ok(chat) => chat,
            Err(error) => {
                log::warn!("Failed to find public chat: {error:?}");
                fallback_or_unsupported(
                    session_view.upcast_ref(),
                    original_uri,
                    Some(gettext_f(
                        "Failed to open chat: {error}",
                        &[("error", &error.message)],
                    )),
                    allow_external_fallback,
                );
                return;
            }
        };

    if !wait_for_chat(session, chat.id).await {
        fallback_or_unsupported(
            session_view.upcast_ref(),
            original_uri,
            Some(gettext("Failed to open chat.")),
            allow_external_fallback,
        );
        return;
    }

    if let Some(chat_model) = session.try_chat(chat.id) {
        if let model::ChatType::Private(user) = chat_model.chat_type() {
            if !info.unpaid_messages_token.is_empty() {
                let _ = tdlib::functions::apply_unpaid_messages_token(
                    user.id(),
                    info.unpaid_messages_token,
                    client_id,
                )
                .await;
            }
            if !info.draft_text.is_empty()
                && matches!(user.user_type().0, tdlib::enums::UserType::Regular)
            {
                set_chat_draft_text(session, chat.id, info.draft_text, client_id).await;
            }
        }
    }

    open_chat_or_profile(session_view, session, chat.id, info.open_profile);
}

async fn open_bot_start(
    session_view: &ui::Session,
    session: &model::ClientStateSession,
    info: tdlib::types::InternalLinkTypeBotStart,
    original_uri: &str,
    client_id: i32,
    allow_external_fallback: bool,
) {
    let tdlib::enums::Chat::Chat(chat) =
        match tdlib::functions::search_public_chat(info.bot_username, client_id).await {
            Ok(chat) => chat,
            Err(error) => {
                log::warn!("Failed to find bot chat: {error:?}");
                fallback_or_unsupported(
                    session_view.upcast_ref(),
                    original_uri,
                    Some(gettext_f(
                        "Failed to open chat: {error}",
                        &[("error", &error.message)],
                    )),
                    allow_external_fallback,
                );
                return;
            }
        };

    if !wait_for_chat(session, chat.id).await {
        fallback_or_unsupported(
            session_view.upcast_ref(),
            original_uri,
            Some(gettext("Failed to open chat.")),
            allow_external_fallback,
        );
        return;
    }

    session_view.push_chat_by_id(chat.id, None);

    let Some(chat_model) = session.try_chat(chat.id) else {
        return;
    };
    let model::ChatType::Private(user) = chat_model.chat_type() else {
        return;
    };
    if !matches!(user.user_type().0, tdlib::enums::UserType::Bot(_)) {
        return;
    }

    if info.autostart {
        if let Err(error) = tdlib::functions::send_bot_start_message(
            user.id(),
            chat.id,
            info.start_parameter,
            client_id,
        )
        .await
        {
            show_toast(session_view, error.message);
        }
        return;
    }

    if info.start_parameter.is_empty() {
        return;
    }

    let Some(parent) = session_view.root().and_downcast::<gtk::Window>() else {
        return;
    };
    let heading = gettext("Start bot?");
    let body = gettext_f(
        "Send start command to {bot}?",
        &[("bot", &chat_model.title())],
    );
    let dialog = adw::MessageDialog::new(Some(&parent), Some(&heading), Some(&body));
    dialog.add_responses(&[
        ("cancel", &gettext("_Cancel")),
        ("start", &gettext("_Start")),
    ]);
    dialog.set_default_response(Some("start"));
    dialog.set_close_response("cancel");
    dialog.set_response_appearance("start", adw::ResponseAppearance::Suggested);

    if dialog.choose_future().await == "start" {
        if let Err(error) = tdlib::functions::send_bot_start_message(
            user.id(),
            chat.id,
            info.start_parameter,
            client_id,
        )
        .await
        {
            show_toast(session_view, error.message);
        }
    }
}

async fn open_sticker_set(
    session_view: &ui::Session,
    session: &model::ClientStateSession,
    sticker_set_name: String,
    client_id: i32,
) {
    match tdlib::functions::search_sticker_set(sticker_set_name, false, client_id).await {
        Ok(tdlib::enums::StickerSet::StickerSet(set)) => {
            ui::StickerPackDialog::show(session_view, set.id, session);
        }
        Err(error) => {
            log::warn!("Failed to search sticker set: {error:?}");
            show_toast(
                session_view,
                gettext_f(
                    "Failed to load sticker pack: {error}",
                    &[("error", &error.message)],
                ),
            );
        }
    }
}

async fn open_user_phone_number(
    session_view: &ui::Session,
    session: &model::ClientStateSession,
    info: tdlib::types::InternalLinkTypeUserPhoneNumber,
    original_uri: &str,
    client_id: i32,
    allow_external_fallback: bool,
) {
    let tdlib::enums::User::User(user) =
        match tdlib::functions::search_user_by_phone_number(info.phone_number, false, client_id)
            .await
        {
            Ok(user) => user,
            Err(error) => {
                log::warn!("Failed to find user by phone number: {error:?}");
                fallback_or_unsupported(
                    session_view.upcast_ref(),
                    original_uri,
                    Some(gettext_f(
                        "Failed to open chat: {error}",
                        &[("error", &error.message)],
                    )),
                    allow_external_fallback,
                );
                return;
            }
        };

    if !info.unpaid_messages_token.is_empty() {
        let _ = tdlib::functions::apply_unpaid_messages_token(
            user.id,
            info.unpaid_messages_token,
            client_id,
        )
        .await;
    }

    open_private_user_chat(
        session_view,
        session,
        user.id,
        info.draft_text,
        info.open_profile,
        client_id,
    )
    .await;
}

async fn open_user_token(
    session_view: &ui::Session,
    session: &model::ClientStateSession,
    info: tdlib::types::InternalLinkTypeUserToken,
    original_uri: &str,
    client_id: i32,
    allow_external_fallback: bool,
) {
    let tdlib::enums::User::User(user) =
        match tdlib::functions::search_user_by_token(info.token, client_id).await {
            Ok(user) => user,
            Err(error) => {
                log::warn!("Failed to find user by token: {error:?}");
                fallback_or_unsupported(
                    session_view.upcast_ref(),
                    original_uri,
                    Some(gettext_f(
                        "Failed to open chat: {error}",
                        &[("error", &error.message)],
                    )),
                    allow_external_fallback,
                );
                return;
            }
        };

    if !info.unpaid_messages_token.is_empty() {
        let _ = tdlib::functions::apply_unpaid_messages_token(
            user.id,
            info.unpaid_messages_token,
            client_id,
        )
        .await;
    }

    open_private_user_chat(
        session_view,
        session,
        user.id,
        String::new(),
        false,
        client_id,
    )
    .await;
}

async fn open_private_user_chat(
    session_view: &ui::Session,
    session: &model::ClientStateSession,
    user_id: i64,
    draft_text: String,
    open_profile: bool,
    client_id: i32,
) {
    let chat_id = match tdlib::functions::create_private_chat(user_id, false, client_id).await {
        Ok(tdlib::enums::Chat::Chat(chat)) => chat.id,
        Err(error) => {
            log::warn!("Failed to create private chat for user {user_id}: {error:?}");
            show_toast(
                session_view,
                gettext_f("Failed to open chat: {error}", &[("error", &error.message)]),
            );
            return;
        }
    };

    if !wait_for_chat(session, chat_id).await {
        show_toast(session_view, gettext("Failed to open chat."));
        return;
    }

    if !draft_text.is_empty() {
        set_chat_draft_text(session, chat_id, draft_text, client_id).await;
    }

    open_chat_or_profile(session_view, session, chat_id, open_profile);
}

async fn open_business_chat(
    session_view: &ui::Session,
    session: &model::ClientStateSession,
    link_name: String,
    original_uri: &str,
    client_id: i32,
    allow_external_fallback: bool,
) {
    let tdlib::enums::BusinessChatLinkInfo::BusinessChatLinkInfo(info) =
        match tdlib::functions::get_business_chat_link_info(link_name, client_id).await {
            Ok(info) => info,
            Err(error) => {
                log::warn!("Failed to resolve business chat link: {error:?}");
                fallback_or_unsupported(
                    session_view.upcast_ref(),
                    original_uri,
                    Some(gettext_f(
                        "Failed to open link: {error}",
                        &[("error", &error.message)],
                    )),
                    allow_external_fallback,
                );
                return;
            }
        };

    if !ensure_chat(session, info.chat_id, client_id).await {
        show_toast(session_view, gettext("Failed to open chat."));
        return;
    }

    if !info.text.text.is_empty() {
        set_chat_draft_formatted_text(session, info.chat_id, info.text, client_id).await;
    }

    session_view.push_chat_by_id(info.chat_id, None);
}

async fn open_direct_messages_chat(
    session_view: &ui::Session,
    session: &model::ClientStateSession,
    channel_username: String,
    original_uri: &str,
    client_id: i32,
    allow_external_fallback: bool,
) {
    let tdlib::enums::Chat::Chat(chat) =
        match tdlib::functions::search_public_chat(channel_username, client_id).await {
            Ok(chat) => chat,
            Err(error) => {
                log::warn!("Failed to find channel for direct messages link: {error:?}");
                fallback_or_unsupported(
                    session_view.upcast_ref(),
                    original_uri,
                    Some(gettext_f(
                        "Failed to open chat: {error}",
                        &[("error", &error.message)],
                    )),
                    allow_external_fallback,
                );
                return;
            }
        };

    if !wait_for_chat(session, chat.id).await {
        fallback_or_unsupported(
            session_view.upcast_ref(),
            original_uri,
            Some(gettext("Failed to open chat.")),
            allow_external_fallback,
        );
        return;
    }

    let Some(chat_model) = session.try_chat(chat.id) else {
        return;
    };
    let model::ChatType::Supergroup(supergroup) = chat_model.chat_type() else {
        session_view.push_chat_by_id(chat.id, None);
        return;
    };

    let Ok(tdlib::enums::SupergroupFullInfo::SupergroupFullInfo(full_info)) =
        tdlib::functions::get_supergroup_full_info(supergroup.id(), client_id).await
    else {
        session_view.push_chat_by_id(chat.id, None);
        return;
    };

    let dm_chat_id = full_info.direct_messages_chat_id;
    if dm_chat_id == 0 {
        session_view.push_chat_by_id(chat.id, None);
        return;
    }

    if !ensure_chat(session, dm_chat_id, client_id).await {
        show_toast(session_view, gettext("Failed to open chat."));
        return;
    }

    let is_dm_admin = match supergroup.status().0 {
        tdlib::enums::ChatMemberStatus::Creator(_) => true,
        tdlib::enums::ChatMemberStatus::Administrator(admin) => {
            admin.rights.can_manage_direct_messages
        }
        _ => false,
    };

    if is_dm_admin {
        if let (Some(dm_chat), Some(parent)) = (
            session.try_chat(dm_chat_id),
            session_view.root().and_downcast::<gtk::Window>(),
        ) {
            let inbox = ui::DirectMessagesInboxWindow::new(&parent, &dm_chat);
            inbox.present(Some(&parent));
            return;
        }
    }

    session_view.push_direct_messages_chat_by_id(dm_chat_id);
}

fn open_settings(session_view: &ui::Session, section: Option<tdlib::enums::SettingsSection>) {
    match section {
        Some(tdlib::enums::SettingsSection::DataAndStorage(data))
            if data.subsection.starts_with("proxy") =>
        {
            let _ = session_view.activate_action("session.show-proxy", None);
        }
        Some(tdlib::enums::SettingsSection::EditProfile(_)) => {
            session_view.show_preferences_page(Some("profile"));
        }
        Some(tdlib::enums::SettingsSection::Appearance(_)) => {
            session_view.show_preferences_page(Some("color-scheme"));
        }
        Some(tdlib::enums::SettingsSection::DataAndStorage(data))
            if data.subsection.starts_with("auto-download") =>
        {
            session_view.show_preferences_page(Some("automatic-downloads"));
        }
        Some(tdlib::enums::SettingsSection::DataAndStorage(_)) => {
            session_view.show_preferences_page(Some("storage"));
        }
        _ => {
            session_view.show_preferences_page(None);
        }
    }
}

fn show_qr_auth_notice(widget: &gtk::Widget) {
    let message = gettext(
        "This link can be used to log in to your Telegram account on another device. Scan the QR code directly from a logged-in device instead of opening links.",
    );
    let Some(parent) = widget.root().and_downcast::<gtk::Window>() else {
        show_toast(widget, message);
        return;
    };

    let dialog = adw::MessageDialog::new(
        Some(&parent),
        Some(&gettext("Scan QR Code to Log In")),
        Some(&message),
    );
    dialog.add_responses(&[("ok", &gettext("_OK"))]);
    dialog.set_default_response(Some("ok"));
    dialog.set_close_response("ok");
    dialog.present();
}

async fn open_unknown_deep_link(
    widget: &gtk::Widget,
    link: String,
    original_uri: &str,
    client_id: i32,
    allow_external_fallback: bool,
) {
    if let Ok(tdlib::enums::DeepLinkInfo::DeepLinkInfo(info)) =
        tdlib::functions::get_deep_link_info(link, client_id).await
    {
        if !info.text.text.is_empty() {
            show_toast(widget, info.text.text);
            return;
        }
    }

    fallback_or_unsupported(widget, original_uri, None, allow_external_fallback);
}

fn open_chat_or_profile(
    session_view: &ui::Session,
    session: &model::ClientStateSession,
    chat_id: i64,
    open_profile: bool,
) {
    if open_profile {
        if let Some(chat) = session.try_chat(chat_id) {
            let parent_window = session_view.root().and_downcast::<gtk::Window>();
            ui::ChatInfoWindow::new(&parent_window, &chat).present(parent_window.as_ref());
            return;
        }
    }

    session_view.push_chat_by_id(chat_id, None);
}

async fn set_chat_draft_text(
    session: &model::ClientStateSession,
    chat_id: i64,
    text: String,
    client_id: i32,
) {
    set_chat_draft_formatted_text(
        session,
        chat_id,
        tdlib::types::FormattedText {
            text,
            entities: Vec::new(),
        },
        client_id,
    )
    .await;
}

async fn set_chat_draft_formatted_text(
    session: &model::ClientStateSession,
    chat_id: i64,
    text: tdlib::types::FormattedText,
    client_id: i32,
) {
    let draft = tdlib::types::DraftMessage {
        reply_to: None,
        date: glib::DateTime::now_local()
            .map(|dt| dt.to_unix() as i32)
            .unwrap_or(0),
        content: tdlib::enums::DraftMessageContent::Text(tdlib::types::DraftMessageContentText {
            text,
            link_preview_options: None,
        }),
        effect_id: 0,
        suggested_post_info: None,
    };

    match tdlib::functions::set_chat_draft_message(chat_id, None, Some(draft.clone()), client_id)
        .await
    {
        Ok(()) => {
            if let Some(chat) = session.try_chat(chat_id) {
                chat.set_draft_message(Some(model::BoxedDraftMessage(draft)));
            }
        }
        Err(error) => {
            log::warn!("Failed to set draft text from link for chat {chat_id}: {error:?}");
        }
    }
}

async fn open_chat_folder_invite(widget: &gtk::Widget, invite_link: String, client_id: i32) {
    let info = match tdlib::functions::check_chat_folder_invite_link(invite_link.clone(), client_id)
        .await
    {
        Ok(tdlib::enums::ChatFolderInviteLinkInfo::ChatFolderInviteLinkInfo(info)) => info,
        Err(error) => {
            show_toast(
                widget,
                gettext_f(
                    "Failed to check folder invite link: {error}",
                    &[("error", &error.message)],
                ),
            );
            return;
        }
    };

    if info.chat_folder_info.id != 0 && info.missing_chat_ids.is_empty() {
        show_toast(widget, gettext("This chat folder is already added."));
        return;
    }

    let chat_ids = if info.chat_folder_info.id == 0 {
        let mut ids = info.added_chat_ids;
        ids.extend(info.missing_chat_ids);
        ids
    } else {
        info.missing_chat_ids
    };

    let Some(parent) = widget.root().and_downcast::<gtk::Window>() else {
        return;
    };

    let count = chat_ids.len() as u32;
    let heading = if info.chat_folder_info.name.text.text.is_empty() {
        gettext("Add chat folder?")
    } else {
        info.chat_folder_info.name.text.text
    };
    let body = ngettext_f(
        "Add this folder with {num} chat?",
        "Add this folder with {num} chats?",
        count,
        &[("num", &count.to_string())],
    );
    let dialog = adw::MessageDialog::new(Some(&parent), Some(&heading), Some(&body));
    dialog.add_responses(&[("cancel", &gettext("_Cancel")), ("add", &gettext("_Add"))]);
    dialog.set_default_response(Some("cancel"));
    dialog.set_close_response("cancel");
    dialog.set_response_appearance("add", adw::ResponseAppearance::Suggested);

    if dialog.choose_future().await != "add" {
        return;
    }

    match tdlib::functions::add_chat_folder_by_invite_link(invite_link, chat_ids, client_id).await {
        Ok(()) => show_toast(widget, gettext("Chat folder added.")),
        Err(error) => show_toast(
            widget,
            gettext_f(
                "Failed to add chat folder: {error}",
                &[("error", &error.message)],
            ),
        ),
    }
}

async fn open_chat_invite(
    widget: &gtk::Widget,
    session: &model::ClientStateSession,
    invite_link: String,
    original_uri: String,
    client_id: i32,
    allow_external_fallback: bool,
) {
    let info = match tdlib::functions::check_chat_invite_link(invite_link.clone(), client_id).await
    {
        Ok(tdlib::enums::ChatInviteLinkInfo::ChatInviteLinkInfo(info)) => info,
        Err(error) => {
            show_toast(
                widget,
                gettext_f(
                    "Failed to check invite link: {error}",
                    &[("error", &error.message)],
                ),
            );
            return;
        }
    };

    if info.chat_id != 0 {
        show_invited_chat(widget, session, info.chat_id, client_id).await;
        return;
    }

    if info.subscription_info.is_some() {
        show_toast(
            widget,
            gettext("Paid subscription invite links are not supported."),
        );
        return;
    }

    let Some(parent) = widget.root().and_downcast::<gtk::Window>() else {
        fallback_or_unsupported(widget, &original_uri, None, allow_external_fallback);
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
        Ok(tdlib::enums::ChatJoinResult::Success(result)) => {
            show_invited_chat(widget, session, result.chat_id, client_id).await;
        }
        Ok(tdlib::enums::ChatJoinResult::RequestSent) => {
            show_toast(widget, gettext("Join request sent."));
        }
        Ok(tdlib::enums::ChatJoinResult::GuardBotApprovalRequired(_)) => {
            show_toast(
                widget,
                gettext("Additional approval is required to join this chat."),
            );
        }
        Ok(tdlib::enums::ChatJoinResult::Declined) => {
            show_toast(widget, gettext("Your request to join was declined."));
        }
        Err(error) if error.message == "INVITE_REQUEST_SENT" => {
            show_toast(widget, gettext("Join request sent."));
        }
        Err(error) => {
            show_toast(
                widget,
                gettext_f("Failed to join chat: {error}", &[("error", &error.message)]),
            );
        }
    }
}

async fn show_invited_chat(
    widget: &gtk::Widget,
    session: &model::ClientStateSession,
    chat_id: i64,
    client_id: i32,
) {
    if session.try_chat(chat_id).is_none() {
        if let Err(error) = tdlib::functions::get_chat(chat_id, client_id).await {
            log::warn!("Failed to fetch invited chat {chat_id}: {error:?}");
            show_toast(
                widget,
                gettext_f("Failed to open chat: {error}", &[("error", &error.message)]),
            );
            return;
        }

        if !wait_for_chat(session, chat_id).await {
            log::warn!("Invited chat {chat_id} did not become available");
            show_toast(widget, gettext("Failed to open chat."));
            return;
        }
    }

    let _ = widget.activate_action("session.show-chat", Some(&chat_id.to_variant()));
}

fn fallback_or_unsupported(
    widget: &gtk::Widget,
    uri: &str,
    message: Option<String>,
    allow_external_fallback: bool,
) {
    if !allow_external_fallback || is_tg_scheme(uri) {
        // Never send `tg:` URIs or externally-received Telegram links back
        // through OpenURI / GtkUriLauncher, preventing portal/browser loops.
        show_toast(
            widget,
            message.unwrap_or_else(|| gettext("This Telegram link is not supported.")),
        );
    } else if let Some(message) = message {
        show_toast(widget, message);
    } else {
        open_external_uri(widget, uri);
    }
}

pub(crate) fn is_supported_uri(uri: &str) -> bool {
    let Some((scheme, rest)) = uri.split_once(':') else {
        return false;
    };
    !rest.is_empty()
        && matches!(
            scheme.to_ascii_lowercase().as_str(),
            "http" | "https" | "mailto" | "tel" | "tg"
        )
}

pub(crate) fn open_external_uri(widget: &impl IsA<gtk::Widget>, uri: &str) {
    if !is_supported_uri(uri) || is_tg_scheme(uri) {
        let scheme = uri
            .split(':')
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        log::warn!("Refusing external launch for URI scheme: {scheme}");
        return;
    }

    let parent = widget.root().and_downcast::<gtk::Window>();
    gtk::UriLauncher::new(uri).launch(parent.as_ref(), gio::Cancellable::NONE, |result| {
        if let Err(error) = result {
            log::warn!("Failed to open link: {error}");
        }
    });
}

fn is_tg_scheme(uri: &str) -> bool {
    uri.split_once(':')
        .is_some_and(|(scheme, _)| scheme.eq_ignore_ascii_case("tg"))
}

pub(crate) fn is_tg_uri(uri: &str) -> bool {
    parse_tg_uri(uri).is_some()
}

pub(crate) fn is_telegram_uri(uri: &str) -> bool {
    is_tg_uri(uri) || strip_telegram_http_prefix(uri).is_some()
}

fn strip_telegram_http_prefix(uri: &str) -> Option<&str> {
    let lower = uri.to_ascii_lowercase();
    let prefix = TELEGRAM_URL_PREFIXES
        .iter()
        .find(|prefix| lower.starts_with(**prefix))?;
    let rest = &uri[prefix.len()..];
    (!rest.is_empty()).then_some(rest)
}

fn strip_web_preview_prefix(rest: &str) -> &str {
    let stripped = rest.strip_prefix("s/").or_else(|| rest.strip_prefix("S/"));
    match stripped {
        Some(after) if !after.is_empty() && !after.starts_with(['?', '#']) => after,
        _ => rest,
    }
}

/// Canonicalizes Telegram HTTP(S) links (including `www.`, mirror domains, and
/// `/s/` web preview paths) to `https://t.me/...` so TDLib resolves them cleanly.
fn normalize_telegram_uri(uri: &str) -> String {
    let Some(rest) = strip_telegram_http_prefix(uri) else {
        return uri.to_owned();
    };
    let rest = strip_web_preview_prefix(rest);
    format!("https://t.me/{rest}")
}

fn parse_tg_uri(uri: &str) -> Option<(String, &str)> {
    let (scheme, rest) = uri.split_once(':')?;
    if !scheme.eq_ignore_ascii_case("tg") {
        return None;
    }
    let rest = rest.strip_prefix("//").unwrap_or(rest);
    let rest = rest.split('#').next().unwrap_or(rest);
    let (action, query) = rest.split_once('?').unwrap_or((rest, ""));
    let action = action.trim_matches('/').to_ascii_lowercase();
    (!action.is_empty()).then_some((action, query))
}

fn auth_code_from_uri(uri: &str) -> Option<String> {
    let (action, query) = parse_tg_uri(uri)?;
    if action != "login" || query_value(query, "token").is_some() {
        return None;
    }
    let code = percent_decode(query_value(query, "code")?)
        .trim()
        .to_owned();
    (!code.is_empty()).then_some(code)
}

fn direct_target_from_uri(uri: &str) -> Option<DirectTarget> {
    let (action, query) = parse_tg_uri(uri)?;
    match action.as_str() {
        "user" => {
            let user_id = query_value(query, "id")?.parse().ok()?;
            Some(DirectTarget::User {
                user_id,
                message_id: None,
            })
        }
        "openmessage" => {
            let message_id = query_value(query, "message_id")
                .and_then(|id| id.parse().ok())
                .filter(|&id| id != 0);
            if let Some(chat_id) = query_value(query, "chat_id").and_then(|id| id.parse().ok()) {
                Some(DirectTarget::Chat {
                    chat_id,
                    message_id,
                })
            } else {
                let user_id = query_value(query, "user_id")?.parse().ok()?;
                Some(DirectTarget::User {
                    user_id,
                    message_id,
                })
            }
        }
        _ => None,
    }
}

fn looks_like_phone_number(value: &str) -> bool {
    let mut digits = 0usize;
    for ch in value.chars() {
        if ch.is_ascii_digit() {
            digits += 1;
        } else if !matches!(ch, ' ' | '-' | '(' | ')' | '.') {
            return false;
        }
    }
    digits >= 5
}

fn phone_number_from_uri(uri: &str) -> Option<String> {
    if let Some((action, query)) = parse_tg_uri(uri) {
        if action == "resolve" {
            let phone = percent_decode(query_value(query, "phone")?)
                .trim()
                .to_owned();
            return (!phone.is_empty()).then_some(phone);
        }
        return None;
    }

    let rest = strip_telegram_http_prefix(uri)?;
    let path = rest.split(['?', '#']).next().unwrap_or_default();
    let mut parts = path.split('/').filter(|part| !part.is_empty());
    let first = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    let body = first.strip_prefix('+')?;
    let decoded = percent_decode(body);
    looks_like_phone_number(&decoded).then(|| format!("+{decoded}"))
}

fn sticker_set_name_from_uri(uri: &str) -> Option<String> {
    if let Some((action, query)) = parse_tg_uri(uri) {
        if matches!(action.as_str(), "addstickers" | "addemoji") {
            let name = percent_decode(query_value(query, "set")?).trim().to_owned();
            return (!name.is_empty()).then_some(name);
        }
        return None;
    }

    let rest = strip_telegram_http_prefix(uri)?;
    let path = rest.split(['?', '#']).next().unwrap_or_default();
    let mut parts = path.split('/').filter(|part| !part.is_empty());
    let first = parts.next()?;
    if !first.eq_ignore_ascii_case("addstickers") && !first.eq_ignore_ascii_case("addemoji") {
        return None;
    }
    let name = percent_decode(parts.next()?).trim().to_owned();
    if name.is_empty() || parts.next().is_some() {
        return None;
    }
    Some(name)
}

fn chat_invite_link_from_uri(uri: &str) -> Option<String> {
    if let Some((action, query)) = parse_tg_uri(uri) {
        if action == "join" {
            let hash = query_value(query, "invite")?;
            return (!hash.is_empty()).then(|| format!("https://t.me/+{hash}"));
        }
        return None;
    }

    let rest = strip_telegram_http_prefix(uri)?;
    let path = rest.split(['?', '#']).next().unwrap_or_default();
    let mut parts = path.split('/').filter(|part| !part.is_empty());
    let first = parts.next()?;
    let hash = if let Some(hash) = first.strip_prefix('+') {
        if looks_like_phone_number(hash) {
            return None;
        }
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

fn public_telegram_target(uri: &str) -> Option<(String, Option<i64>)> {
    if let Some((action, query)) = parse_tg_uri(uri) {
        if action != "resolve" {
            return None;
        }
        let username = query_value(query, "domain")?.trim_start_matches('@');
        if username.is_empty() {
            return None;
        }
        let message_id = query_value(query, "post").and_then(|id| id.parse().ok());
        return Some((username.to_owned(), message_id));
    }

    let rest = strip_web_preview_prefix(strip_telegram_http_prefix(uri)?);
    let path = rest.split(['?', '#']).next().unwrap_or_default();
    let mut parts = path.split('/').filter(|part| !part.is_empty());
    let username = parts.next()?;
    if RESERVED_TELEGRAM_PATHS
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
    if let Some((action, query)) = parse_tg_uri(uri) {
        return match action.as_str() {
            "resolve" => query_value(query, "post").is_some(),
            "privatepost" => {
                query_value(query, "channel").is_some() && query_value(query, "post").is_some()
            }
            _ => false,
        };
    }

    let Some(rest) = strip_telegram_http_prefix(uri) else {
        return false;
    };
    let rest = strip_web_preview_prefix(rest);
    let path = rest.split(['?', '#']).next().unwrap_or_default();
    let parts = path
        .split('/')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>();
    parts.len() >= 2 && parts.last().is_some_and(|part| part.parse::<i64>().is_ok())
}

fn looks_like_proxy_uri(uri: &str) -> bool {
    if let Some((action, query)) = parse_tg_uri(uri) {
        return matches!(action.as_str(), "proxy" | "socks") && !query.is_empty();
    }

    let Some(rest) = strip_telegram_http_prefix(uri) else {
        return false;
    };
    let path = rest
        .split(['?', '#'])
        .next()
        .unwrap_or_default()
        .trim_matches('/');
    path.eq_ignore_ascii_case("proxy") || path.eq_ignore_ascii_case("socks")
}

fn proxy_from_uri(uri: &str) -> Option<tdlib::types::Proxy> {
    let (kind, query) = if let Some((action, query)) = parse_tg_uri(uri) {
        (action, query)
    } else {
        let rest = strip_telegram_http_prefix(uri)?;
        let (path, query) = rest.split_once('?')?;
        (
            path.trim_matches('/').to_ascii_lowercase(),
            query.split('#').next().unwrap_or(query),
        )
    };

    let server = percent_decode(query_value(query, "server")?)
        .trim()
        .to_owned();
    if server.is_empty() {
        return None;
    }
    let port_raw = percent_decode(query_value(query, "port")?);
    let port = ui::proxy_dialog_helpers::validate_port(&port_raw)?;

    let proxy_type = match kind.as_str() {
        "socks" => {
            let username = query_value(query, "user")
                .map(percent_decode)
                .unwrap_or_default();
            let password = query_value(query, "pass")
                .map(percent_decode)
                .unwrap_or_default();
            tdlib::enums::ProxyType::Socks5(tdlib::types::ProxyTypeSocks5 { username, password })
        }
        "proxy" => {
            let raw_secret = percent_decode(query_value(query, "secret")?);
            let secret = ui::proxy_dialog_helpers::normalize_mtproto_secret(&raw_secret)?;
            tdlib::enums::ProxyType::Mtproto(tdlib::types::ProxyTypeMtproto { secret })
        }
        _ => return None,
    };

    Some(tdlib::types::Proxy {
        server,
        port,
        r#type: proxy_type,
    })
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn query_value<'a>(query: &'a str, name: &str) -> Option<&'a str> {
    query.split('&').find_map(|item| {
        let (key, value) = item.split_once('=')?;
        (key == name).then_some(value)
    })
}

async fn ensure_chat(session: &model::ClientStateSession, chat_id: i64, client_id: i32) -> bool {
    if wait_for_chat(session, chat_id).await {
        return true;
    }
    if tdlib::functions::get_chat(chat_id, client_id).await.is_ok() {
        return wait_for_chat(session, chat_id).await;
    }
    false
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
    fn recognizes_tg_and_telegram_uris() {
        for uri in [
            "tg://resolve?domain=glider_client",
            "tg:resolve?domain=glider_client",
            "TG://JOIN?invite=abc123",
            "tg://settings",
            "tg://resolve/?domain=glider_client",
        ] {
            assert!(is_tg_uri(uri), "{uri}");
            assert!(is_telegram_uri(uri), "{uri}");
        }

        for uri in ["tg://", "tg:", "tg:///", "https://t.me/glider_client"] {
            assert!(!is_tg_uri(uri), "{uri}");
        }

        for uri in [
            "https://t.me/glider_client",
            "https://www.t.me/glider_client",
            "https://t.me/s/glider_client/42",
            "https://www.telegram.me/mybot?start=payload",
            "http://telegram.dog/+qXFlDTUosFJhN2U0",
            "https://www.t.dog/glider_client",
        ] {
            assert!(is_telegram_uri(uri), "{uri}");
        }

        assert!(!is_telegram_uri("https://t.me/"));
        assert!(!is_telegram_uri("https://example.com"));
        assert!(!is_telegram_uri("file:///tmp/test.txt"));
    }

    #[test]
    fn normalizes_telegram_web_urls() {
        for (input, expected) in [
            ("https://t.me/glider_client", "https://t.me/glider_client"),
            (
                "https://www.t.me/glider_client/42",
                "https://t.me/glider_client/42",
            ),
            ("https://t.me/s/glider_client", "https://t.me/glider_client"),
            (
                "https://www.telegram.me/s/glider_client/42?single",
                "https://t.me/glider_client/42?single",
            ),
            (
                "http://telegram.dog/mybot?start=abc",
                "https://t.me/mybot?start=abc",
            ),
            (
                "https://t.me/share/url?url=https%3A%2F%2Fexample.com",
                "https://t.me/share/url?url=https%3A%2F%2Fexample.com",
            ),
            (
                "tg://resolve?domain=glider_client",
                "tg://resolve?domain=glider_client",
            ),
        ] {
            assert_eq!(normalize_telegram_uri(input), expected);
        }
    }

    #[test]
    fn identifies_preauth_uris() {
        assert!(is_preauth_telegram_uri(
            "tg://proxy?server=mt.example&port=443&secret=ee01"
        ));
        assert!(is_preauth_telegram_uri(
            "tg:socks?server=127.0.0.1&port=1080"
        ));
        assert!(is_preauth_telegram_uri(
            "https://www.t.me/proxy?server=mt.example&port=443&secret=ee01"
        ));
        assert!(is_preauth_telegram_uri("tg://login?code=12345"));
        assert!(is_preauth_telegram_uri("TG://LOGIN?code=54321"));
        assert!(!is_preauth_telegram_uri("tg://login?token=abc"));
        assert!(!is_preauth_telegram_uri(
            "tg://resolve?domain=glider_client"
        ));
        assert!(!is_preauth_telegram_uri("https://t.me/glider_client"));
    }

    #[test]
    fn parses_public_telegram_targets() {
        assert_eq!(
            public_telegram_target("https://t.me/example/42"),
            Some(("example".into(), Some(42)))
        );
        assert_eq!(
            public_telegram_target("https://www.t.me/s/example/42"),
            Some(("example".into(), Some(42)))
        );
        assert_eq!(
            public_telegram_target("tg://resolve?domain=example&post=7"),
            Some(("example".into(), Some(7)))
        );
        assert_eq!(
            public_telegram_target("tg:resolve?domain=example&post=7"),
            Some(("example".into(), Some(7)))
        );
        assert_eq!(public_telegram_target("https://t.me/+invite"), None);
        assert_eq!(
            public_telegram_target("https://t.me/addstickers/pack"),
            None
        );
        assert_eq!(public_telegram_target("https://t.me/addemoji/pack"), None);
        assert_eq!(public_telegram_target("https://t.me/proxy?server=a"), None);
        assert!(looks_like_message_link("https://t.me/c/123/456"));
        assert!(looks_like_message_link("https://t.me/example/42"));
        assert!(looks_like_message_link("https://www.t.me/s/example/42"));
        assert!(looks_like_message_link(
            "tg://privatepost?channel=123&post=456"
        ));
        assert!(!looks_like_message_link("https://t.me/example"));
        assert!(!looks_like_message_link("https://t.me/s/example"));
    }

    #[test]
    fn distinguishes_chat_invites_and_phone_numbers() {
        for (uri, expected) in [
            (
                "https://t.me/+qXFlDTUosFJhN2U0",
                "https://t.me/+qXFlDTUosFJhN2U0",
            ),
            (
                "https://www.t.me/+qXFlDTUosFJhN2U0",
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
                "tg:join?invite=qXFlDTUosFJhN2U0",
                "https://t.me/+qXFlDTUosFJhN2U0",
            ),
            (
                "TG://JOIN?invite=qXFlDTUosFJhN2U0",
                "https://t.me/+qXFlDTUosFJhN2U0",
            ),
            (
                "https://telegram.dog/+qXFlDTUosFJhN2U0?single",
                "https://t.me/+qXFlDTUosFJhN2U0",
            ),
        ] {
            assert_eq!(chat_invite_link_from_uri(uri).as_deref(), Some(expected));
            assert_eq!(phone_number_from_uri(uri), None);
        }

        assert_eq!(chat_invite_link_from_uri("https://t.me/publicchat"), None);
        assert_eq!(chat_invite_link_from_uri("https://t.me/+1234567890"), None);
        assert_eq!(
            phone_number_from_uri("https://t.me/+1234567890").as_deref(),
            Some("+1234567890")
        );
        assert_eq!(
            phone_number_from_uri("tg://resolve?phone=%2B1234567890").as_deref(),
            Some("+1234567890")
        );
    }

    #[test]
    fn parses_direct_targets_and_sticker_sets() {
        assert_eq!(
            direct_target_from_uri("tg://user?id=123456"),
            Some(DirectTarget::User {
                user_id: 123456,
                message_id: None,
            })
        );
        assert_eq!(
            direct_target_from_uri("tg:openmessage?user_id=123456&message_id=789"),
            Some(DirectTarget::User {
                user_id: 123456,
                message_id: Some(789),
            })
        );
        assert_eq!(
            direct_target_from_uri("TG://OPENMESSAGE?chat_id=-100123&message_id=42"),
            Some(DirectTarget::Chat {
                chat_id: -100123,
                message_id: Some(42),
            })
        );
        assert_eq!(direct_target_from_uri("tg://user?id=abc"), None);

        assert_eq!(
            sticker_set_name_from_uri("https://t.me/addstickers/Animals").as_deref(),
            Some("Animals")
        );
        assert_eq!(
            sticker_set_name_from_uri("https://www.t.me/addemoji/CustomSet").as_deref(),
            Some("CustomSet")
        );
        assert_eq!(
            sticker_set_name_from_uri("tg://addstickers?set=Animals").as_deref(),
            Some("Animals")
        );
    }

    #[test]
    fn validates_supported_uri_schemes() {
        for uri in [
            "https://t.me/example",
            "http://example.com",
            "tg://resolve?domain=example",
            "tg:resolve?domain=example",
            "mailto:test@example.com",
            "tel:+1234567890",
        ] {
            assert!(is_supported_uri(uri), "{uri}");
        }

        for uri in ["", "https", "https:", "javascript:alert(1)", "example.com"] {
            assert!(!is_supported_uri(uri), "{uri}");
        }
    }

    #[test]
    fn parses_proxy_links() {
        let socks =
            proxy_from_uri("tg://socks?server=127.0.0.1&port=1080&user=alice%40home&pass=s%3Dcret")
                .unwrap();
        assert_eq!(socks.server, "127.0.0.1");
        assert_eq!(socks.port, 1080);
        assert_eq!(
            socks.r#type,
            tdlib::enums::ProxyType::Socks5(tdlib::types::ProxyTypeSocks5 {
                username: "alice@home".into(),
                password: "s=cret".into(),
            })
        );

        let socks_http =
            proxy_from_uri("https://www.t.me/socks?server=proxy.example&port=1081").unwrap();
        assert_eq!(socks_http.server, "proxy.example");
        assert_eq!(socks_http.port, 1081);
        assert_eq!(
            socks_http.r#type,
            tdlib::enums::ProxyType::Socks5(tdlib::types::ProxyTypeSocks5 {
                username: String::new(),
                password: String::new(),
            })
        );

        let mtproto_hex =
            proxy_from_uri("https://t.me/proxy?server=mt.example&port=443&secret=EE010203")
                .unwrap();
        assert_eq!(mtproto_hex.server, "mt.example");
        assert_eq!(mtproto_hex.port, 443);
        assert_eq!(
            mtproto_hex.r#type,
            tdlib::enums::ProxyType::Mtproto(tdlib::types::ProxyTypeMtproto {
                secret: "ee010203".into(),
            })
        );

        let mtproto_b64 =
            proxy_from_uri("tg://proxy?server=mt.example&port=443&secret=7gECAw").unwrap();
        assert_eq!(
            mtproto_b64.r#type,
            tdlib::enums::ProxyType::Mtproto(tdlib::types::ProxyTypeMtproto {
                secret: "ee010203".into(),
            })
        );

        assert!(looks_like_proxy_uri(
            "tg://proxy?server=mt.example&port=443&secret=ee01"
        ));
        assert!(looks_like_proxy_uri(
            "tg:proxy?server=mt.example&port=443&secret=ee01"
        ));
        assert!(looks_like_proxy_uri(
            "https://t.me/socks?server=a&port=1080"
        ));
        assert!(looks_like_proxy_uri(
            "https://www.t.me/proxy?server=a&port=443&secret=ee01"
        ));
        assert!(!looks_like_proxy_uri("https://t.me/example"));
        assert!(proxy_from_uri("tg://socks?server=&port=1080").is_none());
        assert!(proxy_from_uri("tg://socks?server=1.2.3.4&port=0").is_none());
        assert!(proxy_from_uri("tg://proxy?server=1.2.3.4&port=443").is_none());
    }
}
