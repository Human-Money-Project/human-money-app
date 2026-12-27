use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};

/// Canonical base URL for messenger-friendly, zero-knowledge share links.
pub const SHARE_LINK_BASE_URL: &str = "https://hmon.me";

/// Exact canonical host (lowercase) accepted on incoming web share links.
const SHARE_LINK_HOST: &str = "hmon.me";

/// Maximum unpadded base64url fragment length accepted BEFORE decoding.
pub const MAX_WEB_SHARE_FRAGMENT_CHARS: usize = 8_192;

/// Practical upper bound for messenger-safe share links (files/mailbox used beyond this).
pub const MAX_MESSENGER_SHARE_LINK_CHARS: usize = 2_000;

/// Exact 6-path allowlist published on `https://hmon.me`.
/// `kit` (master key!), `peer` (local RFC1918 LAN), and `card` (size/KISS) are strictly excluded.
pub const WEB_SHARE_LINK_TYPES: &[&str] = &[
    "contact",
    "pay",
    "sync",
    "cell",
    "recovery-req",
    "recovery-reply",
];

/// All 9 external `humoco://` URI types accepted locally by the app.
pub const ALL_EXTERNAL_HUMOCO_TYPES: &[&str] = &[
    "contact",
    "pay",
    "sync",
    "cell",
    "recovery-req",
    "recovery-reply",
    "kit",
    "card",
    "peer",
];

const GREETING_WORDS: &[&str] = &[
    "danke", "hallo", "bitte", "ciao", "ok", "lg", "mfg", "cheers", "thanks", "regards", "gruesse",
    "grüße",
];

pub fn is_web_share_link_type(kind: &str) -> bool {
    WEB_SHARE_LINK_TYPES.contains(&kind)
}

fn has_disallowed_control_or_bidi(s: &str) -> bool {
    s.chars().any(|c| {
        let code = c as u32;
        code <= 0x1F
            || code == 0x7F
            || (0x202A..=0x202E).contains(&code)
            || (0x2066..=0x2069).contains(&code)
    })
}

fn is_trailing_punct(c: char) -> bool {
    matches!(
        c,
        '.' | ','
            | ';'
            | ':'
            | '!'
            | '?'
            | ')'
            | ']'
            | '"'
            | '\''
            | '>'
            | '`'
            | '„'
            | '“'
            | '”'
            | '‚'
            | '‘'
            | '’'
            | '«'
            | '»'
            | '‹'
            | '›'
    )
}

fn is_boundary_before_scheme(prefix: &str) -> bool {
    match prefix.chars().next_back() {
        None => true,
        Some(c) => !c.is_ascii_alphanumeric() && !matches!(c, '/' | '.' | '_' | '-' | ':'),
    }
}

fn normalize_copied_text(raw: &str) -> String {
    raw.chars()
        .filter(|&c| !matches!(c, '\u{200B}' | '\u{200C}' | '\u{200D}' | '\u{FEFF}'))
        .map(|c| if c == '\u{00A0}' { ' ' } else { c })
        .collect()
}

fn is_wrapped_continuation_line(line: &str, prev_line_len: usize) -> bool {
    if line.is_empty() {
        return false;
    }
    let stripped = line.trim_end_matches(is_trailing_punct);
    if stripped.is_empty() {
        return false;
    }
    if !stripped.chars().all(|c| {
        c.is_ascii_alphanumeric()
            || matches!(
                c,
                '-' | '_' | '=' | '+' | '&' | '%' | '.' | ':' | '/' | '@' | '#' | '~'
            )
    }) {
        return false;
    }
    if (line.ends_with('!') || line.ends_with('?'))
        && stripped.len() < 32
        && stripped
            .chars()
            .all(|c| c.is_ascii_alphabetic() || c == '.')
    {
        return false;
    }
    if stripped.chars().all(|c| c.is_ascii_alphabetic()) {
        let lower = stripped.to_ascii_lowercase();
        if GREETING_WORDS.contains(&lower.as_str()) {
            return false;
        }
        let mut chars = stripped.chars();
        let is_capitalized = chars.next().is_some_and(|first| first.is_ascii_uppercase())
            && chars.all(|c| c.is_ascii_lowercase());
        if is_capitalized
            && stripped.len() >= 3
            && stripped.len() < 24
            && (line.ends_with('.')
                || line.ends_with(',')
                || line.ends_with(':')
                || line.ends_with(';')
                || prev_line_len < 48)
        {
            return false;
        }
        if stripped.len() < 16 && prev_line_len < 45 {
            return false;
        }
    }
    true
}

