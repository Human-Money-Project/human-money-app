use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use humoco_market::SignedDropHeaders;
use serde::{Deserialize, Serialize};

use super::http::{
    append_sync_query, apply_signed_headers, extract_etag, is_lower_hex_exact,
    read_response_bytes_bounded, read_response_json_bounded, send_sync_request,
};
use super::{
    SlotFetchResult, SyncClientError, SyncRevocationNotice, MAX_JSON_META_BODY_BYTES,
    MAX_POST_INBOX_BODY_BYTES,
};

async fn parse_revoked_410_error(resp: reqwest::Response, context: &str) -> SyncClientError {
    let bytes = read_response_bytes_bounded(resp, MAX_JSON_META_BODY_BYTES, context)
        .await
        .unwrap_or_default();
    let notice = serde_json::from_slice::<serde_json::Value>(&bytes)
        .ok()
        .and_then(|v| v.get("revocation").cloned())
        .and_then(|rv| serde_json::from_value::<SyncRevocationNotice>(rv).ok());
    SyncClientError::ServerRevoked {
        notice: notice.map(Box::new),
        context: context.to_string(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PostSaltResponse {
    pub salt: [u8; 16],
    pub max_entry_bytes: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PostDepositResponse {
    pub tag_hex: String,
    pub idempotent: bool,
    #[serde(default)]
    pub space_low: bool,
}

#[derive(Debug, Deserialize)]
struct WirePostSaltResponse {
    salt_b64: String,
    max_entry_bytes: usize,
}

#[derive(Debug, Deserialize)]
struct WirePostDepositResponse {
    tag: String,
    idempotent: bool,
    #[serde(default)]
    space_low: bool,
}

#[derive(Debug, Deserialize)]
struct WirePutPostAclResponse {
    ticket_hashes: usize,
    open_token_hashes: usize,
}

#[derive(Debug, Deserialize)]
struct WirePostAckResponse {
    acked: usize,
}

pub fn serialize_post_acl_body(
    salt: &[u8; 16],
    ticket_hashes: &[[u8; 16]],
    open_token_hashes: &[[u8; 16]],
) -> Result<String, SyncClientError> {
    serde_json::to_string(&serde_json::json!({
        "salt_b64": URL_SAFE_NO_PAD.encode(salt),
        "ticket_hashes_hex": ticket_hashes.iter().map(hex::encode).collect::<Vec<_>>(),
        "open_token_hashes_hex": open_token_hashes.iter().map(hex::encode).collect::<Vec<_>>(),
    }))
    .map_err(|e| SyncClientError::LocalValidation(format!("Failed to serialize post_acl: {}", e)))
}

pub async fn put_post_acl<F>(
    client: &reqwest::Client,
    write_url: &str,
    salt: &[u8; 16],
    ticket_hashes: &[[u8; 16]],
    open_token_hashes: &[[u8; 16]],
    mut sign_fn: F,
) -> Result<(usize, usize), SyncClientError>
where
    F: FnMut(&str, &str, &[u8]) -> Result<SignedDropHeaders, SyncClientError>,
{
    let url = append_sync_query(write_url, "post_acl")?;
    let body_json = serialize_post_acl_body(salt, ticket_hashes, open_token_hashes)?;
    let signed = sign_fn("PUT", "post_acl", body_json.as_bytes())?;

    let req = apply_signed_headers(client.put(&url), &signed)
        .header("Content-Type", "application/json")
        .body(body_json);
    let resp = req.send().await.map_err(|e| {
        SyncClientError::Transport(format!("Network error uploading post_acl: {}", e))
    })?;
    if resp.status().as_u16() == 410 {
        return Err(parse_revoked_410_error(resp, "uploading post_acl").await);
    }
    let ok = super::http::map_unexpected_status(resp, "uploading post_acl").await?;
    let parsed: WirePutPostAclResponse = read_response_json_bounded(
        ok,
        MAX_JSON_META_BODY_BYTES,
        "uploading post_acl",
        "Failed to parse post_acl response",
    )
    .await?;
    Ok((parsed.ticket_hashes, parsed.open_token_hashes))
}

pub async fn get_post_salt(
    client: &reqwest::Client,
    write_url: &str,
    slot_hex64: &str,
) -> Result<Option<PostSaltResponse>, SyncClientError> {
    if !is_lower_hex_exact(slot_hex64, 64) {
        return Err(SyncClientError::LocalValidation(format!(
            "Invalid slot hex64 '{}'",
            slot_hex64
        )));
    }
    let url = append_sync_query(write_url, &format!("post_salt&slot={}", slot_hex64))?;
    let resp = client.get(&url).send().await.map_err(|e| {
        SyncClientError::Transport(format!("Network error fetching post_salt: {}", e))
    })?;

    if resp.status().as_u16() == 404 {
        return Ok(None);
    }
    if resp.status().as_u16() == 410 {
        return Err(parse_revoked_410_error(resp, "fetching post_salt").await);
    }
    let ok = super::http::map_unexpected_status(resp, "fetching post_salt").await?;
    let parsed: WirePostSaltResponse = read_response_json_bounded(
        ok,
        MAX_JSON_META_BODY_BYTES,
        "fetching post_salt",
        "Failed to parse post_salt JSON",
    )
    .await?;
    if parsed.salt_b64.len() != 22 {
        return Err(SyncClientError::InvalidPayload(
            "salt_b64 must be 22-char base64url".to_string(),
        ));
    }
    let raw = URL_SAFE_NO_PAD
        .decode(parsed.salt_b64.as_bytes())
        .map_err(|_| SyncClientError::InvalidPayload("Invalid salt_b64".to_string()))?;
    let salt: [u8; 16] = raw.try_into().map_err(|_| {
        SyncClientError::InvalidPayload("salt_b64 must decode to 16 bytes".to_string())
    })?;
    Ok(Some(PostSaltResponse {
        salt,
        max_entry_bytes: parsed.max_entry_bytes,
    }))
}

pub async fn post_deposit(
    client: &reqwest::Client,
    write_url: &str,
    slot_hex64: &str,
    raw_ticket: &[u8],
    raw_entry: &[u8],
) -> Result<PostDepositResponse, SyncClientError> {
    if !is_lower_hex_exact(slot_hex64, 64) {
        return Err(SyncClientError::LocalValidation(format!(
            "Invalid slot hex64 '{}'",
            slot_hex64
        )));
    }
    if !(16..=64).contains(&raw_ticket.len()) {
        return Err(SyncClientError::LocalValidation(
            "raw_ticket must be 16..=64 bytes".to_string(),
        ));
    }
    let url = append_sync_query(write_url, &format!("post_deposit&slot={}", slot_hex64))?;
    let ticket_hdr = URL_SAFE_NO_PAD.encode(raw_ticket);
    let resp = client
        .post(&url)
        .header("X-Post-Ticket", ticket_hdr)
        .header("Content-Type", "application/octet-stream")
        .body(raw_entry.to_vec())
        .send()
        .await
        .map_err(|e| {
            SyncClientError::Transport(format!("Network error depositing post box: {}", e))
        })?;

    if resp.status().as_u16() == 410 {
        return Err(parse_revoked_410_error(resp, "depositing post entry").await);
    }
    let ok = super::http::map_unexpected_status(resp, "depositing post entry").await?;
    let parsed: WirePostDepositResponse = read_response_json_bounded(
        ok,
        MAX_JSON_META_BODY_BYTES,
        "depositing post entry",
        "Failed to parse post_deposit JSON",
    )
    .await?;
    Ok(PostDepositResponse {
        tag_hex: parsed.tag,
        idempotent: parsed.idempotent,
        space_low: parsed.space_low,
    })
}

pub async fn get_post_inbox<F>(
    client: &reqwest::Client,
    write_url: &str,
    if_none_match: Option<&str>,
    mut sign_fn: F,
) -> Result<SlotFetchResult, SyncClientError>
where
    F: FnMut(&str, &str, &[u8]) -> Result<SignedDropHeaders, SyncClientError>,
{
    let url = append_sync_query(write_url, "post_inbox")?;
    let signed = sign_fn("GET", "post_inbox", b"")?;

    let mut req = apply_signed_headers(client.get(&url), &signed);
    if let Some(etag) = if_none_match {
        if let Some(clean) = super::http::normalize_etag_token(etag) {
            req = req.header("If-None-Match", format!("\"{}\"", clean));
        }
    }

    let resp = req.send().await.map_err(|e| {
        SyncClientError::Transport(format!("Network error polling post_inbox: {}", e))
    })?;
    if resp.status().as_u16() == 304 {
        return Ok(SlotFetchResult::NotModified);
    }
    if resp.status().as_u16() == 404 {
        return Ok(SlotFetchResult::NotFound);
    }
    let ok = super::http::map_unexpected_status(resp, "polling post_inbox").await?;
    let etag = extract_etag(ok.headers());
    let bytes =
        read_response_bytes_bounded(ok, MAX_POST_INBOX_BODY_BYTES, "polling post_inbox").await?;
    Ok(SlotFetchResult::Modified { bytes, etag })
}

pub async fn post_ack<F>(
    client: &reqwest::Client,
    write_url: &str,
    tag16_hexes: &[String],
    mut sign_fn: F,
) -> Result<usize, SyncClientError>
where
    F: FnMut(&str, &str, &[u8]) -> Result<SignedDropHeaders, SyncClientError>,
{
    if tag16_hexes.is_empty() {
        return Ok(0);
    }
    let url = append_sync_query(write_url, "post_ack")?;
    let mut total_acked = 0usize;
    for chunk in tag16_hexes.chunks(64) {
        let body_json =
            serde_json::to_string(&serde_json::json!({ "tags": chunk })).map_err(|e| {
                SyncClientError::LocalValidation(format!("Failed to serialize post_ack: {}", e))
            })?;
        let signed = sign_fn("POST", "post_ack", body_json.as_bytes())?;

        let req = apply_signed_headers(client.post(&url), &signed)
            .header("Content-Type", "application/json")
            .body(body_json);
        let resp = send_sync_request(req, "acknowledging post entries").await?;
        let parsed: WirePostAckResponse = read_response_json_bounded(
            resp,
            MAX_JSON_META_BODY_BYTES,
            "acknowledging post entries",
            "Failed to parse post_ack JSON",
        )
        .await?;
        total_acked = total_acked.saturating_add(parsed.acked);
    }
    Ok(total_acked)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn post_ack_chunks_130_tags_into_64_64_2() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let seen_sizes = Arc::new(Mutex::new(Vec::<usize>::new()));
        let seen_clone = seen_sizes.clone();

        let srv = tokio::spawn(async move {
            for _ in 0..3 {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut buf = Vec::new();
                let mut tmp = [0u8; 4096];
                let mut expected_len: Option<usize> = None;
                let mut header_end: Option<usize> = None;
                loop {
                    let n = stream.read(&mut tmp).await.unwrap();
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                    if header_end.is_none() {
                        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            header_end = Some(pos + 4);
                            let hdr = String::from_utf8_lossy(&buf[..pos]);
                            expected_len = hdr.lines().find_map(|l| {
                                let (k, v) = l.split_once(':')?;
                                k.eq_ignore_ascii_case("content-length")
                                    .then(|| v.trim().parse::<usize>().ok())
                                    .flatten()
                            });
                        }
                    }
                    if let (Some(he), Some(cl)) = (header_end, expected_len) {
                        if buf.len() >= he + cl {
                            let body: serde_json::Value =
                                serde_json::from_slice(&buf[he..he + cl]).unwrap();
                            let count = body["tags"].as_array().unwrap().len();
                            seen_clone.lock().unwrap().push(count);
                            let resp_body = format!(r#"{{"status":"ok","acked":{count}}}"#);
                            let resp = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp_body}",
                                resp_body.len()
                            );
                            stream.write_all(resp.as_bytes()).await.unwrap();
                            break;
                        }
                    }
                }
            }
        });

        let tags: Vec<String> = (0..130u16).map(|i| format!("{i:032x}")).collect();
        let client = reqwest::Client::new();
        let total = post_ack(
            &client,
            &format!("http://127.0.0.1:{}/sync.php", addr.port()),
            &tags,
            |_m, _c, _b| {
                Ok(SignedDropHeaders {
                    pubkey_hex: "00".repeat(32),
                    timestamp: 1_760_000_000,
                    nonce_hex: "ab".repeat(16),
                    signature_hex: "00".repeat(64),
                })
            },
        )
        .await
        .expect("chunked post_ack must succeed");
        srv.await.unwrap();

        assert_eq!(total, 130);
        assert_eq!(*seen_sizes.lock().unwrap(), vec![64, 64, 2]);
    }
}
