use std::net::{Ipv4Addr, SocketAddrV4};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use ed25519_dalek::{Signature, SigningKey};
use hkdf::Hkdf;
use human_money_core::crypto::{get_pubkey_from_user_id, sign_ed25519, verify_ed25519};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use subtle::ConstantTimeEq;
use url::Url;
use zeroize::{Zeroize, Zeroizing};

use crate::error::MarketError;

pub const MAX_PEER_FRAME_BYTES: usize = 5 * 1024 * 1024;
pub const MAX_PEER_RAW_PAYLOAD_BYTES: usize = 3 * 1024 * 1024;
pub const MAX_PEER_URI_BYTES: usize = 1024;
pub const MAX_PEER_ITEMS_PER_EXCHANGE: usize = 32;
pub const MAX_PEER_LABEL_CHARS: usize = 64;

const PEER_HKDF_DOMAIN: &[u8] = b"HUMOCO-LOCAL-PEER-V1";
const PEER_AUTH_TRANSCRIPT_PREFIX: &[u8] = b"HUMOCO-PEER-AUTH-V1\n";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeerRole {
    Host,
    Client,
}

impl PeerRole {
    fn direction_byte(self) -> u8 {
        match self {
            PeerRole::Host => 0x01,
            PeerRole::Client => 0x02,
        }
    }

    fn transcript_tag(self) -> &'static [u8] {
        match self {
            PeerRole::Host => b"host",
            PeerRole::Client => b"client",
        }
    }
}

/// Returns `true` strictly for RFC1918 private LAN IPv4 addresses
/// (`10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16`).
pub fn is_private_lan_ipv4(ip: Ipv4Addr) -> bool {
    let octets = ip.octets();
    match octets {
        [10, ..] => true,
        [172, second, ..] if (16..=31).contains(&second) => true,
        [192, 168, ..] => true,
        _ => false,
    }
}

