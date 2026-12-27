use humoco_market::{
    normalize_share_link, select_qr_share_uri, wrap_share_link, MAX_SCREEN_QR_BYTES,
    SHARE_LINK_BASE_URL, WEB_SHARE_LINK_TYPES,
};
use serde::Deserialize;

#[derive(Debug, Deserialize)]
struct ValidRoundtripVector {
    name: String,
    kind: String,
    canonical_humoco_uri: String,
    web_share_uri: String,
}

#[derive(Debug, Deserialize)]
struct EmbeddedChatVector {
    name: String,
    input: String,
    expected_canonical: String,
}

#[derive(Debug, Deserialize)]
struct RejectVector {
    name: String,
    input: String,
}

#[derive(Debug, Deserialize)]
struct VectorFile {
    base_url: String,
    allowed_types: Vec<String>,
    valid_roundtrips: Vec<ValidRoundtripVector>,
    embedded_chat_cases: Vec<EmbeddedChatVector>,
    reject_cases: Vec<RejectVector>,
}

fn load_vectors() -> VectorFile {
    let raw = include_str!("fixtures/share_link_vectors.json");
    serde_json::from_str(raw).expect("valid share_link_vectors.json")
}

#[test]
fn shared_vectors_roundtrip_and_allowlist_parity() {
    let vectors = load_vectors();
    assert_eq!(SHARE_LINK_BASE_URL, vectors.base_url);
    let rust_types: Vec<String> = WEB_SHARE_LINK_TYPES
        .iter()
        .map(|s| (*s).to_string())
        .collect();
    assert_eq!(rust_types, vectors.allowed_types);

    for v in &vectors.valid_roundtrips {
        let normalized = normalize_share_link(&v.web_share_uri)
            .unwrap_or_else(|| panic!("expected valid normalize for {}", v.name));
        assert_eq!(
            normalized, v.canonical_humoco_uri,
            "normalize mismatch for {} ({})",
            v.name, v.kind
        );

        let wrapped = wrap_share_link(&v.canonical_humoco_uri)
            .unwrap_or_else(|| panic!("expected valid wrap for {}", v.name));
        assert_eq!(
            wrapped, v.web_share_uri,
            "wrap mismatch for {} ({})",
            v.name, v.kind
        );
    }
}

#[test]
fn shared_vectors_embedded_chat_extraction() {
    let vectors = load_vectors();
    for v in &vectors.embedded_chat_cases {
        let normalized = normalize_share_link(&v.input)
            .unwrap_or_else(|| panic!("expected extraction for {}", v.name));
        assert_eq!(normalized, v.expected_canonical, "mismatch for {}", v.name);
    }
}

#[test]
fn shared_vectors_reject_invalid_and_excluded_links() {
    let vectors = load_vectors();
    for v in &vectors.reject_cases {
        let res = normalize_share_link(&v.input);
        assert_eq!(
            res, None,
            "expected rejection for {}, got {:?}",
            v.name, res
        );
    }
}

#[test]
fn wrap_rejects_excluded_types_and_select_qr_respects_boundary() {
    assert_eq!(
        wrap_share_link("humoco://kit?v=1&d=AQARIjNEVWZ3iJmqu8zd7v8A"),
        None
    );
    assert_eq!(
        wrap_share_link("humoco://peer?v=1&addrs=192.168.1.5:45123"),
        None
    );
    assert_eq!(wrap_share_link("humoco://card?c=hdr.payload.sig~"), None);
    assert_eq!(
        wrap_share_link(
            "humoco://recovery-reply?v=2&data=DDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDD"
        ),
        None
    );
    assert_eq!(
        wrap_share_link(
            "humoco://recovery-reply?v=1&v=1&data=DDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDD"
        ),
        None
    );

    let short_sync = "humoco://sync?url=https%3A%2F%2Fpostfach.example.org";
    let short_web = wrap_share_link(short_sync).unwrap();
    assert!(short_web.len() <= MAX_SCREEN_QR_BYTES);
    assert_eq!(
        select_qr_share_uri(short_sync, MAX_SCREEN_QR_BYTES),
        short_web
    );
    // Exact boundary: limit = web.len() uses web, limit = web.len() - 1 falls back to humoco://
    assert_eq!(select_qr_share_uri(short_sync, short_web.len()), short_web);
    assert_eq!(
        select_qr_share_uri(short_sync, short_web.len() - 1),
        short_sync
    );

    // Excluded kit ALWAYS stays humoco:// even when short enough for QR.
    let kit_uri = "humoco://kit?v=1&d=AQARIjNEVWZ3iJmqu8zd7v8A";
    assert_eq!(select_qr_share_uri(kit_uri, 850), kit_uri);
}

#[test]
fn wrapped_sd_jwt_card_uri_preserves_tilde_continuation_lines() {
    let jws = "eyJhbGciOiJFZERTQSJ9.eyJkaWQiOiJkaWQ6a2V5Ono2TWsifQ.sig";
    let disc = "WyJzYWx0IiwyLHsiayI6Im5hbWUifV0";
    let expected = format!("humoco://card?c={jws}~{disc}~");
    let wrapped = format!("Hallo,\nhumoco://card?c={jws}~\n{disc}~\nDanke!");
    assert_eq!(normalize_share_link(&wrapped), Some(expected));
}
