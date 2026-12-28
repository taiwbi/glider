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

pub(crate) fn open_link(widget: &impl IsA<gtk::Widget>, uri: &str) {
    let uri = uri.trim();
    if is_telegram_uri(uri) {
        if let Some(session_view) = resolve_session_view(widget.as_ref()) {
            open_telegram_uri_in_session(&session_view, uri.to_owned());
        } else if is_preauth_telegram_uri(uri) {
            if let Some((target_widget, client)) = resolve_active_client(widget.as_ref()) {
                open_preauth_telegram_uri(&target_widget, &client, uri.to_owned());
                return;
            }
            fallback_or_unsupported(widget.as_ref(), uri, None);
        } else {
            fallback_or_unsupported(widget.as_ref(), uri, None);
        }
    } else {
        open_external_uri(widget, uri);
    }
}

pub(crate) fn open_external_telegram_uri(session_view: &ui::Session, uri: String) {
    open_telegram_uri_in_session(session_view, uri);
}

pub(crate) fn is_preauth_telegram_uri(uri: &str) -> bool {
    looks_like_proxy_uri(uri) || auth_code_from_uri(uri).is_some()
}

pub(crate) fn open_preauth_telegram_uri(widget: &gtk::Widget, client: &model::Client, uri: String) {
    let client_id = client.id();

    utils::spawn(clone!(
        #[weak(rename_to = obj)]
        widget,
        #[weak]
        client,
        async move {
            let internal_link =
                tdlib::functions::get_internal_link_type(uri.clone(), client_id).await;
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

            if looks_like_proxy_uri(&uri) {
                if let Some(proxy) = proxy_from_uri(&uri) {
                    ui::ProxyLinkDialog::show(&obj, &client, proxy);
                } else {
                    show_toast(&obj, gettext("Invalid or unsupported proxy link."));
                }
                return;
            }

            if let Some(code) = auth_code_from_uri(&uri) {
                submit_auth_code(&obj, &client, code).await;
                return;
            }

            fallback_or_unsupported(&obj, &uri, None);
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

fn open_telegram_uri_in_session(session_view: &ui::Session, uri: String) {
    let Some(session) = session_view.model() else {
        return;
    };
    let client_id = session.client_().id();

    utils::spawn(clone!(
        #[weak(rename_to = obj)]
        session_view,
        async move {
            if let Some(user_id) = telegram_user_id(&uri) {
                obj.push_chat_by_id(user_id, None);
                return;
            }

            let internal_link =
                tdlib::functions::get_internal_link_type(uri.clone(), client_id).await;
            match internal_link {
                Ok(tdlib::enums::InternalLinkType::Proxy(info)) => {
                    show_proxy_from_internal_link(obj.upcast_ref(), &session.client_(), info.proxy);
                    return;
                }
                Ok(tdlib::enums::InternalLinkType::ChatInvite(info)) => {
                    open_chat_invite(obj.upcast_ref(), &session, info.invite_link, uri, client_id)
                        .await;
                    return;
                }
                Ok(tdlib::enums::InternalLinkType::ChatFolderInvite(info)) => {
                    open_chat_folder_invite(obj.upcast_ref(), info.invite_link, client_id).await;
                    return;
                }
                Ok(tdlib::enums::InternalLinkType::Message(info)) => {
                    if !open_message_link(&obj, &session, info.url, &uri, client_id).await {
                        fallback_or_unsupported(obj.upcast_ref(), &uri, None);
                    }
                    return;
                }
                Ok(tdlib::enums::InternalLinkType::PublicChat(info)) => {
                    open_public_chat(&obj, &session, info, &uri, client_id).await;
                    return;
                }
                Ok(tdlib::enums::InternalLinkType::BotStart(info)) => {
                    open_bot_start(&obj, &session, info, &uri, client_id).await;
                    return;
                }
                Ok(tdlib::enums::InternalLinkType::StickerSet(info)) => {
                    open_sticker_set(&obj, &session, info.sticker_set_name, client_id).await;
                    return;
                }
                Ok(tdlib::enums::InternalLinkType::UserPhoneNumber(info)) => {
                    open_user_phone_number(&obj, &session, info, &uri, client_id).await;
                    return;
                }
                Ok(tdlib::enums::InternalLinkType::UserToken(info)) => {
                    open_user_token(&obj, &session, info, &uri, client_id).await;
                    return;
                }
                Ok(tdlib::enums::InternalLinkType::BusinessChat(info)) => {
                    open_business_chat(&obj, &session, info.link_name, &uri, client_id).await;
                    return;
                }
                Ok(tdlib::enums::InternalLinkType::DirectMessagesChat(info)) => {
                    open_direct_messages_chat(
                        &obj,
                        &session,
                        info.channel_username,
                        &uri,
                        client_id,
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
                        fallback_or_unsupported(obj.upcast_ref(), &uri, None);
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
                    open_unknown_deep_link(obj.upcast_ref(), info.link, &uri, client_id).await;
                    return;
                }
                Ok(_) => {
                    fallback_or_unsupported(obj.upcast_ref(), &uri, None);
                    return;
                }
                Err(_) => {}
            }

            if looks_like_proxy_uri(&uri) {
                if let Some(proxy) = proxy_from_uri(&uri) {
                    ui::ProxyLinkDialog::show(&obj, &session.client_(), proxy);
                } else {
                    show_toast(&obj, gettext("Invalid or unsupported proxy link."));
                }
                return;
            }

            if let Some(invite_link) = chat_invite_link_from_uri(&uri) {
                open_chat_invite(obj.upcast_ref(), &session, invite_link, uri, client_id).await;
                return;
            }

            if looks_like_message_link(&uri)
                && open_message_link(&obj, &session, uri.clone(), &uri, client_id).await
            {
                return;
            }

            if let Some((username, message_id)) = public_telegram_target(&uri) {
                if let Ok(tdlib::enums::Chat::Chat(chat)) =
                    tdlib::functions::search_public_chat(username, client_id).await
                {
                    let chat_is_known = wait_for_chat(&session, chat.id).await;
                    if let Some(message_id) = message_id {
                        obj.show_message(chat.id, message_id);
                    } else if chat_is_known {
                        obj.push_chat_by_id(chat.id, None);
                    } else {
                        fallback_or_unsupported(obj.upcast_ref(), &uri, None);
                    }
                    return;
                }
            }

            fallback_or_unsupported(obj.upcast_ref(), &uri, None);
        }
    ));
}

async fn open_message_link(
    session_view: &ui::Session,
    session: &model::ClientStateSession,
    url: String,
    original_uri: &str,
    client_id: i32,
) -> bool {
    let info = match tdlib::functions::get_message_link_info(url, client_id).await {
        Ok(tdlib::enums::MessageLinkInfo::MessageLinkInfo(info)) => info,
        Err(error) => {
            log::warn!("Failed to resolve message link: {error:?}");
            if is_tg_uri(original_uri) {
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
        if is_tg_uri(original_uri) {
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

    if is_tg_uri(original_uri) {
        show_toast(session_view, gettext("Failed to open chat."));
        return true;
    }
    false
}

async fn open_public_chat(
    session_view: &ui::Session,
    session: &model::ClientStateSession,
    info: tdlib::types::InternalLinkTypePublicChat,
    original_uri: &str,
    client_id: i32,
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
                );
                return;
            }
        };

    if !wait_for_chat(session, chat.id).await {
        fallback_or_unsupported(
            session_view.upcast_ref(),
            original_uri,
            Some(gettext("Failed to open chat.")),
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
                set_chat_draft_text(chat.id, info.draft_text, client_id).await;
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
                );
                return;
            }
        };

    if !wait_for_chat(session, chat.id).await {
        fallback_or_unsupported(
            session_view.upcast_ref(),
            original_uri,
            Some(gettext("Failed to open chat.")),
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
        set_chat_draft_text(chat_id, draft_text, client_id).await;
    }

    open_chat_or_profile(session_view, session, chat_id, open_profile);
}

async fn open_business_chat(
    session_view: &ui::Session,
    session: &model::ClientStateSession,
    link_name: String,
    original_uri: &str,
    client_id: i32,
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
                );
                return;
            }
        };

    if !ensure_chat(session, info.chat_id, client_id).await {
        show_toast(session_view, gettext("Failed to open chat."));
        return;
    }

    if !info.text.text.is_empty() {
        set_chat_draft_formatted_text(info.chat_id, info.text, client_id).await;
    }

    session_view.push_chat_by_id(info.chat_id, None);
}

async fn open_direct_messages_chat(
    session_view: &ui::Session,
    session: &model::ClientStateSession,
    channel_username: String,
    original_uri: &str,
    client_id: i32,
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
                );
                return;
            }
        };

    if !wait_for_chat(session, chat.id).await {
        fallback_or_unsupported(
            session_view.upcast_ref(),
            original_uri,
            Some(gettext("Failed to open chat.")),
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
) {
    if let Ok(tdlib::enums::DeepLinkInfo::DeepLinkInfo(info)) =
        tdlib::functions::get_deep_link_info(link, client_id).await
    {
        if !info.text.text.is_empty() {
            show_toast(widget, info.text.text);
            return;
        }
    }

    fallback_or_unsupported(widget, original_uri, None);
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

async fn set_chat_draft_text(chat_id: i64, text: String, client_id: i32) {
    set_chat_draft_formatted_text(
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

    if let Err(error) =
        tdlib::functions::set_chat_draft_message(chat_id, None, Some(draft), client_id).await
    {
        log::warn!("Failed to set draft text from link for chat {chat_id}: {error:?}");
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
        fallback_or_unsupported(widget, &original_uri, None);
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

fn fallback_or_unsupported(widget: &gtk::Widget, uri: &str, message: Option<String>) {
    if is_tg_scheme(uri) {
        // Never send `tg:` URIs back through OpenURI / GtkUriLauncher because
        // Glider itself is a registered `x-scheme-handler/tg` handler.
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
    if is_tg_uri(uri) {
        return true;
    }
    let lower = uri.to_ascii_lowercase();
    TELEGRAM_URL_PREFIXES
        .iter()
        .any(|prefix| lower.starts_with(prefix))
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

fn chat_invite_link_from_uri(uri: &str) -> Option<String> {
    if let Some((action, query)) = parse_tg_uri(uri) {
        if action == "join" {
            let hash = query_value(query, "invite")?;
            return (!hash.is_empty()).then(|| format!("https://t.me/+{hash}"));
        }
        return None;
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
    let (action, query) = parse_tg_uri(uri)?;
    (action == "user")
        .then(|| query_value(query, "id")?.parse().ok())
        .flatten()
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
    if ["c", "join", "joinchat", "share", "addstickers", "addlist"]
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

fn looks_like_proxy_uri(uri: &str) -> bool {
    if let Some((action, query)) = parse_tg_uri(uri) {
        return matches!(action.as_str(), "proxy" | "socks") && !query.is_empty();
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
        .unwrap_or_default()
        .trim_matches('/');
    path.eq_ignore_ascii_case("proxy") || path.eq_ignore_ascii_case("socks")
}

fn proxy_from_uri(uri: &str) -> Option<tdlib::types::Proxy> {
    let (kind, query) = if let Some((action, query)) = parse_tg_uri(uri) {
        (action, query)
    } else {
        let lower = uri.to_ascii_lowercase();
        let prefix = TELEGRAM_URL_PREFIXES
            .iter()
            .find(|prefix| lower.starts_with(**prefix))?;
        let rest = &uri[prefix.len()..];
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

        assert!(is_telegram_uri("https://t.me/glider_client"));
        assert!(!is_telegram_uri("https://example.com"));
        assert!(!is_telegram_uri("file:///tmp/test.txt"));
    }

    #[test]
    fn identifies_preauth_uris() {
        assert!(is_preauth_telegram_uri(
            "tg://proxy?server=mt.example&port=443&secret=ee01"
        ));
        assert!(is_preauth_telegram_uri(
            "tg:socks?server=127.0.0.1&port=1080"
        ));
        assert!(is_preauth_telegram_uri("tg://login?code=12345"));
        assert!(is_preauth_telegram_uri("TG://LOGIN?code=54321"));
        assert!(!is_preauth_telegram_uri("tg://login?token=abc"));
        assert!(!is_preauth_telegram_uri(
            "tg://resolve?domain=glider_client"
        ));
    }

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
        assert_eq!(
            public_telegram_target("tg:resolve?domain=example&post=7"),
            Some(("example".into(), Some(7)))
        );
        assert_eq!(public_telegram_target("https://t.me/+invite"), None);
        assert!(looks_like_message_link("https://t.me/c/123/456"));
        assert!(looks_like_message_link("https://t.me/example/42"));
        assert!(looks_like_message_link(
            "tg://privatepost?channel=123&post=456"
        ));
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
        }

        assert_eq!(chat_invite_link_from_uri("https://t.me/publicchat"), None);
    }

    #[test]
    fn parses_telegram_user_ids() {
        assert_eq!(telegram_user_id("tg://user?id=123456"), Some(123456));
        assert_eq!(telegram_user_id("tg:user?id=123456"), Some(123456));
        assert_eq!(telegram_user_id("TG://USER?id=123456"), Some(123456));
        assert_eq!(telegram_user_id("tg://user?id=abc"), None);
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
            proxy_from_uri("https://t.me/socks?server=proxy.example&port=1081").unwrap();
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
        assert!(!looks_like_proxy_uri("https://t.me/example"));
        assert!(proxy_from_uri("tg://socks?server=&port=1080").is_none());
        assert!(proxy_from_uri("tg://socks?server=1.2.3.4&port=0").is_none());
        assert!(proxy_from_uri("tg://proxy?server=1.2.3.4&port=443").is_none());
    }
}