/// Sanitizes a human-readable session/device label to a bounded single-line string.
pub fn sanitize_peer_label(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_PEER_LABEL_CHARS)
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        "HuMoCo".to_string()
    } else {
        trimmed.to_string()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedPeerConnectUri {
    pub addrs: Vec<SocketAddrV4>,
    pub host_epk: [u8; 32],
    pub token: [u8; 16],
    pub label: String,
}

/// Builds a compact `humoco://peer?...` one-time connect URI for QR or manual copy/paste.
/// Encodes `host_epk` (32 B -> 43 chars) and `token` (16 B -> 22 chars) as unpadded Base64url.
pub fn build_peer_connect_uri(
    addrs: &[SocketAddrV4],
    host_epk: &[u8; 32],
    token: &[u8; 16],
    label: &str,
) -> String {
    let addr_list = addrs
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let epk_b64 = URL_SAFE_NO_PAD.encode(host_epk);
    let tok_b64 = URL_SAFE_NO_PAD.encode(token);
    let clean_label = sanitize_peer_label(label);
    let mut url = Url::parse("humoco://peer").expect("static scheme URL is valid");
    url.query_pairs_mut()
        .append_pair("v", "1")
        .append_pair("addrs", &addr_list)
        .append_pair("epk", &epk_b64)
        .append_pair("tok", &tok_b64)
        .append_pair("label", &clean_label);
    url.to_string()
}

/// Parses a `humoco://peer?...` connect URI, accepting only RFC1918 LAN IPv4 addresses.
pub fn parse_peer_connect_uri(raw: &str) -> Result<ParsedPeerConnectUri, MarketError> {
    parse_peer_connect_uri_with_options(raw, false)
}

/// Parses a `humoco://peer?...` connect URI, optionally allowing `127.0.0.1` for local tests.
pub fn parse_peer_connect_uri_with_options(
    raw: &str,
    allow_loopback: bool,
) -> Result<ParsedPeerConnectUri, MarketError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_PEER_URI_BYTES {
        return Err(MarketError::Validation(
            "Peer connect URI is empty or exceeds maximum length".to_string(),
        ));
    }
    let parsed = Url::parse(trimmed)
        .map_err(|e| MarketError::Validation(format!("Invalid peer connect URI: {e}")))?;
    if !parsed.scheme().eq_ignore_ascii_case("humoco") {
        return Err(MarketError::Validation(
            "Peer connect URI must use humoco:// scheme".to_string(),
        ));
    }
    let host_part = parsed.host_str().unwrap_or("");
    let path_part = parsed.path().trim_matches('/');
    if !(host_part.eq_ignore_ascii_case("peer") && path_part.is_empty()) {
        return Err(MarketError::Validation(
            "Peer connect URI must target humoco://peer".to_string(),
        ));
    }

    let mut version: Option<String> = None;
    let mut addrs_raw: Option<String> = None;
    let mut epk_raw: Option<String> = None;
    let mut tok_raw: Option<String> = None;
    let mut label_raw: Option<String> = None;

    for (k, v) in parsed.query_pairs() {
        match k.as_ref() {
            "v" => version = Some(v.into_owned()),
            "addrs" => addrs_raw = Some(v.into_owned()),
            "epk" => epk_raw = Some(v.into_owned()),
            "tok" => tok_raw = Some(v.into_owned()),
            "label" => label_raw = Some(v.into_owned()),
            _ => {}
        }
    }

    if version.as_deref() != Some("1") {
        return Err(MarketError::Validation(
            "Unsupported peer connect URI version".to_string(),
        ));
    }

    let addrs_str = addrs_raw
        .as_deref()
        .ok_or_else(|| MarketError::Validation("Missing peer addrs parameter".to_string()))?;
    let mut addrs = Vec::new();
    for part in addrs_str
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if addrs.len() >= 8 {
            break;
        }
        let sock: SocketAddrV4 = part.parse().map_err(|_| {
            MarketError::Validation(format!("Invalid peer IPv4 socket address: {part}"))
        })?;
        if sock.port() == 0 {
            return Err(MarketError::Validation(
                "Peer address port must be non-zero".to_string(),
            ));
        }
        let ip = *sock.ip();
        let allowed = is_private_lan_ipv4(ip) || (allow_loopback && ip.is_loopback());
        if !allowed {
            return Err(MarketError::Validation(format!(
                "Rejected non-LAN peer IPv4 address: {ip}"
            )));
        }
        if !addrs.contains(&sock) {
            addrs.push(sock);
        }
    }
    if addrs.is_empty() {
        return Err(MarketError::Validation(
            "Peer connect URI contains no valid LAN addresses".to_string(),
        ));
    }

    let host_epk = decode_fixed_b64url::<32>(
        epk_raw
            .as_deref()
            .ok_or_else(|| MarketError::Validation("Missing peer epk parameter".to_string()))?,
        "epk",
    )?;
    let token = decode_fixed_b64url::<16>(
        tok_raw
            .as_deref()
            .ok_or_else(|| MarketError::Validation("Missing peer tok parameter".to_string()))?,
        "tok",
    )?;

    Ok(ParsedPeerConnectUri {
        addrs,
        host_epk,
        token,
        label: sanitize_peer_label(label_raw.as_deref().unwrap_or("HuMoCo")),
    })
}

fn decode_fixed_b64url<const N: usize>(raw: &str, field: &str) -> Result<[u8; N], MarketError> {
    let bytes = URL_SAFE_NO_PAD.decode(raw.trim().as_bytes()).map_err(|_| {
        MarketError::Validation(format!("Invalid base64url in peer field '{field}'"))
    })?;
    if bytes.len() != N {
        return Err(MarketError::Validation(format!(
            "Peer field '{field}' must be {N} bytes (got {})",
            bytes.len()
        )));
    }
    let mut out = [0u8; N];
    out.copy_from_slice(&bytes);
    Ok(out)
}

pub fn decode_fixed_hex<const N: usize>(raw: &str, field: &str) -> Result<[u8; N], MarketError> {
    let bytes = hex::decode(raw.trim())
        .map_err(|_| MarketError::Validation(format!("Invalid hex in peer field '{field}'")))?;
    if bytes.len() != N {
        return Err(MarketError::Validation(format!(
            "Peer field '{field}' must be {N} bytes (got {})",
            bytes.len()
        )));
    }
    let mut out = [0u8; N];
    out.copy_from_slice(&bytes);
    Ok(out)
}

