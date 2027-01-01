use std::collections::{BTreeMap, BTreeSet};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use human_money_core::crypto::{create_user_id, get_pubkey_from_user_id};
use human_money_core::services::crypto::dh::{ed25519_pub_to_x25519, ed25519_sk_to_x25519_sk};
use human_money_core::ValidatedUserId;
use rand::{rngs::OsRng, RngCore};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use x25519_dalek::{PublicKey as X25519PublicKey, StaticSecret as X25519StaticSecret};
use zeroize::Zeroizing;

use crate::error::MarketError;
use crate::model::{DropDescriptor, MAX_AD_TITLE_CHARS, MAX_SKILL_TITLE_CHARS};

type HmacSha256 = Hmac<Sha256>;

pub const POST_SLOT_MAGIC: &[u8; 8] = b"HMPOST02";
pub const POST_SLOT_HEADER_BYTES: usize = 10;
pub const POST_ENTRY_HEADER_BYTES: usize = 76;
pub const DROP_POST_MAX_BYTES: usize = 524_288; // 512 KiB
pub const POST_TTL_SECS: u64 = 90 * 86_400; // 90 days (7_776_000 s)
pub const POST_ENVELOPE_SIG_DOMAIN: &[u8] = b"HUMOCO_POST_ENVELOPE_V1\0";

/// Wire size (76B header + ciphertext) of a single `PostBoxEntry`.
pub fn post_entry_wire_len(entry: &PostBoxEntry) -> usize {
    POST_ENTRY_HEADER_BYTES + entry.ciphertext.len()
}

/// Largest padded post box ciphertext that fits with 1-slot + 1-entry overhead inside `DROP_POST_MAX_BYTES`.
pub const POST_BOX_MAX_TIER_BYTES: usize =
    DROP_POST_MAX_BYTES - POST_SLOT_HEADER_BYTES - POST_ENTRY_HEADER_BYTES; // 524_202
pub const POST_BOX_TIERS: [usize; 5] = [4_096, 16_384, 65_536, 262_144, POST_BOX_MAX_TIER_BYTES];
const _: () = assert!(
    POST_SLOT_HEADER_BYTES + POST_ENTRY_HEADER_BYTES + POST_BOX_TIERS[POST_BOX_TIERS.len() - 1]
        <= DROP_POST_MAX_BYTES
);

pub const PAYLOAD_POST_RECEIPT_V1: &str = "post_delivery_receipt_v1";
pub const PAYLOAD_POSTBOX_UPDATE_V1: &str = "postbox_update_v1";
pub const PAYLOAD_MESSAGE_THREAD_START_V1: &str = "message_thread_start_v1";
pub const PAYLOAD_MESSAGE_THREAD_REPLY_V1: &str = "message_thread_reply_v1";
pub const PAYLOAD_PAYMENT_REQUEST_V1: &str = "humoco-payment-request-v1";
pub const PAYLOAD_RESOLUTION_ENDORSEMENT_V1: &str = "resolution_endorsement_v1";
pub const POSTBOX_NOTICE_SIG_DOMAIN: &[u8] = b"HUMOCO_POSTBOX_NOTICE_V1\0";
pub const MAX_POSTBOX_UPDATE_JSON_BYTES: usize = 4 * 1024;
pub const MAX_POSTBOX_NOTICE_FUTURE_SKEW_SECS: u64 = 300;
pub const POSTBOX_NOTICE_TTL_SECS: u64 = POST_TTL_SECS;
pub const MAX_RESOLUTION_ENDORSEMENT_JSON_BYTES: usize = 8 * 1024;
pub const MAX_PAYMENT_REQUEST_WOT_JWT_BYTES: usize = 48_000;
const MAX_PAYMENT_REQUEST_TEXT_CHARS: usize = 120;
const MAX_PAYMENT_REQUEST_NOTE_CHARS: usize = 500;
const MAX_PAYMENT_REQUEST_AMOUNT_CHARS: usize = 40;

pub const MAX_MESSAGE_CHARS: usize = 500;
pub const MAX_MESSAGES_PER_THREAD: usize = 200;
pub const MAX_STORED_THREADS: usize = 100;
pub const DEFAULT_MAX_OPEN_THREADS_PER_CONTEXT: usize = 20;
pub const MAX_MESSAGE_TRACKER_CONTEXTS: usize = 64;
const MAX_POST_ID_BYTES: usize = 128;
const MAX_SENDER_NAME_CHARS: usize = 128;
pub const MAX_RAW_MESSAGE_TEXT_BYTES: usize = 2_048;
const MAX_RAW_TITLE_BYTES: usize = 512;
const MAX_WOT_SYNC_JSON_BYTES: usize = 256 * 1024;

/// Derives a contributory X25519 shared secret between an Ed25519 signing key and a peer Ed25519 verifying key.
pub fn derive_post_shared_secret(
    my_ed_sk: &SigningKey,
    peer_ed_pk: &VerifyingKey,
) -> Result<[u8; 32], MarketError> {
    let my_x_sk = ed25519_sk_to_x25519_sk(my_ed_sk);
    let peer_x_pub = ed25519_pub_to_x25519(peer_ed_pk);
    let shared = my_x_sk.diffie_hellman(&peer_x_pub);
    if !shared.was_contributory() {
        return Err(MarketError::Crypto(
            "Non-contributory Diffie-Hellman exchange".to_string(),
        ));
    }
    let bytes = *shared.as_bytes();
    if bytes == [0u8; 32] {
        return Err(MarketError::Crypto("All-zero DH shared secret".to_string()));
    }
    Ok(bytes)
}

/// Computes the 16-byte recipient tag bound to the ephemeral X25519 keypair and recipient X25519 key.
pub fn compute_post_tag16(
    shared_secret: &[u8; 32],
    ephemeral_pk: &[u8; 32],
    recipient_x_pub: &[u8; 32],
    msg_nonce: &[u8; 24],
) -> [u8; 16] {
    let mut mac = <HmacSha256 as Mac>::new_from_slice(shared_secret)
        .expect("HMAC can accept key of any size");
    mac.update(b"humoco-post-tag-v1");
    mac.update(ephemeral_pk);
    mac.update(recipient_x_pub);
    mac.update(msg_nonce);
    let result = mac.finalize().into_bytes();
    let mut tag = [0u8; 16];
    tag.copy_from_slice(&result[0..16]);
    tag
}

/// Derives the outer box AEAD encryption key bound to the ephemeral X25519 keypair and recipient X25519 key.
pub fn derive_post_box_key(
    shared_secret: &[u8; 32],
    ephemeral_pk: &[u8; 32],
    recipient_x_pub: &[u8; 32],
    msg_nonce: &[u8; 24],
) -> Result<[u8; 32], MarketError> {
    let mut salt = [0u8; 64];
    salt[..32].copy_from_slice(ephemeral_pk);
    salt[32..].copy_from_slice(recipient_x_pub);
    let hkdf = Hkdf::<Sha256>::new(Some(&salt), shared_secret);
    let mut info = Vec::with_capacity(b"humoco-post-box-v1".len() + 24);
    info.extend_from_slice(b"humoco-post-box-v1");
    info.extend_from_slice(msg_nonce);
    let mut k_box = [0u8; 32];
    hkdf.expand(&info, &mut k_box)
        .map_err(|e| MarketError::Crypto(format!("HKDF expand failed: {}", e)))?;
    Ok(k_box)
}

