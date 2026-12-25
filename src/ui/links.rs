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
    if is_telegram_uri(uri) {
        open_telegram_uri(widget.as_ref(), uri.to_owned());
    } else {
        open_external_uri(widget, uri);
    }
}

fn open_telegram_uri(widget: &gtk::Widget, uri: String) {
    let Some(session_view) = widget
        .ancestor(ui::Session::static_type())
        .and_downcast::<ui::Session>()
    else {
        open_external_uri(widget, &uri);
        return;
    };
    let Some(session) = session_view.model() else {
        return;
    };
    let client_id = session.client_().id();

    utils::spawn(clone!(
        #[weak(rename_to = obj)]
        widget,
        async move {
            if let Some(user_id) = telegram_user_id(&uri) {
                let _ = obj.activate_action("session.show-chat", Some(&user_id.to_variant()));
                return;
            }

            let internal_link =
                tdlib::functions::get_internal_link_type(uri.clone(), client_id).await;
            if let Ok(tdlib::enums::InternalLinkType::Proxy(info)) = &internal_link {
                match info.proxy.clone() {
                    Some(proxy) if ui::proxy_dialog_helpers::is_supported_proxy(&proxy) => {
                        ui::ProxyLinkDialog::show(&obj, &session.client_(), proxy);
                    }
                    _ => {
                        utils::show_toast(
                            &obj,
                            gettext("Only SOCKS5 and MTProto proxies are supported."),
                        );
                    }
                }
                return;
            }
            if looks_like_proxy_uri(&uri) {
                if let Some(proxy) = proxy_from_uri(&uri) {
                    ui::ProxyLinkDialog::show(&obj, &session.client_(), proxy);
                } else {
                    utils::show_toast(&obj, gettext("Invalid or unsupported proxy link."));
                }
                return;
            }

            let invite_link = match internal_link {
                Ok(tdlib::enums::InternalLinkType::ChatInvite(info)) => Some(info.invite_link),
                _ => chat_invite_link_from_uri(&uri),
            };
            if let Some(invite_link) = invite_link {
                open_chat_invite(&obj, &session, invite_link, uri.clone(), client_id).await;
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
                            open_external_uri(&obj, &uri);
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
                        let _ =
                            obj.activate_action("session.show-chat", Some(&chat.id.to_variant()));
                    } else {
                        open_external_uri(&obj, &uri);
                    }
                    return;
                }
            }

            open_external_uri(&obj, &uri);
        }
    ));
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
            utils::show_toast(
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
        utils::show_toast(
            widget,
            gettext("Paid subscription invite links are not supported."),
        );
        return;
    }

    let Some(parent) = widget.root().and_downcast::<gtk::Window>() else {
        open_external_uri(widget, &original_uri);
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
            utils::show_toast(widget, gettext("Join request sent."));
        }
        Ok(tdlib::enums::ChatJoinResult::GuardBotApprovalRequired(_)) => {
            utils::show_toast(
                widget,
                gettext("Additional approval is required to join this chat."),
            );
        }
        Ok(tdlib::enums::ChatJoinResult::Declined) => {
            utils::show_toast(widget, gettext("Your request to join was declined."));
        }
        Err(error) if error.message == "INVITE_REQUEST_SENT" => {
            utils::show_toast(widget, gettext("Join request sent."));
        }
        Err(error) => {
            utils::show_toast(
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
            utils::show_toast(
                widget,
                gettext_f("Failed to open chat: {error}", &[("error", &error.message)]),
            );
            return;
        }

        if !wait_for_chat(session, chat_id).await {
            log::warn!("Invited chat {chat_id} did not become available");
            utils::show_toast(widget, gettext("Failed to open chat."));
            return;
        }
    }

    let _ = widget.activate_action("session.show-chat", Some(&chat_id.to_variant()));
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
    if !is_supported_uri(uri) {
        let scheme = uri
            .split(':')
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        log::warn!("Refusing unsupported rich-text URI scheme: {scheme}");
        return;
    }

    let parent = widget.root().and_downcast::<gtk::Window>();
    gtk::UriLauncher::new(uri).launch(parent.as_ref(), gio::Cancellable::NONE, |result| {
        if let Err(error) = result {
            log::warn!("Failed to open rich-text link: {error}");
        }
    });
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

fn looks_like_proxy_uri(uri: &str) -> bool {
    let lower = uri.to_ascii_lowercase();
    if lower.starts_with("tg://proxy?") || lower.starts_with("tg://socks?") {
        return true;
    }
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
    let lower = uri.to_ascii_lowercase();
    let (kind, query) = if lower.starts_with("tg://") {
        let rest = &uri["tg://".len()..];
        let (path, query) = rest.split_once('?')?;
        (path.to_ascii_lowercase(), query)
    } else {
        let prefix = TELEGRAM_URL_PREFIXES
            .iter()
            .find(|prefix| lower.starts_with(**prefix))?;
        let rest = &uri[prefix.len()..];
        let (path, query) = rest.split_once('?')?;
        (path.trim_matches('/').to_ascii_lowercase(), query)
    };
    let query = query.split('#').next().unwrap_or(query);

    let server = percent_decode(&query_value(query, "server")?)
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
                .map(|v| percent_decode(v))
                .unwrap_or_default();
            let password = query_value(query, "pass")
                .map(|v| percent_decode(v))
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

    #[test]
    fn validates_supported_uri_schemes() {
        for uri in [
            "https://t.me/example",
            "http://example.com",
            "tg://resolve?domain=example",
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
            "https://t.me/socks?server=a&port=1080"
        ));
        assert!(!looks_like_proxy_uri("https://t.me/example"));
        assert!(proxy_from_uri("tg://socks?server=&port=1080").is_none());
        assert!(proxy_from_uri("tg://socks?server=1.2.3.4&port=0").is_none());
        assert!(proxy_from_uri("tg://proxy?server=1.2.3.4&port=443").is_none());
    }
}
