use super::http::{
    append_sync_path, append_sync_query, apply_admin_headers, apply_signed_headers,
    handle_put_slot_response, is_lower_hex_exact, is_valid_sync_channel, map_unexpected_status,
    normalize_etag_token, parse_header, rate_limit_error, read_response_bytes_bounded,
    read_response_json_bounded, send_delete_request, send_sync_request, validated_sync_url,
};
use super::ssrf::validate_sync_url;
use super::*;
use ed25519_dalek::SigningKey;
use humoco_market::SignedDropHeaders;

pub async fn fetch_sync_info(
    client: &reqwest::Client,
    write_url: &str,
) -> Result<SyncServerInfo, SyncClientError> {
    let url = append_sync_query(write_url, "info")?;
    let resp = send_sync_request(
        client.get(&url),
        &format!("fetching sync info from {}", write_url),
    )
    .await?;

    let mut info: SyncServerInfo = read_response_json_bounded(
        resp,
        MAX_JSON_META_BODY_BYTES,
        "fetching sync info",
        "Failed to parse sync info JSON",
    )
    .await?;

    validate_sync_protocol_version(info.protocol_version)?;

    info.register_url = info
        .register_url
        .take()
        .map(|u| u.trim().to_string())
        .filter(|u| !u.is_empty() && validate_sync_url(u).is_ok());

    Ok(info)
}

pub async fn head_slot_capability(
    client: &reqwest::Client,
    write_url: &str,
    pubkey_hex64: &str,
    channel: &str,
) -> Result<SyncCapabilityResult, SyncClientError> {
    let clean_url = validated_sync_url(write_url)?;
    if !is_valid_sync_channel(channel) {
        return Err(SyncClientError::LocalValidation(format!(
            "Invalid sync channel '{}'",
            channel
        )));
    }

    let req = client
        .head(clean_url)
        .header("X-Drop-Pubkey", pubkey_hex64)
        .header("X-Channel", channel);

    let resp = req.send().await.map_err(|e| {
        SyncClientError::Transport(format!(
            "Network error checking capability on {}: {}",
            write_url, e
        ))
    })?;

    let status = resp.status().as_u16();
    if status == 429 {
        return Err(rate_limit_error("by sync server", resp.headers()));
    }
    if status != 200 {
        return Err(SyncClientError::HttpStatus {
            status,
            retry_after_secs: None,
            context: "on slot capability check".to_string(),
            snippet: String::new(),
        });
    }

    let headers = resp.headers();
    let authorized = headers
        .get("x-drop-authorized")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().eq_ignore_ascii_case("true"))
        .unwrap_or(false);

    Ok(SyncCapabilityResult {
        authorized,
        max_bytes: parse_header(headers, "x-channel-max-bytes"),
        ttl_days: parse_header(headers, "x-channel-ttl-days"),
        slot_etag: extract_etag(headers),
        media_max_count: parse_header(headers, "x-media-max-count"),
        media_max_user_bytes: parse_header(headers, "x-media-max-bytes"),
        media_used_count: parse_header(headers, "x-media-count"),
        media_used_bytes: parse_header(headers, "x-media-bytes"),
    })
}

pub async fn put_slot(
    client: &reqwest::Client,
    write_url: &str,
    signed_headers: &SignedDropHeaders,
    channel: &str,
    blob_bytes: &[u8],
    if_match: Option<&str>,
) -> Result<PutSlotOutcome, SyncClientError> {
    put_slot_with_companion(
        client,
        write_url,
        signed_headers,
        channel,
        blob_bytes,
        if_match,
        None,
    )
    .await
}