/// Derives a personal 32-byte mailbox deposit ticket using the pairwise DH shared secret and recipient salt.
pub fn derive_personal_post_ticket(
    my_ed_sk: &SigningKey,
    peer_ed_pk: &VerifyingKey,
    peer_salt: &[u8; 16],
) -> Result<[u8; 32], MarketError> {
    let shared = Zeroizing::new(derive_post_shared_secret(my_ed_sk, peer_ed_pk)?);
    let mut mac =
        <HmacSha256 as Mac>::new_from_slice(&*shared).expect("HMAC can accept key of any size");
    mac.update(b"HUMOCO-POST-TICKET-V1");
    mac.update(peer_salt);
    let digest = mac.finalize().into_bytes();
    let mut ticket = [0u8; 32];
    ticket.copy_from_slice(&digest[..32]);
    Ok(ticket)
}

/// Computes the 16-byte one-way ACL hash of a raw personal ticket or open_token (`SHA-256(raw)[0..16]`).
pub fn hash_post_ticket_16(raw_ticket_bytes: &[u8]) -> [u8; 16] {
    let digest = Sha256::digest(raw_ticket_bytes);
    let mut out = [0u8; 16];
    out.copy_from_slice(&digest[..16]);
    out
}

/// Encodes a 16-byte mailbox `open_token` into compact 22-char unpadded base64url.
pub fn encode_open_token_b64(token: &[u8; 16]) -> String {
    URL_SAFE_NO_PAD.encode(token)
}

/// Decodes a strict 22-char unpadded base64url `open_token` into 16 raw bytes.
pub fn decode_open_token_b64(raw: &str) -> Result<[u8; 16], MarketError> {
    if raw.len() != 22 {
        return Err(MarketError::Validation(
            "open_token must be 22-char unpadded base64url".to_string(),
        ));
    }
    let decoded = URL_SAFE_NO_PAD
        .decode(raw.as_bytes())
        .map_err(|_| MarketError::Validation("Invalid open_token base64url".to_string()))?;
    decoded
        .try_into()
        .map_err(|_| MarketError::Validation("open_token must decode to 16 bytes".to_string()))
}

/// Encodes a 64-lowercase-hex `slot_id` into compact 43-char unpadded base64url for URIs/QRs.
pub fn encode_slot_id_b64(slot_id_hex64: &str) -> Result<String, MarketError> {
    if slot_id_hex64.len() != 64
        || !slot_id_hex64
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(MarketError::Validation(
            "slot_id must be 64 lowercase hex chars".to_string(),
        ));
    }
    let bytes = hex::decode(slot_id_hex64)
        .map_err(|_| MarketError::Validation("Invalid slot_id hex".to_string()))?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

/// Decodes a strict 43-char unpadded base64url `slot_id` back into 64 lowercase hex chars.
pub fn decode_slot_id_b64(raw: &str) -> Result<String, MarketError> {
    if raw.len() != 43 {
        return Err(MarketError::Validation(
            "slot_id base64url must be 43 chars".to_string(),
        ));
    }
    let decoded = URL_SAFE_NO_PAD
        .decode(raw.as_bytes())
        .map_err(|_| MarketError::Validation("Invalid slot_id base64url".to_string()))?;
    if decoded.len() != 32 {
        return Err(MarketError::Validation(
            "slot_id must decode to 32 bytes".to_string(),
        ));
    }
    Ok(hex::encode(decoded))
}

fn build_post_envelope_sign_bytes(
    sender_ed_pk: &VerifyingKey,
    recipient_ed_pk: &VerifyingKey,
    msg_id: &str,
    created_at: u64,
    reply_drops: &[DropDescriptor],
    reply_open_token_b64: Option<&str>,
    container_bytes: &[u8],
) -> Result<Vec<u8>, MarketError> {
    let mut out = Vec::new();
    out.extend_from_slice(POST_ENVELOPE_SIG_DOMAIN);
    out.extend_from_slice(sender_ed_pk.as_bytes());
    out.extend_from_slice(recipient_ed_pk.as_bytes());

    let msg_id_bytes = msg_id.as_bytes();
    out.extend_from_slice(&(msg_id_bytes.len() as u32).to_be_bytes());
    out.extend_from_slice(msg_id_bytes);
    out.extend_from_slice(&created_at.to_be_bytes());

    out.extend_from_slice(&(reply_drops.len() as u32).to_be_bytes());
    for drop_desc in reply_drops {
        for field in [
            &drop_desc.write_url,
            &drop_desc.read_url,
            &drop_desc.drop_pub,
        ] {
            let b = field.as_bytes();
            out.extend_from_slice(&(b.len() as u32).to_be_bytes());
            out.extend_from_slice(b);
        }
        match drop_desc.slot_id {
            Some(ref s) => {
                out.push(1);
                let sb = s.as_bytes();
                out.extend_from_slice(&(sb.len() as u32).to_be_bytes());
                out.extend_from_slice(sb);
            }
            None => out.push(0),
        }
    }

    match reply_open_token_b64 {
        Some(tok_b64) => {
            let tok = decode_open_token_b64(tok_b64)?;
            out.push(1);
            out.extend_from_slice(&tok);
        }
        None => out.push(0),
    }

    let container_hash = Sha256::digest(container_bytes);
    out.extend_from_slice(&container_hash);
    Ok(out)
}

/// Inner signed & recipient-bound plaintext structure encapsulated within a `PostBoxEntry`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PostEnvelope {
    pub msg_id: String,
    pub sender_did: String,
    pub recipient_did: String,
    pub created_at: u64,
    pub reply_drops: Vec<DropDescriptor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_open_token_b64: Option<String>,
    /// Raw serialized `SecureContainer` bytes (Base64-encoded on JSON wire; legacy byte arrays still accepted).
    #[serde(with = "base64_or_legacy_bytes")]
    pub container_bytes: Vec<u8>,
    pub sender_sig_b64: String,
}

impl PostEnvelope {
    /// Constructs and signs a `PostEnvelope` bound strictly to `(sender_did, recipient_ed_pk)`.
    #[allow(clippy::too_many_arguments)]
    pub fn new_signed(
        sender_ed_sk: &SigningKey,
        sender_did: impl Into<String>,
        recipient_ed_pk: &VerifyingKey,
        msg_id: impl Into<String>,
        created_at: u64,
        reply_drops: Vec<DropDescriptor>,
        reply_open_token: Option<[u8; 16]>,
        container_bytes: Vec<u8>,
    ) -> Result<Self, MarketError> {
        let sender_did = sender_did.into();
        let msg_id = msg_id.into();
        ValidatedUserId::parse(&sender_did)
            .map_err(|e| MarketError::Identity(format!("Invalid sender_did: {}", e)))?;
        let parsed_sender_pk = get_pubkey_from_user_id(&sender_did)
            .map_err(|e| MarketError::Identity(format!("Invalid sender_did pubkey: {}", e)))?;
        if parsed_sender_pk.as_bytes() != sender_ed_sk.verifying_key().as_bytes() {
            return Err(MarketError::Identity(
                "sender_did does not match signing key".to_string(),
            ));
        }

        let recipient_did = create_user_id(recipient_ed_pk)
            .map_err(|e| MarketError::Identity(format!("Failed to derive recipient_did: {}", e)))?;
        let reply_open_token_b64 = reply_open_token.as_ref().map(encode_open_token_b64);
        let sign_bytes = build_post_envelope_sign_bytes(
            &parsed_sender_pk,
            recipient_ed_pk,
            &msg_id,
            created_at,
            &reply_drops,
            reply_open_token_b64.as_deref(),
            &container_bytes,
        )?;
        let sig = sender_ed_sk.sign(&sign_bytes);
        let sender_sig_b64 = URL_SAFE_NO_PAD.encode(sig.to_bytes());

        Ok(Self {
            msg_id,
            sender_did,
            recipient_did,
            created_at,
            reply_drops,
            reply_open_token_b64,
            container_bytes,
            sender_sig_b64,
        })
    }
}