fn unwrap_from_index(cleaned: &str, start_idx: usize) -> String {
    let slice = &cleaned[start_idx..];
    let mut lines = slice.split('\n');
    let first = lines.next().unwrap_or("").trim();
    let mut joined = first.to_string();
    let mut prev_len = first.len();
    for raw_line in lines {
        let line = raw_line.trim_end_matches('\r').trim();
        if is_wrapped_continuation_line(line, prev_len) {
            joined.push_str(line);
            prev_len = line.len();
        } else {
            break;
        }
    }
    joined
}

fn strip_token_end(s: &str) -> &str {
    let cut = s
        .find(|c: char| {
            c.is_whitespace()
                || matches!(
                    c,
                    '"' | '\''
                        | '`'
                        | '<'
                        | '>'
                        | '„'
                        | '“'
                        | '”'
                        | '‚'
                        | '‘'
                        | '’'
                        | '«'
                        | '»'
                        | '‹'
                        | '›'
                )
        })
        .unwrap_or(s.len());
    s[..cut].trim_end_matches(is_trailing_punct)
}

fn is_strict_unpadded_base64url(raw: &str) -> bool {
    !raw.is_empty()
        && raw.len() <= MAX_WEB_SHARE_FRAGMENT_CHARS
        && raw.len() % 4 != 1
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn decode_strict_base64url_utf8(raw: &str) -> Option<String> {
    if !is_strict_unpadded_base64url(raw) {
        return None;
    }
    let decoded_bytes = URL_SAFE_NO_PAD.decode(raw.as_bytes()).ok()?;
    if decoded_bytes.is_empty() {
        return None;
    }
    let decoded = String::from_utf8(decoded_bytes).ok()?;
    if decoded.is_empty() || has_disallowed_control_or_bidi(&decoded) {
        return None;
    }
    Some(decoded)
}

fn parse_web_share_candidate(candidate: &str) -> Option<String> {
    // Reject non-https schemes, subdomains, prefix hosts, userinfo, and explicit ports.
    const HTTPS_PREFIX: &str = "https://";
    let rest = candidate
        .get(..HTTPS_PREFIX.len())
        .filter(|p| p.eq_ignore_ascii_case(HTTPS_PREFIX))
        .map(|_| &candidate[HTTPS_PREFIX.len()..])?;

    let host_end = rest.find('/')?;
    let authority = &rest[..host_end];
    if !authority.eq_ignore_ascii_case(SHARE_LINK_HOST) {
        return None;
    }

    let path_and_frag = &rest[host_end + 1..];
    // Reject any query string before '#'.
    let hash_pos = path_and_frag.find('#')?;
    let path = &path_and_frag[..hash_pos];
    if path.contains('?') || path.contains('/') {
        return None;
    }

    let kind = path.to_ascii_lowercase();
    if !is_web_share_link_type(&kind) {
        return None;
    }

    let fragment = &path_and_frag[hash_pos + 1..];
    if fragment.contains('#') || !is_strict_unpadded_base64url(fragment) {
        return None;
    }

    if kind == "recovery-reply" {
        if fragment.len() < 32 {
            return None;
        }
        // Reject invalid base64url bytes and double-wrapped "v=1&data=..." query strings.
        let raw_bytes = URL_SAFE_NO_PAD.decode(fragment.as_bytes()).ok()?;
        if raw_bytes.is_empty() {
            return None;
        }
        if let Ok(text) = std::str::from_utf8(&raw_bytes) {
            let lower = text.to_ascii_lowercase();
            if lower.starts_with("v=") && lower.contains("&data=") {
                return None;
            }
        }
        return Some(format!("humoco://recovery-reply?v=1&data={fragment}"));
    }

    let decoded_query = decode_strict_base64url_utf8(fragment)?;
    if !decoded_query.contains('=') {
        return None;
    }
    Some(format!("humoco://{kind}?{decoded_query}"))
}

fn find_web_share_link(cleaned: &str) -> Option<String> {
    let lower = cleaned.to_ascii_lowercase();
    let needle = format!("https://{SHARE_LINK_HOST}/");
    let mut offset = 0;
    while let Some(rel) = lower[offset..].find(&needle) {
        let abs = offset + rel;
        if is_boundary_before_scheme(&cleaned[..abs]) {
            let unwrapped = unwrap_from_index(cleaned, abs);
            let token = strip_token_end(&unwrapped);
            if let Some(canonical) = parse_web_share_candidate(token) {
                return Some(canonical);
            }
        }
        offset = abs + needle.len();
    }
    None
}

fn find_humoco_uri(cleaned: &str) -> Option<String> {
    let lower = cleaned.to_ascii_lowercase();
    let needle = "humoco://";
    let mut offset = 0;
    while let Some(rel) = lower[offset..].find(needle) {
        let abs = offset + rel;
        if is_boundary_before_scheme(&cleaned[..abs]) {
            let unwrapped = unwrap_from_index(cleaned, abs);
            let token = strip_token_end(&unwrapped);
            let after_scheme = &token[needle.len()..];
            let kind_end = after_scheme.find(['?', '#']).unwrap_or(after_scheme.len());
            let kind = after_scheme[..kind_end].to_ascii_lowercase();
            if ALL_EXTERNAL_HUMOCO_TYPES.contains(&kind.as_str()) {
                let canonical = if let Some(rest) = after_scheme.get(kind_end..) {
                    // Reject stray trailing fragment inside humoco:// URIs to match existing parser boundary.
                    let query_part = rest.split('#').next().unwrap_or(rest);
                    format!("humoco://{kind}{query_part}")
                } else {
                    format!("humoco://{kind}")
                };
                if !has_disallowed_control_or_bidi(&canonical) {
                    return Some(canonical);
                }
            }
        }
        offset = abs + needle.len();
    }
    None
}

/// Normalizes an incoming share link (or chat message containing one) into a canonical
/// `humoco://<typ>?...` URI.
///
/// Accepts:
/// - `https://hmon.me/<allowlisted-6-types>#<unpadded-base64url>` (fail-closed)
/// - `humoco://<external-9-types>?...` (full offline/fallback coexistence)
///
/// Strictly rejects `https://hmon.me/kit#...`, `/peer#...`, `/card#...`, non-HTTPS,
/// spoofed hosts/ports/userinfo, queries before `#`, invalid/padded/oversized base64url,
/// and control/bidi characters.
pub fn normalize_share_link(raw: &str) -> Option<String> {
    if raw.is_empty() {
        return None;
    }
    let cleaned = normalize_copied_text(raw);
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(web) = find_web_share_link(trimmed) {
        return Some(web);
    }
    find_humoco_uri(trimmed)
}

/// Wraps a canonical `humoco://<typ>?<query>` URI as a messenger-safe `https://hmon.me/<typ>#<payload>`
/// link for the 6 allowlisted types. Returns `None` for excluded types (`kit`, `peer`, `card`).
pub fn wrap_share_link(canonical_humoco_uri: &str) -> Option<String> {
    let trimmed = canonical_humoco_uri.trim();
    const HUMOCO_PREFIX: &str = "humoco://";
    let rest = trimmed
        .get(..HUMOCO_PREFIX.len())
        .filter(|p| p.eq_ignore_ascii_case(HUMOCO_PREFIX))
        .map(|_| &trimmed[HUMOCO_PREFIX.len()..])?;
    let q_pos = rest.find('?')?;
    let kind = rest[..q_pos].to_ascii_lowercase();
    if !is_web_share_link_type(&kind) {
        return None;
    }
    let query = &rest[q_pos + 1..];
    if query.is_empty() || query.contains('#') || has_disallowed_control_or_bidi(query) {
        return None;
    }

    if kind == "recovery-reply" {
        let mut version: Option<String> = None;
        let mut data: Option<String> = None;
        for (k, v) in url::form_urlencoded::parse(query.as_bytes()) {
            match k.as_ref() {
                "v" => {
                    if version.is_some() {
                        return None;
                    }
                    version = Some(v.into_owned());
                }
                "data" => {
                    if data.is_some() {
                        return None;
                    }
                    data = Some(v.into_owned());
                }
                _ => return None,
            }
        }
        if version.as_deref() != Some("1") {
            return None;
        }
        let data_b64 = data?;
        if !is_strict_unpadded_base64url(&data_b64) || data_b64.len() < 32 {
            return None;
        }
        let raw_bytes = URL_SAFE_NO_PAD.decode(data_b64.as_bytes()).ok()?;
        if raw_bytes.is_empty() {
            return None;
        }
        if let Ok(text) = std::str::from_utf8(&raw_bytes) {
            let lower = text.to_ascii_lowercase();
            if lower.starts_with("v=") && lower.contains("&data=") {
                return None;
            }
        }
        return Some(format!("{SHARE_LINK_BASE_URL}/recovery-reply#{data_b64}"));
    }

    let encoded = URL_SAFE_NO_PAD.encode(query.as_bytes());
    if encoded.len() > MAX_WEB_SHARE_FRAGMENT_CHARS {
        return None;
    }
    Some(format!("{SHARE_LINK_BASE_URL}/{kind}#{encoded}"))
}

/// Selects the optimal URI for local QR rendering: prefers `https://hmon.me/<typ>#<payload>`
/// when it fits within `max_qr_bytes` (so standard phone cameras open the app directly),
/// falling back to the compact `humoco://<typ>?...` URI otherwise.
pub fn select_qr_share_uri(canonical_humoco_uri: &str, max_qr_bytes: usize) -> String {
    if let Some(web) = wrap_share_link(canonical_humoco_uri) {
        if web.len() <= max_qr_bytes {
            return web;
        }
    }
    canonical_humoco_uri.to_string()
}