pub async fn put_slot_with_companion(
    client: &reqwest::Client,
    write_url: &str,
    signed_headers: &SignedDropHeaders,
    channel: &str,
    blob_bytes: &[u8],
    if_match: Option<&str>,
    if_companion_match: Option<&str>,
) -> Result<PutSlotOutcome, SyncClientError> {
    let clean_url = validated_sync_url(write_url)?;
    if !is_valid_sync_channel(channel) {
        return Err(SyncClientError::LocalValidation(format!(
            "Invalid sync channel '{}'",
            channel
        )));
    }
    let mut req = apply_signed_headers(client.put(clean_url), signed_headers)
        .header("X-Channel", channel)
        .header("Content-Type", "application/octet-stream");

    if let Some(im) = if_match {
        if im == "none" {
            req = req.header("If-Match", "none");
        } else {
            let clean = normalize_etag_token(im).ok_or_else(|| {
                SyncClientError::LocalValidation("Invalid If-Match ETag".to_string())
            })?;
            req = req.header("If-Match", format!("\"{}\"", clean));
        }
    }

    if let Some(icm) = if_companion_match {
        if icm == "none" {
            req = req.header("X-If-Companion-Match", "none");
        } else {
            let clean = normalize_etag_token(icm).ok_or_else(|| {
                SyncClientError::LocalValidation("Invalid X-If-Companion-Match ETag".to_string())
            })?;
            req = req.header("X-If-Companion-Match", format!("\"{}\"", clean));
        }
    }

    let resp =
        req.body(blob_bytes.to_vec()).send().await.map_err(|e| {
            SyncClientError::Transport(format!("Network error sending slot: {}", e))
        })?;

    handle_put_slot_response(resp, "slot", "on slot PUT").await
}

pub async fn delete_slot(
    client: &reqwest::Client,
    write_url: &str,
    signed_headers: &SignedDropHeaders,
    channel: &str,
) -> Result<(), SyncClientError> {
    let clean_url = validated_sync_url(write_url)?;
    if !is_valid_sync_channel(channel) {
        return Err(SyncClientError::LocalValidation(format!(
            "Invalid sync channel '{}'",
            channel
        )));
    }
    let req =
        apply_signed_headers(client.delete(clean_url), signed_headers).header("X-Channel", channel);
    send_delete_request(req, "deleting slot").await
}

pub async fn delete_account(
    client: &reqwest::Client,
    write_url: &str,
    signed_headers: &SignedDropHeaders,
) -> Result<(), SyncClientError> {
    let url = append_sync_query(write_url, "account")?;
    let req = apply_signed_headers(client.delete(&url), signed_headers);
    send_delete_request(req, "deleting account").await
}

pub async fn put_media_blob(
    client: &reqwest::Client,
    write_url: &str,
    signed_headers: &SignedDropHeaders,
    blob_id: &str,
    blob_bytes: &[u8],
) -> Result<PutSlotOutcome, SyncClientError> {
    let clean_url = validated_sync_url(write_url)?;
    if !is_lower_hex_exact(blob_id, 64) {
        return Err(SyncClientError::LocalValidation(format!(
            "Invalid blob_id '{}': expected 64 lowercase hex chars",
            blob_id
        )));
    }
    let resp = apply_signed_headers(client.put(clean_url), signed_headers)
        .header("X-Channel", "media")
        .header("X-Media-Id", blob_id)
        .header("Content-Type", "application/octet-stream")
        .body(blob_bytes.to_vec())
        .send()
        .await
        .map_err(|e| {
            SyncClientError::Transport(format!("Network error sending media blob: {}", e))
        })?;

    handle_put_slot_response(resp, "media", "on media PUT").await
}

pub async fn delete_media_blob(
    client: &reqwest::Client,
    write_url: &str,
    signed_headers: &SignedDropHeaders,
    blob_id: Option<&str>,
) -> Result<(), SyncClientError> {
    let clean_url = validated_sync_url(write_url)?;
    if let Some(id) = blob_id {
        if !is_lower_hex_exact(id, 64) {
            return Err(SyncClientError::LocalValidation(format!(
                "Invalid blob_id '{}': expected 64 lowercase hex chars",
                id
            )));
        }
    }
    let mut req =
        apply_signed_headers(client.delete(clean_url), signed_headers).header("X-Channel", "media");
    if let Some(id) = blob_id {
        req = req.header("X-Media-Id", id);
    }
    send_delete_request(req, "deleting media blob").await
}