/// Verifies `PostEnvelope` sender DID, recipient binding, and inner Ed25519 signature strictly.
pub fn verify_post_envelope_signature(
    envelope: &PostEnvelope,
    expected_recipient_pk: &VerifyingKey,
) -> Result<VerifyingKey, MarketError> {
    ValidatedUserId::parse(&envelope.sender_did)
        .map_err(|e| MarketError::Identity(format!("Invalid sender_did in PostEnvelope: {}", e)))?;
    let sender_pk = get_pubkey_from_user_id(&envelope.sender_did)
        .map_err(|e| MarketError::Identity(format!("Invalid sender_did pubkey: {}", e)))?;

    ValidatedUserId::parse(&envelope.recipient_did).map_err(|e| {
        MarketError::Identity(format!("Invalid recipient_did in PostEnvelope: {}", e))
    })?;
    let envelope_recipient_pk = get_pubkey_from_user_id(&envelope.recipient_did)
        .map_err(|e| MarketError::Identity(format!("Invalid recipient_did pubkey: {}", e)))?;
    if envelope_recipient_pk.as_bytes() != expected_recipient_pk.as_bytes() {
        return Err(MarketError::Crypto(
            "PostEnvelope recipient_did binding mismatch".to_string(),
        ));
    }

    let sig_bytes = URL_SAFE_NO_PAD
        .decode(envelope.sender_sig_b64.as_bytes())
        .map_err(|_| MarketError::Crypto("Invalid sender_sig_b64 encoding".to_string()))?;
    let sig_arr: [u8; 64] = sig_bytes
        .try_into()
        .map_err(|_| MarketError::Crypto("Invalid sender_sig_b64 byte length".to_string()))?;
    let signature = Signature::from_bytes(&sig_arr);

    let sign_bytes = build_post_envelope_sign_bytes(
        &sender_pk,
        expected_recipient_pk,
        &envelope.msg_id,
        envelope.created_at,
        &envelope.reply_drops,
        envelope.reply_open_token_b64.as_deref(),
        &envelope.container_bytes,
    )?;
    sender_pk
        .verify_strict(&sign_bytes, &signature)
        .map_err(|_| {
            MarketError::Crypto("Invalid inner PostEnvelope sender signature".to_string())
        })?;
    Ok(sender_pk)
}

mod base64_bytes {
    use base64::engine::general_purpose::STANDARD;
    use base64::Engine as _;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&STANDARD.encode(bytes))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<u8>, D::Error> {
        let s = String::deserialize(deserializer)?;
        STANDARD.decode(s).map_err(serde::de::Error::custom)
    }
}

mod base64_or_legacy_bytes {
    use base64::engine::general_purpose::STANDARD;
    use base64::Engine as _;
    use serde::de::{self, SeqAccess, Visitor};
    use serde::{Deserializer, Serializer};
    use std::fmt;

    pub fn serialize<S: Serializer>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&STANDARD.encode(bytes))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<u8>, D::Error> {
        struct BytesOrLegacySeqVisitor;

        impl<'de> Visitor<'de> for BytesOrLegacySeqVisitor {
            type Value = Vec<u8>;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a base64 string or legacy byte array")
            }

            fn visit_str<E: de::Error>(self, value: &str) -> Result<Self::Value, E> {
                STANDARD.decode(value).map_err(de::Error::custom)
            }

            // TEMP-COMPAT(v0.13.1): remove before v1.0 — accept legacy JSON byte arrays in PostEnvelope.
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut out = Vec::new();
                while let Some(b) = seq.next_element::<u8>()? {
                    out.push(b);
                }
                Ok(out)
            }
        }

        deserializer.deserialize_any(BytesOrLegacySeqVisitor)
    }
}

/// Wire entry inside an `HMPOST02` deposit/inbox frame (76-byte header + ciphertext).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PostBoxEntry {
    pub ephemeral_pk: [u8; 32],
    pub msg_nonce: [u8; 24],
    pub tag16: [u8; 16],
    /// XChaCha20-Poly1305 ciphertext whose length is EXACTLY one of `POST_BOX_TIERS` (4096..=524202).
    #[serde(with = "base64_bytes")]
    pub ciphertext: Vec<u8>,
}

/// Serializes a single `PostBoxEntry` into raw wire bytes (`76B header + ciphertext`) for `POST ?post_deposit`.
pub fn encode_post_box_entry(entry: &PostBoxEntry) -> Result<Vec<u8>, MarketError> {
    if !POST_BOX_TIERS.contains(&entry.ciphertext.len()) {
        return Err(MarketError::Validation(format!(
            "Invalid post box ciphertext tier length: {}",
            entry.ciphertext.len()
        )));
    }
    let mut out = Vec::with_capacity(post_entry_wire_len(entry));
    out.extend_from_slice(&entry.ephemeral_pk);
    out.extend_from_slice(&entry.msg_nonce);
    out.extend_from_slice(&entry.tag16);
    out.extend_from_slice(&(entry.ciphertext.len() as u32).to_be_bytes());
    out.extend_from_slice(&entry.ciphertext);
    Ok(out)
}

/// Decodes and validates a single serialized `PostBoxEntry` wire frame.
pub fn decode_post_box_entry(raw: &[u8]) -> Result<PostBoxEntry, MarketError> {
    if raw.len() < POST_ENTRY_HEADER_BYTES {
        return Err(MarketError::Slot(format!(
            "PostBoxEntry shorter than {} bytes: {}",
            POST_ENTRY_HEADER_BYTES,
            raw.len()
        )));
    }
    let mut ephemeral_pk = [0u8; 32];
    ephemeral_pk.copy_from_slice(&raw[0..32]);
    let mut msg_nonce = [0u8; 24];
    msg_nonce.copy_from_slice(&raw[32..56]);
    let mut tag16 = [0u8; 16];
    tag16.copy_from_slice(&raw[56..72]);
    let ct_len = u32::from_be_bytes([raw[72], raw[73], raw[74], raw[75]]) as usize;
    if !POST_BOX_TIERS.contains(&ct_len) {
        return Err(MarketError::Slot(format!(
            "Invalid post box tier length {}",
            ct_len
        )));
    }
    if raw.len() != POST_ENTRY_HEADER_BYTES + ct_len {
        return Err(MarketError::Slot(format!(
            "PostBoxEntry length mismatch: expected {}, got {}",
            POST_ENTRY_HEADER_BYTES + ct_len,
            raw.len()
        )));
    }
    Ok(PostBoxEntry {
        ephemeral_pk,
        msg_nonce,
        tag16,
        ciphertext: raw[POST_ENTRY_HEADER_BYTES..].to_vec(),
    })
}

/// Encodes `PostBoxEntry` items into an `HMPOST02` container.
pub fn encode_post_inbox(entries: &[PostBoxEntry]) -> Result<Vec<u8>, MarketError> {
    if entries.len() > u16::MAX as usize {
        return Err(MarketError::PayloadTooLarge(
            "Too many entries for HMPOST02 u16 count".to_string(),
        ));
    }
    let mut out = Vec::with_capacity(
        POST_SLOT_HEADER_BYTES + entries.iter().map(post_entry_wire_len).sum::<usize>(),
    );
    out.extend_from_slice(POST_SLOT_MAGIC);
    out.extend_from_slice(&(entries.len() as u16).to_be_bytes());
    for entry in entries {
        out.extend_from_slice(&encode_post_box_entry(entry)?);
    }
    Ok(out)
}