pub struct PeerSessionKeys {
    pub tx_key: Zeroizing<[u8; 32]>,
    pub rx_key: Zeroizing<[u8; 32]>,
    pub sas_code: String,
}

/// Derives directional XChaCha20-Poly1305 session keys and a matching 6-digit SAS code
/// from the X25519 shared secret, both ephemeral public keys, and the 128-bit session token.
pub fn derive_peer_session_keys(
    role: PeerRole,
    shared_secret: &[u8; 32],
    host_epk: &[u8; 32],
    client_epk: &[u8; 32],
    token: &[u8; 16],
) -> Result<PeerSessionKeys, MarketError> {
    let mut salt = Vec::with_capacity(32 + 32 + 16);
    salt.extend_from_slice(host_epk);
    salt.extend_from_slice(client_epk);
    salt.extend_from_slice(token);

    let hk = Hkdf::<Sha256>::new(Some(&salt), shared_secret);
    let mut okm = Zeroizing::new([0u8; 68]);
    hk.expand(PEER_HKDF_DOMAIN, okm.as_mut())
        .map_err(|_| MarketError::Crypto("HKDF expansion failed for local peer".to_string()))?;

    let mut host_to_client = Zeroizing::new([0u8; 32]);
    let mut client_to_host = Zeroizing::new([0u8; 32]);
    host_to_client.copy_from_slice(&okm[0..32]);
    client_to_host.copy_from_slice(&okm[32..64]);

    let sas_raw = u32::from_be_bytes([okm[64], okm[65], okm[66], okm[67]]) % 1_000_000;
    let sas_code = format!("{sas_raw:06}");

    let (tx_key, rx_key) = match role {
        PeerRole::Host => (host_to_client, client_to_host),
        PeerRole::Client => (client_to_host, host_to_client),
    };

    Ok(PeerSessionKeys {
        tx_key,
        rx_key,
        sas_code,
    })
}

/// Stateful authenticated frame cipher with monotonic sequence numbers preventing replay/reordering.
pub struct PeerCipher {
    role: PeerRole,
    tx_key: [u8; 32],
    rx_key: [u8; 32],
    tx_seq: u64,
    rx_seq: u64,
}

impl Drop for PeerCipher {
    fn drop(&mut self) {
        self.tx_key.zeroize();
        self.rx_key.zeroize();
    }
}

impl PeerCipher {
    pub fn new(role: PeerRole, keys: PeerSessionKeys) -> Self {
        Self {
            role,
            tx_key: *keys.tx_key,
            rx_key: *keys.rx_key,
            tx_seq: 0,
            rx_seq: 0,
        }
    }

    fn peer_role(role: PeerRole) -> PeerRole {
        match role {
            PeerRole::Host => PeerRole::Client,
            PeerRole::Client => PeerRole::Host,
        }
    }

    fn make_nonce(sender_role: PeerRole, seq: u64) -> XNonce {
        let mut nonce = [0u8; 24];
        nonce[0..4].copy_from_slice(b"HMLP");
        nonce[4] = sender_role.direction_byte();
        nonce[16..24].copy_from_slice(&seq.to_be_bytes());
        *XNonce::from_slice(&nonce)
    }

    pub fn encrypt_frame(&mut self, plaintext: &[u8]) -> Result<Vec<u8>, MarketError> {
        if plaintext.len() > MAX_PEER_FRAME_BYTES {
            return Err(MarketError::PayloadTooLarge(
                "Outgoing peer frame exceeds 5 MiB limit".to_string(),
            ));
        }
        let seq = self.tx_seq;
        self.tx_seq = self
            .tx_seq
            .checked_add(1)
            .ok_or_else(|| MarketError::Crypto("Peer sequence overflow".to_string()))?;
        let cipher = XChaCha20Poly1305::new_from_slice(&self.tx_key)
            .map_err(|e| MarketError::Crypto(e.to_string()))?;
        let nonce = Self::make_nonce(self.role, seq);
        let aad = seq.to_be_bytes();
        cipher
            .encrypt(
                &nonce,
                Payload {
                    msg: plaintext,
                    aad: &aad,
                },
            )
            .map_err(|e| MarketError::Crypto(format!("Peer encrypt failed: {e}")))
    }