pub async fn push_members(
    client: &reqwest::Client,
    write_url: &str,
    admin_sk: &SigningKey,
    channel: &str,
    pubkeys: &[String],
) -> Result<(), SyncClientError> {
    if !is_valid_sync_channel(channel) {
        return Err(SyncClientError::LocalValidation(format!(
            "Invalid sync channel '{}'",
            channel
        )));
    }
    let url = append_sync_query(write_url, &format!("members&channel={}", channel))?;
    let body_json =
        serde_json::to_string(&serde_json::json!({ "pubkeys": pubkeys })).map_err(|e| {
            SyncClientError::LocalValidation(format!("Failed to serialize members payload: {}", e))
        })?;

    let req = apply_admin_headers(
        client.put(&url),
        admin_sk,
        "PUT_MEMBERS",
        channel,
        body_json.as_bytes(),
    )
    .header("Content-Type", "application/json")
    .body(body_json);

    send_sync_request(req, "pushing members").await?;
    Ok(())
}

pub async fn fetch_admin_status(
    client: &reqwest::Client,
    write_url: &str,
    admin_sk: &SigningKey,
) -> Result<SyncServerAdminStatus, SyncClientError> {
    let url = append_sync_query(write_url, "status")?;
    let req = apply_admin_headers(client.get(&url), admin_sk, "STATUS", "", b"");
    let resp = send_sync_request(req, "fetching admin status").await?;
    let status: SyncServerAdminStatus = read_response_json_bounded(
        resp,
        MAX_JSON_META_BODY_BYTES,
        "fetching admin status",
        "Failed to parse admin status JSON",
    )
    .await?;
    validate_sync_protocol_version(status.protocol_version)?;
    Ok(status)
}

pub async fn put_admin_config(
    client: &reqwest::Client,
    write_url: &str,
    admin_sk: &SigningKey,
    max_total_storage_mb: usize,
    max_members: usize,
    max_user_storage_mb: usize,
) -> Result<SyncServerAdminStatus, SyncClientError> {
    let url = append_sync_query(write_url, "admin_config")?;
    let body_json = serde_json::to_string(&serde_json::json!({
        "max_total_storage_mb": max_total_storage_mb,
        "max_members": max_members,
        "max_user_storage_mb": max_user_storage_mb,
    }))
    .map_err(|e| {
        SyncClientError::LocalValidation(format!("Failed to serialize admin_config payload: {}", e))
    })?;

    let req = apply_admin_headers(
        client.put(&url),
        admin_sk,
        "PUT_ADMIN_CONFIG",
        "",
        body_json.as_bytes(),
    )
    .header("Content-Type", "application/json")
    .body(body_json);

    let resp = send_sync_request(req, "pushing admin_config").await?;
    let status: SyncServerAdminStatus = read_response_json_bounded(
        resp,
        MAX_JSON_META_BODY_BYTES,
        "pushing admin_config",
        "Failed to parse admin_config response JSON",
    )
    .await?;
    validate_sync_protocol_version(status.protocol_version)?;
    Ok(status)
}

pub async fn list_index(
    client: &reqwest::Client,
    read_url: &str,
    cached_etag: Option<&str>,
    cached_last_modified: Option<&str>,
) -> Result<IndexFetchResult, SyncClientError> {
    let url = append_sync_path(read_url, "index.json")?;
    let mut req = client.get(&url);
    if let Some(etag) = cached_etag.and_then(normalize_etag_token) {
        req = req.header("If-None-Match", format!("\"{}\"", etag));
    }
    if let Some(lm) = cached_last_modified
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.chars().any(|c| c.is_control()))
    {
        req = req.header("If-Modified-Since", lm);
    }

    let resp = req
        .send()
        .await
        .map_err(|e| SyncClientError::Transport(format!("Network error fetching index: {}", e)))?;

    match resp.status().as_u16() {
        304 => return Ok(IndexFetchResult::NotModified),
        404 => {
            return Ok(IndexFetchResult::Modified {
                entries: Vec::new(),
                etag: None,
                last_modified: None,
            })
        }
        _ => {}
    }

    let resp = map_unexpected_status(resp, "fetching index").await?;
    let new_etag = extract_etag(resp.headers());
    let new_last_modified = resp
        .headers()
        .get(reqwest::header::LAST_MODIFIED)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());

    let entries: Vec<SyncIndexEntry> = read_response_json_bounded(
        resp,
        MAX_INDEX_JSON_BODY_BYTES,
        "fetching index",
        "Failed to parse index.json",
    )
    .await?;

    Ok(IndexFetchResult::Modified {
        entries,
        etag: new_etag,
        last_modified: new_last_modified,
    })
}