/// Seals a verified signed `PostEnvelope` using a fresh ephemeral X25519 keypair into a padded `PostBoxEntry`.
pub fn seal_post_box(
    sender_ed_sk: &SigningKey,
    recipient_ed_pk: &VerifyingKey,
    envelope: &PostEnvelope,
) -> Result<PostBoxEntry, MarketError> {
    let env_sender_pk = verify_post_envelope_signature(envelope, recipient_ed_pk)?;
    if env_sender_pk.as_bytes() != sender_ed_sk.verifying_key().as_bytes() {
        return Err(MarketError::Identity(
            "seal_post_box sender_ed_sk does not match PostEnvelope.sender_did".to_string(),
        ));
    }

    let ephemeral_sk = X25519StaticSecret::random_from_rng(OsRng);
    let ephemeral_pk = X25519PublicKey::from(&ephemeral_sk);
    let ephemeral_pk_bytes = *ephemeral_pk.as_bytes();
    let recipient_x_pub = ed25519_pub_to_x25519(recipient_ed_pk);
    let shared = ephemeral_sk.diffie_hellman(&recipient_x_pub);
    if !shared.was_contributory() {
        return Err(MarketError::Crypto(
            "Non-contributory ephemeral Diffie-Hellman exchange".to_string(),
        ));
    }
    let shared_bytes = Zeroizing::new(*shared.as_bytes());
    if *shared_bytes == [0u8; 32] {
        return Err(MarketError::Crypto(
            "All-zero ephemeral DH shared secret".to_string(),
        ));
    }

    let mut msg_nonce = [0u8; 24];
    OsRng.fill_bytes(&mut msg_nonce);

    let tag16 = compute_post_tag16(
        &shared_bytes,
        &ephemeral_pk_bytes,
        recipient_x_pub.as_bytes(),
        &msg_nonce,
    );
    let k_box = Zeroizing::new(derive_post_box_key(
        &shared_bytes,
        &ephemeral_pk_bytes,
        recipient_x_pub.as_bytes(),
        &msg_nonce,
    )?);

    let envelope_json = Zeroizing::new(
        serde_json::to_vec(envelope).map_err(|e| MarketError::Serialization(e.to_string()))?,
    );

    let needed = 4 + envelope_json.len() + 16;
    let target_tier = POST_BOX_TIERS
        .iter()
        .copied()
        .find(|&t| needed <= t)
        .ok_or_else(|| {
            MarketError::PayloadTooLarge(format!(
                "Envelope size {} exceeds maximum post box tier {}",
                needed,
                POST_BOX_TIERS[POST_BOX_TIERS.len() - 1]
            ))
        })?;

    let plain_len = target_tier - 16;
    let mut padded_plaintext = Zeroizing::new(Vec::with_capacity(plain_len));
    padded_plaintext.extend_from_slice(&(envelope_json.len() as u32).to_be_bytes());
    padded_plaintext.extend_from_slice(&envelope_json);

    let start = padded_plaintext.len();
    padded_plaintext.resize(plain_len, 0);
    OsRng.fill_bytes(&mut padded_plaintext[start..]);

    let cipher = XChaCha20Poly1305::new_from_slice(&*k_box)
        .map_err(|e| MarketError::Crypto(e.to_string()))?;
    let nonce = XNonce::from_slice(&msg_nonce);
    let mut aad = [0u8; 48];
    aad[..32].copy_from_slice(&ephemeral_pk_bytes);
    aad[32..].copy_from_slice(&tag16);

    let payload = Payload {
        msg: &padded_plaintext,
        aad: &aad,
    };

    let ciphertext = cipher
        .encrypt(nonce, payload)
        .map_err(|e| MarketError::Crypto(e.to_string()))?;

    debug_assert_eq!(ciphertext.len(), target_tier);

    Ok(PostBoxEntry {
        ephemeral_pk: ephemeral_pk_bytes,
        msg_nonce,
        tag16,
        ciphertext,
    })
}

/// Attempts to open any ephemeral `PostBoxEntry` addressed to `recipient_ed_pk` in $O(1)$ without sender pre-lookup.
///
/// Rejects non-contributory/low-order points and mismatched tags silently as `Ok(None)`, then
/// verifies AEAD authentication (`aad = ephemeral_pk || tag16`), inner JSON schema, and strict
/// recipient-bound `PostEnvelope` sender signature.
pub fn try_open_post_box(
    recipient_ed_sk: &SigningKey,
    recipient_ed_pk: &VerifyingKey,
    entry: &PostBoxEntry,
) -> Result<Option<PostEnvelope>, MarketError> {
    if recipient_ed_sk.verifying_key().as_bytes() != recipient_ed_pk.as_bytes() {
        return Err(MarketError::Crypto(
            "recipient_ed_sk does not match recipient_ed_pk".to_string(),
        ));
    }

    let recipient_x_sk = ed25519_sk_to_x25519_sk(recipient_ed_sk);
    let recipient_x_pub = ed25519_pub_to_x25519(recipient_ed_pk);
    let eph_pub = X25519PublicKey::from(entry.ephemeral_pk);
    let shared = recipient_x_sk.diffie_hellman(&eph_pub);
    if !shared.was_contributory() {
        return Ok(None);
    }
    let shared_bytes = Zeroizing::new(*shared.as_bytes());
    if *shared_bytes == [0u8; 32] {
        return Ok(None);
    }

    let expected_tag16 = compute_post_tag16(
        &shared_bytes,
        &entry.ephemeral_pk,
        recipient_x_pub.as_bytes(),
        &entry.msg_nonce,
    );
    if !bool::from(expected_tag16.ct_eq(&entry.tag16)) {
        return Ok(None);
    }

    if !POST_BOX_TIERS.contains(&entry.ciphertext.len()) {
        return Err(MarketError::Slot(format!(
            "Invalid post box ciphertext tier length: {}",
            entry.ciphertext.len()
        )));
    }

    let k_box = Zeroizing::new(derive_post_box_key(
        &shared_bytes,
        &entry.ephemeral_pk,
        recipient_x_pub.as_bytes(),
        &entry.msg_nonce,
    )?);
    let cipher = XChaCha20Poly1305::new_from_slice(&*k_box)
        .map_err(|e| MarketError::Crypto(e.to_string()))?;
    let nonce = XNonce::from_slice(&entry.msg_nonce);
    let mut aad = [0u8; 48];
    aad[..32].copy_from_slice(&entry.ephemeral_pk);
    aad[32..].copy_from_slice(&entry.tag16);

    let payload = Payload {
        msg: &entry.ciphertext,
        aad: &aad,
    };

    let decrypted = Zeroizing::new(
        cipher
            .decrypt(nonce, payload)
            .map_err(|e| MarketError::Crypto(format!("AEAD authentication failed: {}", e)))?,
    );

    let inner_len =
        u32::from_be_bytes([decrypted[0], decrypted[1], decrypted[2], decrypted[3]]) as usize;
    if 4usize
        .checked_add(inner_len)
        .is_none_or(|end| end > decrypted.len())
    {
        return Err(MarketError::Slot(format!(
            "Invalid inner envelope length {} in post box decrypted length {}",
            inner_len,
            decrypted.len()
        )));
    }

    let envelope: PostEnvelope = serde_json::from_slice(&decrypted[4..4 + inner_len])
        .map_err(|e| MarketError::Serialization(e.to_string()))?;
    verify_post_envelope_signature(&envelope, recipient_ed_pk)?;

    Ok(Some(envelope))
}