    pub fn decrypt_frame(&mut self, ciphertext: &[u8]) -> Result<Vec<u8>, MarketError> {
        if ciphertext.is_empty() || ciphertext.len() > MAX_PEER_FRAME_BYTES + 64 {
            return Err(MarketError::PayloadTooLarge(
                "Incoming peer frame size out of bounds".to_string(),
            ));
        }
        let seq = self.rx_seq;
        self.rx_seq = self
            .rx_seq
            .checked_add(1)
            .ok_or_else(|| MarketError::Crypto("Peer sequence overflow".to_string()))?;
        let cipher = XChaCha20Poly1305::new_from_slice(&self.rx_key)
            .map_err(|e| MarketError::Crypto(e.to_string()))?;
        let nonce = Self::make_nonce(Self::peer_role(self.role), seq);
        let aad = seq.to_be_bytes();
        cipher
            .decrypt(
                &nonce,
                Payload {
                    msg: ciphertext,
                    aad: &aad,
                },
            )
            .map_err(|_| MarketError::Crypto("Peer frame authentication failed".to_string()))
    }
}

fn build_auth_transcript(
    role: PeerRole,
    host_epk: &[u8; 32],
    client_epk: &[u8; 32],
    did: &str,
) -> Vec<u8> {
    let mut msg = Vec::with_capacity(128);
    msg.extend_from_slice(PEER_AUTH_TRANSCRIPT_PREFIX);
    msg.extend_from_slice(role.transcript_tag());
    msg.push(b'\n');
    msg.extend_from_slice(host_epk);
    msg.extend_from_slice(client_epk);
    msg.extend_from_slice(did.trim().as_bytes());
    msg
}

pub fn sign_peer_auth_transcript(
    signing_key: &SigningKey,
    role: PeerRole,
    host_epk: &[u8; 32],
    client_epk: &[u8; 32],
    did: &str,
) -> [u8; 64] {
    let msg = build_auth_transcript(role, host_epk, client_epk, did);
    sign_ed25519(signing_key, &msg).to_bytes()
}

pub fn verify_peer_auth_transcript(
    did: &str,
    role: PeerRole,
    host_epk: &[u8; 32],
    client_epk: &[u8; 32],
    sig_bytes: &[u8; 64],
) -> Result<(), MarketError> {
    let trimmed_did = did.trim();
    let pk = get_pubkey_from_user_id(trimmed_did)
        .map_err(|e| MarketError::Identity(format!("Invalid peer DID '{trimmed_did}': {e}")))?;
    let sig = Signature::from_bytes(sig_bytes);
    let msg = build_auth_transcript(role, host_epk, client_epk, trimmed_did);
    if !verify_ed25519(&pk, &msg, &sig) {
        return Err(MarketError::Crypto(
            "Peer Ed25519 transcript signature verification failed".to_string(),
        ));
    }
    Ok(())
}

