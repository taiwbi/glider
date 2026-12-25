use gettextrs::gettext;

use crate::i18n::gettext_f;

pub(crate) fn validate_port(raw: &str) -> Option<i32> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let port: u16 = trimmed.parse().ok()?;
    (port > 0).then_some(i32::from(port))
}

pub(crate) fn normalize_mtproto_secret(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    if trimmed.len() % 2 == 0 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Some(trimmed.to_ascii_lowercase());
    }

    let bytes = decode_base64_any(trimmed)?;
    if bytes.is_empty() {
        return None;
    }
    Some(to_hex_lower(&bytes))
}

fn decode_base64_any(input: &str) -> Option<Vec<u8>> {
    let unpadded = input.trim_end_matches('=');
    if unpadded.is_empty() || unpadded.len() % 4 == 1 {
        return None;
    }

    let mut out = Vec::with_capacity(unpadded.len() * 3 / 4);
    let mut buf: u32 = 0;
    let mut bits: u8 = 0;

    for byte in unpadded.bytes() {
        let val = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return None,
        };
        buf = (buf << 6) | u32::from(val);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xff) as u8);
        }
    }

    Some(out)
}

fn to_hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

pub(crate) fn format_ping_ms(seconds: f64) -> String {
    let ms = (seconds * 1000.0).max(0.0).round() as u64;
    gettext_f("{ms} ms", &[("ms", &ms.to_string())])
}

pub(crate) fn proxy_type_label(proxy_type: &tdlib::enums::ProxyType) -> String {
    match proxy_type {
        tdlib::enums::ProxyType::Socks5(_) => gettext("SOCKS5"),
        tdlib::enums::ProxyType::Mtproto(_) => gettext("MTProto"),
        tdlib::enums::ProxyType::Http(_) => gettext("HTTP"),
        tdlib::enums::ProxyType::Web(_) => gettext("Web"),
    }
}

pub(crate) fn proxy_display_title(proxy: &tdlib::types::Proxy) -> String {
    format!("{}:{}", proxy.server, proxy.port)
}

pub(crate) fn is_supported_proxy(proxy: &tdlib::types::Proxy) -> bool {
    matches!(
        proxy.r#type,
        tdlib::enums::ProxyType::Socks5(_) | tdlib::enums::ProxyType::Mtproto(_)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_ports() {
        assert_eq!(validate_port("1080"), Some(1080));
        assert_eq!(validate_port(" 443 "), Some(443));
        assert_eq!(validate_port("1"), Some(1));
        assert_eq!(validate_port("65535"), Some(65535));
        assert_eq!(validate_port("0"), None);
        assert_eq!(validate_port("65536"), None);
        assert_eq!(validate_port("-1"), None);
        assert_eq!(validate_port("abc"), None);
        assert_eq!(validate_port(""), None);
    }

    #[test]
    fn normalizes_mtproto_secrets() {
        assert_eq!(
            normalize_mtproto_secret("  AABBCCDDEE  ").as_deref(),
            Some("aabbccddee")
        );
        assert_eq!(
            normalize_mtproto_secret("0123456789ABCDEF").as_deref(),
            Some("0123456789abcdef")
        );
        // base64url of [0xee, 0x01, 0x02, 0x03] -> "7gECAw"
        assert_eq!(
            normalize_mtproto_secret("7gECAw").as_deref(),
            Some("ee010203")
        );
        // padded standard base64 of [0xde, 0xad, 0xbe, 0xef] -> "3q2+7w=="
        assert_eq!(
            normalize_mtproto_secret("3q2+7w==").as_deref(),
            Some("deadbeef")
        );
        // URL-safe variant of [0xde, 0xad, 0xbe, 0xef] -> "3q2-7w"
        assert_eq!(
            normalize_mtproto_secret("3q2-7w").as_deref(),
            Some("deadbeef")
        );
        assert_eq!(normalize_mtproto_secret(""), None);
        assert_eq!(normalize_mtproto_secret("   "), None);
        assert_eq!(normalize_mtproto_secret("12345"), None);
        assert_eq!(normalize_mtproto_secret("!!!invalid!!!"), None);
    }

    #[test]
    fn formats_ping_duration() {
        assert_eq!(format_ping_ms(0.1424), "142 ms");
        assert_eq!(format_ping_ms(0.0001), "0 ms");
        assert_eq!(format_ping_ms(-0.5), "0 ms");
        assert_eq!(format_ping_ms(1.2346), "1235 ms");
    }
}