/// Decodes and validates a binary `HMPOST02` inbox blob without panicking.
pub fn decode_post_slot(slot_bytes: &[u8]) -> Result<Vec<PostBoxEntry>, MarketError> {
    if slot_bytes.len() < POST_SLOT_HEADER_BYTES {
        return Err(MarketError::Slot(format!(
            "Post slot too short: {} bytes",
            slot_bytes.len()
        )));
    }

    if &slot_bytes[0..8] != POST_SLOT_MAGIC {
        if &slot_bytes[0..6] == b"HMPOST"
            && slot_bytes[6].is_ascii_digit()
            && slot_bytes[7].is_ascii_digit()
        {
            let ver = ((slot_bytes[6] - b'0') as u32) * 10 + ((slot_bytes[7] - b'0') as u32);
            if ver > 2 {
                return Err(MarketError::UnsupportedFutureFormat {
                    component: "PostSlot".to_string(),
                    found: ver,
                    max_supported: 2,
                });
            }
        }
        return Err(MarketError::Slot(
            "Invalid post slot magic header".to_string(),
        ));
    }

    let count = u16::from_be_bytes([slot_bytes[8], slot_bytes[9]]) as usize;
    let remaining = slot_bytes.len().saturating_sub(POST_SLOT_HEADER_BYTES);
    let min_entry_bytes = POST_ENTRY_HEADER_BYTES + POST_BOX_TIERS[0];
    let mut entries = Vec::with_capacity(count.min(remaining / min_entry_bytes));
    let mut offset = POST_SLOT_HEADER_BYTES;

    for i in 0..count {
        if offset + POST_ENTRY_HEADER_BYTES > slot_bytes.len() {
            return Err(MarketError::Slot(format!(
                "Truncated post box header at entry {}",
                i
            )));
        }

        let mut ephemeral_pk = [0u8; 32];
        ephemeral_pk.copy_from_slice(&slot_bytes[offset..offset + 32]);
        offset += 32;

        let mut msg_nonce = [0u8; 24];
        msg_nonce.copy_from_slice(&slot_bytes[offset..offset + 24]);
        offset += 24;

        let mut tag16 = [0u8; 16];
        tag16.copy_from_slice(&slot_bytes[offset..offset + 16]);
        offset += 16;

        let ct_len = u32::from_be_bytes([
            slot_bytes[offset],
            slot_bytes[offset + 1],
            slot_bytes[offset + 2],
            slot_bytes[offset + 3],
        ]) as usize;
        offset += 4;

        if !POST_BOX_TIERS.contains(&ct_len) {
            return Err(MarketError::Slot(format!(
                "Invalid post box tier length {} at entry {}",
                ct_len, i
            )));
        }

        if offset
            .checked_add(ct_len)
            .is_none_or(|end| end > slot_bytes.len())
        {
            return Err(MarketError::Slot(format!(
                "Truncated ciphertext for entry {}: expected {} bytes, have {}",
                i,
                ct_len,
                slot_bytes.len() - offset
            )));
        }

        let ciphertext = slot_bytes[offset..offset + ct_len].to_vec();
        offset += ct_len;

        entries.push(PostBoxEntry {
            ephemeral_pk,
            msg_nonce,
            tag16,
            ciphertext,
        });
    }

    if offset != slot_bytes.len() {
        return Err(MarketError::Slot(format!(
            "Trailing unexpected bytes in post slot: read {} / total {}",
            offset,
            slot_bytes.len()
        )));
    }

    Ok(entries)
}

/// Delivery receipt payload (§6.2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PostDeliveryReceipt {
    pub acknowledged_msg_id: String,
    pub acknowledged_tag16_hex: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bundle_id: Option<String>,
    pub received_at: u64,
}

pub fn validate_post_delivery_receipt(receipt: &PostDeliveryReceipt) -> Result<(), MarketError> {
    if receipt.acknowledged_msg_id.trim().is_empty()
        || receipt.acknowledged_msg_id.len() > MAX_POST_ID_BYTES
    {
        return Err(MarketError::Validation(format!(
            "acknowledged_msg_id must be non-empty and <= {} bytes",
            MAX_POST_ID_BYTES
        )));
    }
    if receipt.acknowledged_tag16_hex.len() != 32
        || !receipt
            .acknowledged_tag16_hex
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(MarketError::Validation(
            "acknowledged_tag16_hex must be a valid 32-lowercase-hex string".to_string(),
        ));
    }
    if let Some(ref bid) = receipt.bundle_id {
        if bid.trim().is_empty() || bid.len() > MAX_POST_ID_BYTES {
            return Err(MarketError::Validation(format!(
                "bundle_id must be non-empty and <= {} bytes",
                MAX_POST_ID_BYTES
            )));
        }
    }
    Ok(())
}

/// Asynchronous Web-of-Trust Handshake Assertion (§6.4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WotHandshakeAssertion {
    pub sender_did: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender_name: Option<String>,
    pub proposed_level: u8, // 1 only (level 0 stays strictly local)
    pub wot_sync_json: String,
    pub reply_requested: bool,
    pub created_at: u64,
}

pub fn validate_wot_handshake_assertion(
    assertion: &WotHandshakeAssertion,
) -> Result<(), MarketError> {
    if assertion.sender_did.trim().is_empty() {
        return Err(MarketError::Validation(
            "sender_did cannot be empty".to_string(),
        ));
    }
    human_money_core::ValidatedUserId::parse(&assertion.sender_did)
        .map_err(|e| MarketError::Identity(format!("Invalid sender_did: {}", e)))?;

    if let Some(ref name) = assertion.sender_name {
        if name.len() > MAX_RAW_TITLE_BYTES || name.chars().count() > MAX_SENDER_NAME_CHARS {
            return Err(MarketError::Validation(format!(
                "sender_name exceeds maximum length ({} chars / {} bytes)",
                MAX_SENDER_NAME_CHARS, MAX_RAW_TITLE_BYTES
            )));
        }
    }

    if assertion.proposed_level != 1 {
        return Err(MarketError::Validation(format!(
            "proposed_level must be 1, got {}",
            assertion.proposed_level
        )));
    }
    if assertion.wot_sync_json.trim().is_empty()
        || assertion.wot_sync_json.len() > MAX_WOT_SYNC_JSON_BYTES
    {
        return Err(MarketError::Validation(format!(
            "wot_sync_json must be non-empty and <= {} bytes",
            MAX_WOT_SYNC_JSON_BYTES
        )));
    }
    Ok(())
}

/// Context of an asynchronous message thread.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ThreadContext {
    Direct,
    Ad { ad_id: String, ad_title: String },
    Skill { skill_title: String },
}

impl<'de> serde::Deserialize<'de> for ThreadContext {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
        enum ThreadContextWire {
            Direct {},
            Ad { ad_id: String, ad_title: String },
            Skill { skill_title: String },
        }

        match ThreadContextWire::deserialize(deserializer)? {
            ThreadContextWire::Direct {} => Ok(Self::Direct),
            ThreadContextWire::Ad { ad_id, ad_title } => Ok(Self::Ad { ad_id, ad_title }),
            ThreadContextWire::Skill { skill_title } => Ok(Self::Skill { skill_title }),
        }
    }
}

impl ThreadContext {
    pub fn context_key(&self) -> String {
        match self {
            ThreadContext::Direct => "direct".to_string(),
            ThreadContext::Ad { ad_id, .. } => format!("ad:{}", ad_id),
            ThreadContext::Skill { skill_title } => {
                format!("skill:{}", skill_title.trim().to_lowercase())
            }
        }
    }
}

/// First message starting an asynchronous thread (`message_thread_start_v1`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MessageThreadStart {
    pub thread_id: String,
    pub context: ThreadContext,
    pub text: String, // strictly validated: 1..=500 chars!
    pub created_at: u64,
}

fn validate_post_id(id: &str, label: &str) -> Result<(), MarketError> {
    if id.trim().is_empty() || id.len() > MAX_POST_ID_BYTES || id.chars().any(char::is_control) {
        return Err(MarketError::Validation(format!(
            "{} must be non-empty, <= {} bytes, and free of control characters",
            label, MAX_POST_ID_BYTES
        )));
    }
    Ok(())
}