pub async fn get_slot_bounded(
    client: &reqwest::Client,
    read_url: &str,
    id: &str,
    channel: &str,
    cached_etag: Option<&str>,
    max_bytes: usize,
) -> Result<SlotFetchResult, SyncClientError> {
    if !is_lower_hex_exact(id, 64) {
        return Err(SyncClientError::LocalValidation(format!(
            "Invalid slot id '{}': expected 64 lowercase hex chars",
            id
        )));
    }
    if !is_valid_sync_channel(channel) {
        return Err(SyncClientError::LocalValidation(format!(
            "Invalid sync channel '{}'",
            channel
        )));
    }
    let url = append_sync_path(read_url, &format!("{}.{}.bin", id, channel))?;

    let mut req = client.get(&url);
    if let Some(etag) = cached_etag.and_then(normalize_etag_token) {
        req = req.header("If-None-Match", format!("\"{}\"", etag));
    }

    let resp = req
        .send()
        .await
        .map_err(|e| SyncClientError::Transport(format!("Network error fetching slot: {}", e)))?;

    match resp.status().as_u16() {
        304 => return Ok(SlotFetchResult::NotModified),
        404 => return Ok(SlotFetchResult::NotFound),
        _ => {}
    }

    let resp = map_unexpected_status(resp, &format!("fetching slot {}", id)).await?;
    let etag = extract_etag(resp.headers());
    let bytes = read_response_bytes_bounded(resp, max_bytes, "reading slot bytes").await?;

    Ok(SlotFetchResult::Modified { bytes, etag })
}