/// Verifies a hex-encoded 16-byte session token in constant time.
pub fn verify_session_token_ct(expected: &[u8; 16], actual_hex: &str) -> Result<(), MarketError> {
    let actual = decode_fixed_hex::<16>(actual_hex, "token_hex")?;
    if !bool::from(expected.ct_eq(&actual)) {
        return Err(MarketError::Crypto(
            "Invalid local peer session token".to_string(),
        ));
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PeerHello {
    pub token_hex: Option<String>,
    pub did: String,
    pub display_name: String,
    pub sig_hex: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reject_reason: Option<String>,
}

mod base64_bytes {
    use base64::engine::general_purpose::STANDARD;
    use base64::Engine;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&STANDARD.encode(bytes))
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<Vec<u8>, D::Error>
    where
        D: Deserializer<'de>,
    {
        let encoded = String::deserialize(deserializer)?;
        STANDARD
            .decode(encoded.as_bytes())
            .map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PeerTransferItem {
    pub filename: String,
    pub kind: String,
    #[serde(with = "base64_bytes")]
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PeerPayloadEnvelope {
    pub items: Vec<PeerTransferItem>,
}

impl PeerPayloadEnvelope {
    pub fn validate(&self) -> Result<(), MarketError> {
        if self.items.len() > MAX_PEER_ITEMS_PER_EXCHANGE {
            return Err(MarketError::Validation(format!(
                "Too many items in peer exchange (max {MAX_PEER_ITEMS_PER_EXCHANGE})"
            )));
        }
        let mut total_bytes = 0usize;
        for item in &self.items {
            if item.filename.trim().is_empty() || item.filename.len() > 128 {
                return Err(MarketError::Validation(
                    "Invalid peer transfer item filename".to_string(),
                ));
            }
            if item.bytes.is_empty() {
                return Err(MarketError::Validation(format!(
                    "Peer transfer item '{}' is empty",
                    item.filename
                )));
            }
            total_bytes = total_bytes
                .checked_add(item.bytes.len())
                .ok_or_else(|| MarketError::PayloadTooLarge("Peer payload overflow".to_string()))?;
            if total_bytes > MAX_PEER_RAW_PAYLOAD_BYTES {
                return Err(MarketError::PayloadTooLarge(
                    "Combined peer payload exceeds 3 MiB limit".to_string(),
                ));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use human_money_core::crypto::{create_user_id, generate_ed25519_keypair_for_tests};
    use x25519_dalek::{EphemeralSecret, PublicKey};

    #[test]
    fn connect_uri_enforces_private_lan_ipv4_and_validates_fields() {
        let host_epk = [0x11u8; 32];
        let token = [0x22u8; 16];
        let addrs = vec![
            SocketAddrV4::new(Ipv4Addr::new(192, 168, 2, 194), 45123),
            SocketAddrV4::new(Ipv4Addr::new(10, 0, 0, 5), 45123),
        ];
        let uri = build_peer_connect_uri(&addrs, &host_epk, &token, "Alice\nPhone");
        let parsed_url = Url::parse(&uri).unwrap();
        let qp: std::collections::HashMap<_, _> = parsed_url.query_pairs().into_owned().collect();
        assert_eq!(
            qp["epk"].len(),
            43,
            "32 B epk must encode as 43-char base64url"
        );
        assert_eq!(
            qp["tok"].len(),
            22,
            "16 B tok must encode as 22-char base64url"
        );

        let parsed = parse_peer_connect_uri(&uri).unwrap();
        assert_eq!(parsed.addrs, addrs);
        assert_eq!(parsed.host_epk, host_epk);
        assert_eq!(parsed.token, token);
        assert_eq!(parsed.label, "AlicePhone");

        let epk_b64 = URL_SAFE_NO_PAD.encode(host_epk);
        let tok_b64 = URL_SAFE_NO_PAD.encode(token);

        // Reject public IPv4, loopback, link-local, zero port, wrong scheme, and legacy hex/bad lengths
        for bad_uri in [
            format!("humoco://peer?v=1&addrs=8.8.8.8:45123&epk={epk_b64}&tok={tok_b64}"),
            format!("humoco://peer?v=1&addrs=127.0.0.1:45123&epk={epk_b64}&tok={tok_b64}"),
            format!("humoco://peer?v=1&addrs=169.254.10.2:45123&epk={epk_b64}&tok={tok_b64}"),
            format!("humoco://peer?v=1&addrs=192.168.1.5:0&epk={epk_b64}&tok={tok_b64}"),
            format!("https://peer?v=1&addrs=192.168.1.5:45123&epk={epk_b64}&tok={tok_b64}"),
            format!(
                "humoco://peer?v=1&addrs=192.168.1.5:45123&epk={}&tok={}",
                hex::encode(host_epk),
                hex::encode(token)
            ),
            format!("humoco://peer?v=1&addrs=192.168.1.5:45123&epk=short&tok={tok_b64}"),
        ] {
            assert!(matches!(
                parse_peer_connect_uri(&bad_uri),
                Err(MarketError::Validation(_))
            ));
        }

        // Loopback is allowed only when explicitly opted in for local tests
        let loopback_uri = build_peer_connect_uri(
            &[SocketAddrV4::new(Ipv4Addr::LOCALHOST, 45123)],
            &host_epk,
            &token,
            "Local",
        );
        assert_eq!(
            parse_peer_connect_uri_with_options(&loopback_uri, true)
                .unwrap()
                .addrs,
            vec![SocketAddrV4::new(Ipv4Addr::LOCALHOST, 45123)]
        );
    }

    #[test]
    fn peer_transfer_item_uses_base64_and_supports_full_3mib_transfer_payload() {
        let small = PeerTransferItem {
            filename: "probe.transfer".to_string(),
            kind: "transfer".to_string(),
            bytes: b"hello-peer".to_vec(),
        };
        let json_val: serde_json::Value = serde_json::to_value(&small).unwrap();
        assert_eq!(
            json_val.get("bytes").and_then(|v| v.as_str()),
            Some("aGVsbG8tcGVlcg==")
        );
        let decoded_small: PeerTransferItem = serde_json::from_value(json_val).unwrap();
        assert_eq!(decoded_small, small);

        // Full 3 MiB raw .transfer payload must fit cleanly inside MAX_PEER_FRAME_BYTES (5 MiB)
        let raw_len = 3 * 1024 * 1024;
        let env = PeerPayloadEnvelope {
            items: vec![PeerTransferItem {
                filename: "large_payment.transfer".to_string(),
                kind: "transfer".to_string(),
                bytes: vec![0xA5u8; raw_len],
            }],
        };
        env.validate().unwrap();
        let encoded = serde_json::to_vec(&env).unwrap();
        assert!(
            encoded.len() < MAX_PEER_FRAME_BYTES,
            "3 MiB Base64 envelope ({}) must stay under 5 MiB frame limit ({})",
            encoded.len(),
            MAX_PEER_FRAME_BYTES
        );

        let shared = [0x42u8; 32];
        let host_epk = [0x11u8; 32];
        let client_epk = [0x22u8; 32];
        let token = [0x33u8; 16];
        let host_keys =
            derive_peer_session_keys(PeerRole::Host, &shared, &host_epk, &client_epk, &token)
                .unwrap();
        let client_keys =
            derive_peer_session_keys(PeerRole::Client, &shared, &host_epk, &client_epk, &token)
                .unwrap();
        let mut host_cipher = PeerCipher::new(PeerRole::Host, host_keys);
        let mut client_cipher = PeerCipher::new(PeerRole::Client, client_keys);

        let ct = host_cipher.encrypt_frame(&encoded).unwrap();
        let pt = client_cipher.decrypt_frame(&ct).unwrap();
        let roundtrip: PeerPayloadEnvelope = serde_json::from_slice(&pt).unwrap();
        assert_eq!(roundtrip.items[0].bytes.len(), raw_len);
        assert!(roundtrip.items[0].bytes.iter().all(|&b| b == 0xA5));

        // Exceeding 3 MiB raw limit must fail closed with PayloadTooLarge
        let oversized = PeerPayloadEnvelope {
            items: vec![PeerTransferItem {
                filename: "too_big.transfer".to_string(),
                kind: "transfer".to_string(),
                bytes: vec![0x01u8; MAX_PEER_RAW_PAYLOAD_BYTES + 1],
            }],
        };
        assert!(matches!(
            oversized.validate(),
            Err(MarketError::PayloadTooLarge(_))
        ));
    }

    #[test]
    fn peer_payload_envelope_enforces_item_count_and_filename_bounds() {
        let mk_item = |name: String| PeerTransferItem {
            filename: name,
            kind: "transfer".to_string(),
            bytes: vec![1u8],
        };
        let exact_max = PeerPayloadEnvelope {
            items: (0..MAX_PEER_ITEMS_PER_EXCHANGE)
                .map(|i| mk_item(format!("f{i}.hmcard")))
                .collect(),
        };
        exact_max.validate().unwrap();

        for extra in [1usize, 2] {
            let over = PeerPayloadEnvelope {
                items: (0..MAX_PEER_ITEMS_PER_EXCHANGE + extra)
                    .map(|i| mk_item(format!("f{i}.hmcard")))
                    .collect(),
            };
            assert!(matches!(over.validate(), Err(MarketError::Validation(_))));
        }

        let name_128 = PeerPayloadEnvelope {
            items: vec![mk_item("a".repeat(128))],
        };
        name_128.validate().unwrap();

        for bad_name in ["   ".to_string(), "a".repeat(129), "a".repeat(130)] {
            let bad = PeerPayloadEnvelope {
                items: vec![mk_item(bad_name)],
            };
            assert!(matches!(bad.validate(), Err(MarketError::Validation(_))));
        }
    }

    #[test]
    fn encrypted_handshake_authenticates_both_dids_and_rejects_tamper_or_wrong_token() {
        let (alice_pk, alice_sk) = generate_ed25519_keypair_for_tests(Some("peer-alice"));
        let alice_did = create_user_id(&alice_pk).unwrap();
        let (bob_pk, bob_sk) = generate_ed25519_keypair_for_tests(Some("peer-bob"));
        let bob_did = create_user_id(&bob_pk).unwrap();

        let host_esk = EphemeralSecret::random_from_rng(rand::thread_rng());
        let host_epk = *PublicKey::from(&host_esk).as_bytes();
        let client_esk = EphemeralSecret::random_from_rng(rand::thread_rng());
        let client_epk = *PublicKey::from(&client_esk).as_bytes();
        let token = [0x7Fu8; 16];

        let host_shared = *host_esk
            .diffie_hellman(&PublicKey::from(client_epk))
            .as_bytes();
        let client_shared = *client_esk
            .diffie_hellman(&PublicKey::from(host_epk))
            .as_bytes();
        assert_eq!(host_shared, client_shared);

        let host_keys =
            derive_peer_session_keys(PeerRole::Host, &host_shared, &host_epk, &client_epk, &token)
                .unwrap();
        let client_keys = derive_peer_session_keys(
            PeerRole::Client,
            &client_shared,
            &host_epk,
            &client_epk,
            &token,
        )
        .unwrap();
        assert_eq!(host_keys.sas_code, client_keys.sas_code);
        assert_eq!(host_keys.sas_code.len(), 6);

        let mut host_cipher = PeerCipher::new(PeerRole::Host, host_keys);
        let mut client_cipher = PeerCipher::new(PeerRole::Client, client_keys);

        // Client -> Host authenticated hello & payload
        let bob_sig =
            sign_peer_auth_transcript(&bob_sk, PeerRole::Client, &host_epk, &client_epk, &bob_did);
        let client_hello = PeerHello {
            token_hex: Some(hex::encode(token)),
            did: bob_did.clone(),
            display_name: "Bob".to_string(),
            sig_hex: hex::encode(bob_sig),
            reject_reason: None,
        };
        let ct_hello = client_cipher
            .encrypt_frame(&serde_json::to_vec(&client_hello).unwrap())
            .unwrap();
        let pt_hello: PeerHello =
            serde_json::from_slice(&host_cipher.decrypt_frame(&ct_hello).unwrap()).unwrap();
        verify_session_token_ct(&token, pt_hello.token_hex.as_deref().unwrap()).unwrap();
        let sig_arr = decode_fixed_hex::<64>(&pt_hello.sig_hex, "sig_hex").unwrap();
        verify_peer_auth_transcript(
            &pt_hello.did,
            PeerRole::Client,
            &host_epk,
            &client_epk,
            &sig_arr,
        )
        .unwrap();

        // Host -> Client authenticated hello
        let alice_sig = sign_peer_auth_transcript(
            &alice_sk,
            PeerRole::Host,
            &host_epk,
            &client_epk,
            &alice_did,
        );
        let alice_frame = host_cipher.encrypt_frame(b"from-host").unwrap();
        assert_eq!(
            client_cipher.decrypt_frame(&alice_frame).unwrap(),
            b"from-host"
        );

        // Wrong role or forged DID fails verification
        assert!(matches!(
            verify_peer_auth_transcript(
                &bob_did,
                PeerRole::Host,
                &host_epk,
                &client_epk,
                &alice_sig
            ),
            Err(MarketError::Crypto(_))
        ));

        // Wrong token fails constant-time check
        assert!(matches!(
            verify_session_token_ct(&token, &hex::encode([0x00u8; 16])),
            Err(MarketError::Crypto(_))
        ));

        // Tampered ciphertext fails AEAD authentication
        let mut tampered = host_cipher.encrypt_frame(b"secret").unwrap();
        tampered[0] ^= 0xFF;
        assert!(matches!(
            client_cipher.decrypt_frame(&tampered),
            Err(MarketError::Crypto(_))
        ));
    }
}