fn validate_message_text(text: &str) -> Result<(), MarketError> {
    if text.len() > MAX_RAW_MESSAGE_TEXT_BYTES {
        return Err(MarketError::Validation(format!(
            "text raw length exceeds {} bytes",
            MAX_RAW_MESSAGE_TEXT_BYTES
        )));
    }
    let msg_chars = text.trim().chars().count();
    if msg_chars == 0 {
        return Err(MarketError::Validation("text cannot be empty".to_string()));
    }
    if msg_chars > MAX_MESSAGE_CHARS {
        return Err(MarketError::Validation(format!(
            "text length {} exceeds MAX_MESSAGE_CHARS ({})",
            msg_chars, MAX_MESSAGE_CHARS
        )));
    }
    Ok(())
}

fn validate_context_title(title: &str, label: &str, max_chars: usize) -> Result<(), MarketError> {
    if title.len() > MAX_RAW_TITLE_BYTES || title.chars().any(char::is_control) {
        return Err(MarketError::Validation(format!(
            "{} exceeds {} raw bytes or contains control characters",
            label, MAX_RAW_TITLE_BYTES
        )));
    }
    let count = title.trim().chars().count();
    if count == 0 || count > max_chars {
        return Err(MarketError::Validation(format!(
            "{} length {} must be between 1 and {}",
            label, count, max_chars
        )));
    }
    Ok(())
}

pub fn validate_message_thread_start(start: &MessageThreadStart) -> Result<(), MarketError> {
    validate_post_id(&start.thread_id, "thread_id")?;
    match &start.context {
        ThreadContext::Direct => {}
        ThreadContext::Ad { ad_id, ad_title } => {
            if ad_id.len() != 16 || !ad_id.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')) {
                return Err(MarketError::Validation(format!(
                    "ad_id must be exactly 16 lowercase hex chars, got {}",
                    ad_id
                )));
            }
            validate_context_title(ad_title, "ad_title", MAX_AD_TITLE_CHARS)?;
        }
        ThreadContext::Skill { skill_title } => {
            validate_context_title(skill_title, "skill_title", MAX_SKILL_TITLE_CHARS)?;
        }
    }
    validate_message_text(&start.text)
}

/// Follow-up message within an existing asynchronous thread (`message_thread_reply_v1`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MessageThreadReply {
    pub thread_id: String,
    pub msg_id: String,
    pub text: String, // strictly validated: 1..=500 chars!
    pub created_at: u64,
}

pub fn validate_message_thread_reply(reply: &MessageThreadReply) -> Result<(), MarketError> {
    validate_post_id(&reply.thread_id, "thread_id")?;
    validate_post_id(&reply.msg_id, "msg_id")?;
    validate_message_text(&reply.text)
}

/// Rate-limit tracker for open message threads per context key.
///
/// Prevents spam by restricting open tracked threads to at most 1 per `(sender_pubkey_hex, context_key)`
/// and at most `max_per_context` (default 20) total per `context_key`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageRateTracker {
    pub max_per_context: usize,
    pub threads: BTreeMap<String, BTreeSet<String>>,
}

impl Default for MessageRateTracker {
    fn default() -> Self {
        Self {
            max_per_context: DEFAULT_MAX_OPEN_THREADS_PER_CONTEXT,
            threads: BTreeMap::new(),
        }
    }
}

impl MessageRateTracker {
    pub fn new(max_per_context: usize) -> Self {
        Self {
            max_per_context: if max_per_context == 0 {
                DEFAULT_MAX_OPEN_THREADS_PER_CONTEXT
            } else {
                max_per_context
            },
            threads: BTreeMap::new(),
        }
    }

    pub fn record_thread(
        &mut self,
        sender_pubkey_hex: &str,
        context_key: &str,
    ) -> Result<(), MarketError> {
        let sender = sender_pubkey_hex.trim().to_ascii_lowercase();
        let context = context_key.trim().to_string();
        if sender.is_empty() || context.is_empty() {
            return Err(MarketError::Validation(
                "Message rate tracker sender and context cannot be empty".to_string(),
            ));
        }
        if !self.threads.contains_key(&context)
            && self.threads.len() >= MAX_MESSAGE_TRACKER_CONTEXTS
        {
            return Err(MarketError::Validation(format!(
                "Message tracker reached maximum distinct contexts ({})",
                MAX_MESSAGE_TRACKER_CONTEXTS
            )));
        }

        let limit = if self.max_per_context == 0 {
            DEFAULT_MAX_OPEN_THREADS_PER_CONTEXT
        } else {
            self.max_per_context
        };
        let entry = self.threads.entry(context.clone()).or_default();

        if entry.contains(&sender) {
            return Err(MarketError::Validation(format!(
                "Sender {} already has an open tracked thread for context {}",
                sender, context
            )));
        }

        if entry.len() >= limit {
            return Err(MarketError::Validation(format!(
                "Context {} reached maximum open tracked threads ({})",
                context, limit
            )));
        }

        entry.insert(sender);
        Ok(())
    }

    pub fn resolve_thread(&mut self, sender_pubkey_hex: &str, context_key: &str) -> bool {
        let sender = sender_pubkey_hex.trim().to_ascii_lowercase();
        let context = context_key.trim();

        if let Some(set) = self.threads.get_mut(context) {
            let removed = set.remove(&sender);
            if set.is_empty() {
                self.threads.remove(context);
            }
            removed
        } else {
            false
        }
    }

    pub fn open_count(&self, context_key: &str) -> usize {
        self.threads
            .get(context_key.trim())
            .map(|s| s.len())
            .unwrap_or(0)
    }

    pub fn has_open_thread(&self, sender_pubkey_hex: &str, context_key: &str) -> bool {
        let sender = sender_pubkey_hex.trim().to_ascii_lowercase();
        self.threads
            .get(context_key.trim())
            .map(|s| s.contains(&sender))
            .unwrap_or(false)
    }
}

/// 1:1 PoST payment request payload (`PAYLOAD_PAYMENT_REQUEST_V1`) carrying optional ManualGeo
/// routing hints and an optional ephemeral `OwnListOnly` signed WoT list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PaymentRequestPostPayload {
    pub request_id: String,
    pub to: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub standard_uuid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub standard_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub amount: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_test: Option<bool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub geo: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub own_wot_list_sd_jwt: Option<String>,
}

pub fn validate_payment_request_post_payload(
    payload: &PaymentRequestPostPayload,
) -> Result<(), MarketError> {
    let req_id = payload.request_id.trim();
    if req_id.is_empty() || req_id.chars().count() > 64 || req_id.len() > MAX_POST_ID_BYTES {
        return Err(MarketError::Validation(
            "Payment request request_id must be non-empty and <= 64 chars".to_string(),
        ));
    }
    if payload.to.trim().is_empty() {
        return Err(MarketError::Validation(
            "Payment request `to` DID cannot be empty".to_string(),
        ));
    }
    human_money_core::ValidatedUserId::parse(payload.to.trim())
        .map_err(|e| MarketError::Identity(format!("Invalid payment request `to` DID: {}", e)))?;

    human_money_core::services::geo::validate_geo_list(&payload.geo)
        .map_err(|e| MarketError::Validation(format!("Invalid payment request geo: {}", e)))?;

    for (label, val) in [
        ("name", &payload.name),
        ("standard_uuid", &payload.standard_uuid),
        ("standard_name", &payload.standard_name),
        ("unit", &payload.unit),
    ] {
        if let Some(s) = val {
            if s.chars().count() > MAX_PAYMENT_REQUEST_TEXT_CHARS || s.len() > MAX_RAW_TITLE_BYTES {
                return Err(MarketError::Validation(format!(
                    "Payment request `{}` exceeds maximum length",
                    label
                )));
            }
        }
    }
    if let Some(ref amount) = payload.amount {
        if amount.chars().count() > MAX_PAYMENT_REQUEST_AMOUNT_CHARS || amount.len() > 64 {
            return Err(MarketError::Validation(
                "Payment request `amount` exceeds maximum length".to_string(),
            ));
        }
    }
    if let Some(ref note) = payload.note {
        if note.chars().count() > MAX_PAYMENT_REQUEST_NOTE_CHARS
            || note.len() > MAX_RAW_MESSAGE_TEXT_BYTES
        {
            return Err(MarketError::Validation(
                "Payment request `note` exceeds maximum length".to_string(),
            ));
        }
    }
    if let Some(ref jwt) = payload.own_wot_list_sd_jwt {
        if jwt.trim().is_empty() || jwt.len() > MAX_PAYMENT_REQUEST_WOT_JWT_BYTES {
            return Err(MarketError::Validation(format!(
                "Payment request `own_wot_list_sd_jwt` must be non-empty and <= {} bytes",
                MAX_PAYMENT_REQUEST_WOT_JWT_BYTES
            )));
        }
    }
    Ok(())
}