pub async fn get_slot(
    client: &reqwest::Client,
    read_url: &str,
    id: &str,
    channel: &str,
    cached_etag: Option<&str>,
) -> Result<SlotFetchResult, SyncClientError> {
    get_slot_bounded(
        client,
        read_url,
        id,
        channel,
        cached_etag,
        MAX_SLOT_BLOB_BODY_BYTES,
    )
    .await
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DownloadSlotResult {
    Found {
        bytes: Vec<u8>,
        etag: Option<String>,
    },
    NotModified {
        etag: Option<String>,
    },
    NotFound,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DownloadProgress {
    pub bytes_received: u64,
    pub total_bytes: Option<u64>,
    pub resumed: bool,
}

const MAX_SLOT_RESUME_ATTEMPTS: usize = 4;

/// Streams a static slot (`{read_url}/{id}.{channel}.bin`) with strong-ETag HTTP `Range`/`If-Range`
/// resumption, clean fallback to byte 0 on `200`/`416`/ETag change, optional `If-None-Match` (`304`)
/// deduplication across mirrors, and live progress callbacks.
pub async fn get_slot_resumable<F>(
    client: &reqwest::Client,
    read_url: &str,
    id: &str,
    channel: &str,
    max_bytes: usize,
    if_none_match: Option<&str>,
    mut on_progress: F,
) -> Result<DownloadSlotResult, SyncClientError>
where
    F: FnMut(DownloadProgress),
{
    if !is_lower_hex_exact(id, 64) {
        return Err(SyncClientError::LocalValidation(format!(
            "Invalid slot id '{}': expected 64 lowercase hex chars",
            id
        )));
    }
    if !is_valid_sync_channel(channel) {
        return Err(SyncClientError::LocalValidation(format!(
            "Invalid sync channel '{}'",
            channel
        )));
    }
    let url = append_sync_path(read_url, &format!("{}.{}.bin", id, channel))?;

    let mut buf: Vec<u8> = Vec::new();
    let mut strong_etag: Option<String> = None;
    let mut weak_or_strong_etag: Option<String> = None;
    let mut identity_encoding = true;
    let mut expected_total: Option<u64> = None;
    let mut last_error: Option<SyncClientError> = None;
    let mut last_reported_bytes: u64 = 0;

    for attempt in 0..MAX_SLOT_RESUME_ATTEMPTS {
        let can_resume = !buf.is_empty() && strong_etag.is_some() && identity_encoding;
        let mut resumed = can_resume;
        if !can_resume && !buf.is_empty() {
            buf.clear();
            expected_total = None;
        }

        let mut req = client.get(&url);
        if can_resume {
            let offset = buf.len();
            let etag = strong_etag.as_deref().unwrap();
            req = req
                .header(reqwest::header::RANGE, format!("bytes={}-", offset))
                .header(reqwest::header::IF_RANGE, format!("\"{}\"", etag));
        } else if let Some(inm) = if_none_match.filter(|s| !s.trim().is_empty()) {
            let header_val = inm
                .split(',')
                .filter_map(normalize_etag_token)
                .map(|t| format!("\"{}\"", t))
                .collect::<Vec<_>>()
                .join(", ");
            if !header_val.is_empty() {
                req = req.header(reqwest::header::IF_NONE_MATCH, header_val);
            }
        }

        let mut resp = match req.send().await {
            Ok(r) => r,
            Err(e) => {
                last_error = Some(SyncClientError::Transport(format!(
                    "Network error fetching slot from {}: {}",
                    read_url, e
                )));
                if attempt + 1 < MAX_SLOT_RESUME_ATTEMPTS {
                    tokio::time::sleep(std::time::Duration::from_millis(
                        250 * (attempt as u64 + 1),
                    ))
                    .await;
                    continue;
                }
                break;
            }
        };

        let status = resp.status().as_u16();
        match status {
            404 => return Ok(DownloadSlotResult::NotFound),
            304 if !can_resume && if_none_match.is_some() => {
                return Ok(DownloadSlotResult::NotModified {
                    etag: extract_etag(resp.headers()),
                });
            }
            416 => {
                // Range unsatisfiable (file shrank/rotated): restart cleanly from byte 0.
                buf.clear();
                strong_etag = None;
                weak_or_strong_etag = None;
                expected_total = None;
                last_error = Some(SyncClientError::HttpStatus {
                    status: 416,
                    retry_after_secs: None,
                    context: format!("fetching slot {} from {}", id, read_url),
                    snippet: String::new(),
                });
                continue;
            }
            429 => {
                let err = rate_limit_error(
                    &format!("fetching slot {} from {}", id, read_url),
                    resp.headers(),
                );
                return Err(err);
            }
            500..=599 => {
                last_error = Some(SyncClientError::HttpStatus {
                    status,
                    retry_after_secs: None,
                    context: format!("fetching slot {} from {}", id, read_url),
                    snippet: String::new(),
                });
                if attempt + 1 < MAX_SLOT_RESUME_ATTEMPTS {
                    tokio::time::sleep(std::time::Duration::from_millis(
                        250 * (attempt as u64 + 1),
                    ))
                    .await;
                    continue;
                }
                break;
            }
            200 => {
                if can_resume {
                    // Server ignored Range / If-Range mismatch -> clean restart from byte 0.
                    buf.clear();
                    expected_total = None;
                    last_reported_bytes = 0;
                    resumed = false;
                }
                let headers = resp.headers();
                identity_encoding = super::http::is_identity_content_encoding(headers);
                strong_etag = super::http::extract_strong_etag(headers);
                weak_or_strong_etag = extract_etag(headers);
                if let Some(len) = resp.content_length() {
                    if len > max_bytes as u64 {
                        return Err(SyncClientError::ResponseTooLarge {
                            max_bytes,
                            context: format!("reading slot {} from {}", id, read_url),
                        });
                    }
                    if identity_encoding {
                        expected_total = Some(len);
                    }
                }
            }
            206 if can_resume => {
                if !super::http::is_identity_content_encoding(resp.headers()) {
                    buf.clear();
                    strong_etag = None;
                    weak_or_strong_etag = None;
                    expected_total = None;
                    last_error = Some(SyncClientError::Transport(format!(
                        "Non-identity Content-Encoding on 206 resume from {}",
                        read_url
                    )));
                    continue;
                }
                if resp.headers().contains_key(reqwest::header::ETAG) {
                    let resp_etag = super::http::extract_strong_etag(resp.headers());
                    if resp_etag.as_deref() != strong_etag.as_deref() {
                        // Broken proxy served 206 of a rotated/weak representation -> restart cleanly.
                        buf.clear();
                        strong_etag = None;
                        weak_or_strong_etag = None;
                        expected_total = None;
                        last_error = Some(SyncClientError::Transport(format!(
                            "ETag mismatch on 206 resume from {}",
                            read_url
                        )));
                        continue;
                    }
                }
                let range_hdr = resp
                    .headers()
                    .get(reqwest::header::CONTENT_RANGE)
                    .and_then(|v| v.to_str().ok())
                    .and_then(super::http::parse_content_range_header);
                let Some((start, _end, total)) = range_hdr else {
                    buf.clear();
                    strong_etag = None;
                    expected_total = None;
                    continue;
                };
                if start != buf.len() as u64 || total > max_bytes as u64 {
                    buf.clear();
                    strong_etag = None;
                    expected_total = None;
                    if total > max_bytes as u64 {
                        return Err(SyncClientError::ResponseTooLarge {
                            max_bytes,
                            context: format!("reading slot {} from {}", id, read_url),
                        });
                    }
                    continue;
                }
                if let Some(prev_total) = expected_total {
                    if prev_total != total {
                        buf.clear();
                        strong_etag = None;
                        expected_total = None;
                        continue;
                    }
                }
                expected_total = Some(total);
            }
            _ => {
                return Err(SyncClientError::HttpStatus {
                    status,
                    retry_after_secs: None,
                    context: format!("fetching slot {} from {}", id, read_url),
                    snippet: String::new(),
                });
            }
        }

        let start_len = buf.len();
        let mut stream_err: Option<SyncClientError> = None;
        on_progress(DownloadProgress {
            bytes_received: buf.len() as u64,
            total_bytes: expected_total,
            resumed,
        });

        while let Some(chunk_res) = resp.chunk().await.transpose() {
            match chunk_res {
                Ok(chunk) => {
                    if buf.len().saturating_add(chunk.len()) > max_bytes {
                        return Err(SyncClientError::ResponseTooLarge {
                            max_bytes,
                            context: format!("reading slot {} from {}", id, read_url),
                        });
                    }
                    buf.extend_from_slice(&chunk);
                    let cur = buf.len() as u64;
                    if cur.saturating_sub(last_reported_bytes) >= 32 * 1024
                        || expected_total == Some(cur)
                    {
                        last_reported_bytes = cur;
                        on_progress(DownloadProgress {
                            bytes_received: cur,
                            total_bytes: expected_total,
                            resumed,
                        });
                    }
                }
                Err(e) => {
                    stream_err = Some(SyncClientError::Transport(format!(
                        "Stream interrupted fetching slot {} from {}: {}",
                        id, read_url, e
                    )));
                    break;
                }
            }
        }

        if let Some(err) = stream_err {
            last_error = Some(err);
            if attempt + 1 < MAX_SLOT_RESUME_ATTEMPTS {
                if buf.len() == start_len {
                    tokio::time::sleep(std::time::Duration::from_millis(
                        250 * (attempt as u64 + 1),
                    ))
                    .await;
                }
                continue;
            }
            break;
        }

        if let Some(total) = expected_total {
            let actual = buf.len() as u64;
            if actual != total {
                if actual > total {
                    buf.clear();
                    strong_etag = None;
                    weak_or_strong_etag = None;
                    expected_total = None;
                    last_error = Some(SyncClientError::Transport(format!(
                        "Overlong slot {} download from {} ({} of {} bytes)",
                        id, read_url, actual, total
                    )));
                } else {
                    last_error = Some(SyncClientError::Transport(format!(
                        "Truncated slot {} download from {} ({} of {} bytes)",
                        id, read_url, actual, total
                    )));
                }
                if attempt + 1 < MAX_SLOT_RESUME_ATTEMPTS {
                    continue;
                }
                break;
            }
        }

        on_progress(DownloadProgress {
            bytes_received: buf.len() as u64,
            total_bytes: expected_total.or(Some(buf.len() as u64)),
            resumed,
        });
        return Ok(DownloadSlotResult::Found {
            bytes: buf,
            etag: weak_or_strong_etag,
        });
    }

    Err(last_error.unwrap_or_else(|| {
        SyncClientError::Transport(format!(
            "Failed downloading slot {} from {} after retries",
            id, read_url
        ))
    }))
}

pub async fn get_media_blob(
    client: &reqwest::Client,
    read_url: &str,
    blob_id: &str,
) -> Result<Option<Vec<u8>>, SyncClientError> {
    if !is_lower_hex_exact(blob_id, 64) {
        return Err(SyncClientError::LocalValidation(format!(
            "Invalid blob_id '{}': expected 64 lowercase hex chars",
            blob_id
        )));
    }
    match get_slot_bounded(
        client,
        read_url,
        blob_id,
        "media",
        None,
        MAX_MEDIA_BLOB_BODY_BYTES,
    )
    .await?
    {
        SlotFetchResult::Modified { bytes, .. } => Ok(Some(bytes)),
        SlotFetchResult::NotFound | SlotFetchResult::NotModified => Ok(None),
    }
}

pub async fn fetch_text_bounded(
    client: &reqwest::Client,
    url: &str,
    max_bytes: usize,
    context: &str,
) -> Result<String, SyncClientError> {
    let clean_url = validated_sync_url(url)?;
    let resp = client
        .get(clean_url)
        .send()
        .await
        .map_err(|e| SyncClientError::Transport(format!("Network error {}: {}", context, e)))?;
    let resp = map_unexpected_status(resp, context).await?;
    let bytes = read_response_bytes_bounded(resp, max_bytes, context).await?;
    String::from_utf8(bytes)
        .map_err(|e| SyncClientError::InvalidPayload(format!("Invalid UTF-8 {}: {}", context, e)))
}

fn validate_pubkey_hex64(pubkey_hex64: &str) -> Result<String, SyncClientError> {
    let lower = pubkey_hex64.trim().to_ascii_lowercase();
    if !is_lower_hex_exact(&lower, 64) {
        return Err(SyncClientError::LocalValidation(
            "Invalid drop pubkey hex for PoW registration".to_string(),
        ));
    }
    Ok(lower)
}

pub async fn request_pow_challenge(
    client: &reqwest::Client,
    register_url: &str,
    pubkey_hex64: &str,
) -> Result<PowChallengeResponse, SyncClientError> {
    let clean_base = validated_sync_url(register_url)?;
    let pubkey = validate_pubkey_hex64(pubkey_hex64)?;
    let url = format!("{}/pow/challenge", clean_base.trim_end_matches('/'));
    validated_sync_url(&url)?;

    let body = serde_json::json!({ "pubkey": pubkey });
    let resp = send_sync_request(
        client.post(&url).json(&body),
        &format!("requesting PoW challenge from {}", register_url),
    )
    .await?;

    read_response_json_bounded(
        resp,
        MAX_JSON_META_BODY_BYTES,
        "parsing PoW challenge response",
        "Failed to parse PoW challenge JSON",
    )
    .await
}

pub async fn submit_pow_registration(
    client: &reqwest::Client,
    register_url: &str,
    pubkey_hex64: &str,
    challenge: &str,
    nonce: &str,
    signature_hex: &str,
) -> Result<PowSubmitResponse, SyncClientError> {
    let clean_base = validated_sync_url(register_url)?;
    let pubkey = validate_pubkey_hex64(pubkey_hex64)?;
    let url = format!("{}/pow/submit", clean_base.trim_end_matches('/'));
    validated_sync_url(&url)?;

    let body = serde_json::json!({
        "pubkey": pubkey,
        "challenge": challenge.trim(),
        "nonce": nonce.trim(),
        "signature": signature_hex.trim(),
    });
    let resp = send_sync_request(
        client.post(&url).json(&body),
        &format!("submitting PoW registration to {}", register_url),
    )
    .await?;

    read_response_json_bounded(
        resp,
        MAX_JSON_META_BODY_BYTES,
        "parsing PoW submit response",
        "Failed to parse PoW submit JSON",
    )
    .await
}

pub async fn fetch_bounded_json_list_bytes(
    client: &reqwest::Client,
    list_url: &str,
) -> Result<Vec<u8>, SyncClientError> {
    let clean_url = validated_sync_url(list_url)?;
    let context = format!("fetching sync list from {}", clean_url);
    let resp = send_sync_request(client.get(clean_url), &context).await?;
    read_response_bytes_bounded(resp, MAX_SYNC_LIST_JSON_BYTES, &context).await
}