/// Self-signed postbox endpoint card authored by `owner_did` so direct contacts and 1-hop
/// mutual-WoT friends can forward it unchanged without forgery risk.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct SignedPostboxNotice {
    pub owner_did: String,
    pub drops: Vec<DropDescriptor>,
    pub updated_at: u64,
    pub valid_until: u64,
    pub sig_b64: String,
}

/// Wire payload for `postbox_update_v1` (shared by direct updates and 1-hop friend relays).
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct PostboxUpdateEnvelope {
    pub relayed: bool,
    pub notice: SignedPostboxNotice,
}

fn push_len_prefixed(buf: &mut Vec<u8>, bytes: &[u8]) {
    buf.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    buf.extend_from_slice(bytes);
}

fn postbox_notice_signing_bytes(
    owner_did: &str,
    drops: &[DropDescriptor],
    updated_at: u64,
    valid_until: u64,
) -> Vec<u8> {
    let mut out = Vec::with_capacity(256);
    out.extend_from_slice(POSTBOX_NOTICE_SIG_DOMAIN);
    push_len_prefixed(&mut out, owner_did.as_bytes());
    out.extend_from_slice(&updated_at.to_le_bytes());
    out.extend_from_slice(&valid_until.to_le_bytes());
    out.extend_from_slice(&(drops.len() as u32).to_le_bytes());
    for d in drops {
        push_len_prefixed(&mut out, d.write_url.as_bytes());
        push_len_prefixed(&mut out, d.read_url.as_bytes());
        push_len_prefixed(&mut out, d.drop_pub.as_bytes());
        push_len_prefixed(&mut out, d.slot_id.as_deref().unwrap_or("").as_bytes());
    }
    out
}

fn validate_postbox_notice_fields(notice: &SignedPostboxNotice) -> Result<VerifyingKey, MarketError> {
    let owner = ValidatedUserId::parse(&notice.owner_did)
        .map_err(|e| MarketError::Validation(format!("Invalid postbox notice owner_did: {}", e)))?;
    if notice.drops.is_empty() || notice.drops.len() > crate::model::MAX_CARD_DROPS {
        return Err(MarketError::Validation(format!(
            "Postbox notice must contain 1..={} drops, got {}",
            crate::model::MAX_CARD_DROPS,
            notice.drops.len()
        )));
    }
    for d in &notice.drops {
        if d.write_url.trim().is_empty() || d.read_url.trim().is_empty() {
            return Err(MarketError::Validation(
                "Postbox notice drop URLs must be non-empty".to_string(),
            ));
        }
        crate::parse_ed25519_pubkey_hex64(&d.drop_pub).map_err(|e| {
            MarketError::Validation(format!("Invalid postbox notice drop_pub: {}", e))
        })?;
        let slot_id = d
            .slot_id
            .as_deref()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                MarketError::Validation("Postbox notice drop must include slot_id".to_string())
            })?;
        crate::parse_ed25519_pubkey_hex64(slot_id).map_err(|e| {
            MarketError::Validation(format!("Invalid postbox notice slot_id: {}", e))
        })?;
    }
    if notice.updated_at == 0 || notice.valid_until <= notice.updated_at {
        return Err(MarketError::Validation(
            "Postbox notice timestamps must satisfy 0 < updated_at < valid_until".to_string(),
        ));
    }
    if notice.valid_until > notice.updated_at.saturating_add(POSTBOX_NOTICE_TTL_SECS) {
        return Err(MarketError::Validation(
            "Postbox notice validity window exceeds maximum TTL".to_string(),
        ));
    }
    Ok(*owner.public_key())
}

/// Signs a `SignedPostboxNotice` with `owner_sk` after validating key ownership and drop bounds.
pub fn sign_postbox_notice(
    owner_did: &str,
    owner_sk: &SigningKey,
    drops: Vec<DropDescriptor>,
    updated_at: u64,
    valid_until: u64,
) -> Result<SignedPostboxNotice, MarketError> {
    let mut notice = SignedPostboxNotice {
        owner_did: owner_did.to_string(),
        drops,
        updated_at,
        valid_until,
        sig_b64: String::new(),
    };
    let owner_pk = validate_postbox_notice_fields(&notice)?;
    if owner_sk.verifying_key() != owner_pk {
        return Err(MarketError::Crypto(
            "Signing key does not match postbox notice owner_did".to_string(),
        ));
    }
    let msg = postbox_notice_signing_bytes(
        &notice.owner_did,
        &notice.drops,
        notice.updated_at,
        notice.valid_until,
    );
    let sig = owner_sk.sign(&msg);
    notice.sig_b64 = URL_SAFE_NO_PAD.encode(sig.to_bytes());
    Ok(notice)
}

/// Validates structure, freshness window (bounded future skew + non-expired TTL), and Ed25519
/// signature of a `SignedPostboxNotice`.
pub fn validate_and_verify_postbox_notice(
    notice: &SignedPostboxNotice,
    now_secs: u64,
) -> Result<(), MarketError> {
    let owner_pk = validate_postbox_notice_fields(notice)?;
    if notice.updated_at > now_secs.saturating_add(MAX_POSTBOX_NOTICE_FUTURE_SKEW_SECS) {
        return Err(MarketError::Validation(
            "Postbox notice updated_at exceeds future clock skew limit".to_string(),
        ));
    }
    if notice.valid_until <= now_secs {
        return Err(MarketError::Validation(
            "Postbox notice has expired".to_string(),
        ));
    }
    let sig_bytes = URL_SAFE_NO_PAD
        .decode(notice.sig_b64.as_bytes())
        .map_err(|_| MarketError::Crypto("Invalid postbox notice signature encoding".to_string()))?;
    let sig_arr: [u8; 64] = sig_bytes
        .try_into()
        .map_err(|_| MarketError::Crypto("Postbox notice signature must be 64 bytes".to_string()))?;
    let sig = Signature::from_bytes(&sig_arr);
    let msg = postbox_notice_signing_bytes(
        &notice.owner_did,
        &notice.drops,
        notice.updated_at,
        notice.valid_until,
    );
    owner_pk
        .verify_strict(&msg, &sig)
        .map_err(|_| MarketError::Crypto("Postbox notice signature verification failed".to_string()))
}

#[cfg(test)]
mod payment_request_tests {
    use super::*;

    #[test]
    fn payment_request_post_payload_validation_enforces_geo_and_jwt_bounds() {
        let sk = SigningKey::from_bytes(&[7u8; 32]);
        let did = human_money_core::services::crypto::create_user_id(&sk.verifying_key())
            .expect("create did");

        let valid = PaymentRequestPostPayload {
            request_id: "req-1".to_string(),
            to: did.clone(),
            name: Some("Alice".to_string()),
            standard_uuid: Some("minuto-v1".to_string()),
            standard_name: Some("Minuto".to_string()),
            unit: Some("Min".to_string()),
            amount: Some("25.00".to_string()),
            note: Some("Coffee".to_string()),
            is_test: Some(false),
            geo: vec!["51.11:10.93:5".to_string(), "52.52:13.4:20".to_string()],
            own_wot_list_sd_jwt: Some("eyJ.eyJ.sig~disc".to_string()),
        };
        validate_payment_request_post_payload(&valid)
            .expect("valid payment request payload must pass");

        let mut legacy_geohash = valid.clone();
        legacy_geohash.geo = vec!["u0t8".to_string()];
        let err_geo = validate_payment_request_post_payload(&legacy_geohash).unwrap_err();
        assert!(matches!(err_geo, MarketError::Validation(_)));

        let mut bad_radius = valid.clone();
        bad_radius.geo = vec!["51.11:10.93:501".to_string()];
        assert!(matches!(
            validate_payment_request_post_payload(&bad_radius).unwrap_err(),
            MarketError::Validation(_)
        ));

        let mut dup_geo = valid.clone();
        dup_geo.geo = vec!["51.11:10.93:5".to_string(), "51.11:10.93:5".to_string()];
        assert!(matches!(
            validate_payment_request_post_payload(&dup_geo).unwrap_err(),
            MarketError::Validation(_)
        ));

        let mut oversized_jwt = valid.clone();
        oversized_jwt.own_wot_list_sd_jwt = Some("a".repeat(MAX_PAYMENT_REQUEST_WOT_JWT_BYTES + 1));
        assert!(matches!(
            validate_payment_request_post_payload(&oversized_jwt).unwrap_err(),
            MarketError::Validation(_)
        ));
    }

    #[test]
    fn post_box_entry_serializes_ciphertext_as_compact_base64_and_roundtrips() {
        let raw_len = POST_BOX_TIERS[0];
        let entry = PostBoxEntry {
            ephemeral_pk: [0x11; 32],
            msg_nonce: [0x22; 24],
            tag16: [0x33; 16],
            ciphertext: (0..raw_len).map(|i| (i % 251) as u8).collect(),
        };
        let json = serde_json::to_string(&entry).expect("serialize PostBoxEntry");
        let parsed_val: serde_json::Value = serde_json::from_str(&json).expect("parse json");
        assert!(
            parsed_val["ciphertext"].is_string(),
            "ciphertext must serialize as a base64 string, not an integer array"
        );
        // base64 adds ~33% overhead; integer arrays add ~257%.
        assert!(
            json.len() < raw_len * 2,
            "encoded PostBoxEntry JSON must stay compact (< 2x raw tier), got {}",
            json.len()
        );
        let decoded: PostBoxEntry =
            serde_json::from_str(&json).expect("deserialize PostBoxEntry");
        assert_eq!(decoded, entry);
    }

    #[test]
    fn signed_postbox_notice_enforces_sig_slot_id_and_time_bounds() {
        let sk = SigningKey::from_bytes(&[0x42u8; 32]);
        let wrong_sk = SigningKey::from_bytes(&[0x43u8; 32]);
        let did = create_user_id(&sk.verifying_key()).expect("create did");
        let drop_pub = hex::encode([0x11u8; 32]);
        let slot_id = hex::encode([0x22u8; 32]);
        let now = 1_760_000_000u64;
        let drops = vec![DropDescriptor {
            write_url: "https://post.example/sync.php".to_string(),
            read_url: "https://post.example/d".to_string(),
            drop_pub: drop_pub.clone(),
            slot_id: Some(slot_id),
        }];

        // Positive baseline: valid signed notice passes
        let notice =
            sign_postbox_notice(&did, &sk, drops.clone(), now, now + POSTBOX_NOTICE_TTL_SECS)
                .expect("sign valid notice");
        validate_and_verify_postbox_notice(&notice, now).expect("valid notice must verify");

        // Wrong signing key rejected
        let wrong_err =
            sign_postbox_notice(&did, &wrong_sk, drops.clone(), now, now + 3600).unwrap_err();
        assert!(matches!(wrong_err, MarketError::Crypto(_)));

        // Missing slot_id rejected
        let no_slot = vec![DropDescriptor {
            write_url: "https://post.example/sync.php".to_string(),
            read_url: "https://post.example/d".to_string(),
            drop_pub,
            slot_id: None,
        }];
        let slot_err = sign_postbox_notice(&did, &sk, no_slot, now, now + 3600).unwrap_err();
        assert!(matches!(slot_err, MarketError::Validation(_)));

        // Tampered write_url breaks signature verification
        let mut tampered = notice.clone();
        tampered.drops[0].write_url = "https://evil.example/sync.php".to_string();
        assert!(matches!(
            validate_and_verify_postbox_notice(&tampered, now).unwrap_err(),
            MarketError::Crypto(_)
        ));

        // Future skew > 300s rejected (prevents timestamp lockout)
        let future = sign_postbox_notice(
            &did,
            &sk,
            drops.clone(),
            now + MAX_POSTBOX_NOTICE_FUTURE_SKEW_SECS + 1,
            now + 7200,
        )
        .expect("sign future notice");
        assert!(matches!(
            validate_and_verify_postbox_notice(&future, now).unwrap_err(),
            MarketError::Validation(_)
        ));

        // Expired valid_until rejected
        assert!(matches!(
            validate_and_verify_postbox_notice(&notice, now + POSTBOX_NOTICE_TTL_SECS).unwrap_err(),
            MarketError::Validation(_)
        ));
    }

    #[test]
    fn post_envelope_serializes_container_bytes_as_base64_and_reads_legacy_seq() {
        let sender_sk = SigningKey::from_bytes(&[0x31; 32]);
        let recipient_sk = SigningKey::from_bytes(&[0x32; 32]);
        let sender_did = create_user_id(&sender_sk.verifying_key()).unwrap();
        let raw_payload = b"{\"schema_version\":1,\"c\":\"TransactionBundle\",\"ct\":\"abc\"}".to_vec();

        let env = PostEnvelope::new_signed(
            &sender_sk,
            sender_did,
            &recipient_sk.verifying_key(),
            "env-b64-1",
            1_760_000_000,
            vec![],
            None,
            raw_payload.clone(),
        )
        .expect("sign envelope");

        let json_val = serde_json::to_value(&env).expect("serialize envelope");
        assert!(
            json_val["container_bytes"].is_string(),
            "container_bytes must serialize as Base64 string, not byte array"
        );
        let decoded_b64: PostEnvelope =
            serde_json::from_value(json_val.clone()).expect("deserialize base64 envelope");
        assert_eq!(decoded_b64.container_bytes, raw_payload);
        verify_post_envelope_signature(&decoded_b64, &recipient_sk.verifying_key())
            .expect("signature verifies on base64 envelope");

        // Legacy byte-array representation must still deserialize and verify cleanly (TEMP-COMPAT v0.13.1).
        let mut legacy_val = json_val;
        legacy_val["container_bytes"] = serde_json::Value::Array(
            raw_payload
                .iter()
                .map(|b| serde_json::Value::Number((*b).into()))
                .collect(),
        );
        let decoded_legacy: PostEnvelope =
            serde_json::from_value(legacy_val).expect("deserialize legacy byte array");
        assert_eq!(decoded_legacy.container_bytes, raw_payload);
        verify_post_envelope_signature(&decoded_legacy, &recipient_sk.verifying_key())
            .expect("signature verifies on legacy byte array envelope");
    }
}
