use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ed25519_dalek::Signer;
use rand::seq::SliceRandom;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tauri::{Emitter, Manager};

use crate::models::{
    FrontendError, FrontendProbeSyncOrListResult, FrontendPublicSyncInfo,
    FrontendSyncConnectCandidate, FrontendSyncConnectStatus,
};
use crate::services::common::{canonical_drop_pub_hex, normalize_sync_url, SyncIdentityContext};
use crate::services::sync_engine::channel_reader::{
    probe_public_sync_impl, save_public_sync_with_metadata_for_generation_impl,
    usable_registration_gates, PublicSyncSaveMetadata,
};
use crate::services::update_service;
use crate::state::AppState;
use crate::sync_client;

pub const POW_DIRECT_MAX_BITS: u8 = 25;
pub const POW_FALLBACK_MAX_BITS: u8 = 27;
pub const POW_HARD_REJECT_BITS: u8 = 28;
pub const POW_DIRECT_TIMEOUT_SECS: u64 = 150;
pub const POW_HIGH_LOAD_TIMEOUT_SECS: u64 = 240;
pub const POW_EXPIRY_SAFETY_MARGIN_SECS: u64 = 15;
pub const STARTER_BACKUP_DEFAULT_TTL_DAYS: u32 = 90;
const POW_CANCEL_CHECK_INTERVAL: u64 = 10_000;
const MAX_LIST_TITLE_CHARS: usize = 120;

#[derive(Debug, Clone, Deserialize)]
struct SyncListJsonV1 {
    schema: String,
    #[serde(default)]
    title: Option<String>,
    servers: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedSyncList {
    pub title: Option<String>,
    pub servers: Vec<String>,
    pub verified_manifest: bool,
}

pub fn leading_zero_bits(digest: &[u8]) -> u8 {
    let mut zeros: u8 = 0;
    for byte in digest {
        if *byte == 0 {
            zeros = zeros.saturating_add(8);
        } else {
            zeros = zeros.saturating_add(byte.leading_zeros() as u8);
            break;
        }
    }
    zeros
}

pub fn format_pow_registration_message(
    drop_pub_hex: &str,
    pubkey_hex: &str,
    challenge: &str,
    nonce: &str,
) -> String {
    format!(
        "HUMOCO-SYNC-POW-REG-V1\n{}\n{}\n{}\n{}",
        drop_pub_hex.trim().to_ascii_lowercase(),
        pubkey_hex.trim().to_ascii_lowercase(),
        challenge.trim(),
        nonce.trim()
    )
}

pub fn parse_sync_list_json_bytes(bytes: &[u8]) -> Result<ParsedSyncList, FrontendError> {
    parse_sync_list_json_bytes_with_keys(
        bytes,
        crate::services::release_keys::ACTIVE_RELEASE_PUBKEY_HEX,
        crate::services::release_keys::BACKUP_RELEASE_PUBKEY_HEX,
    )
}

pub(crate) fn parse_sync_list_json_bytes_with_keys(
    bytes: &[u8],
    active_release_pubkey_hex: &str,
    backup_release_pubkey_hex: &str,
) -> Result<ParsedSyncList, FrontendError> {
    if bytes.len() > sync_client::MAX_SYNC_LIST_JSON_BYTES {
        return Err(FrontendError::with_code(
            "error.sync.listTooLarge",
            "Sync list JSON exceeds 64 KiB size limit",
        ));
    }

    if let Ok(payload) = update_service::parse_and_verify_manifest_envelope(
        bytes,
        active_release_pubkey_hex,
        backup_release_pubkey_hex,
    ) {
        let servers =
            update_service::validate_sync_list_urls_for_client(&payload.starter_sync_urls);
        if servers.is_empty() {
            return Err(FrontendError::with_code(
                "error.sync.emptyList",
                "Signed manifest does not contain any valid sync server URLs",
            ));
        }
        return Ok(ParsedSyncList {
            title: None,
            servers,
            verified_manifest: true,
        });
    }

    let list: SyncListJsonV1 = serde_json::from_slice(bytes).map_err(|e| {
        FrontendError::with_code(
            "error.sync.invalidListFormat",
            format!("Invalid sync list JSON format: {}", e),
        )
    })?;
    if list.schema.trim() != "humoco-sync-list-v1" {
        return Err(FrontendError::with_code(
            "error.sync.invalidListFormat",
            format!("Unsupported sync list schema '{}'", list.schema),
        ));
    }
    let servers = update_service::validate_sync_list_urls_for_client(&list.servers);
    if servers.is_empty() {
        return Err(FrontendError::with_code(
            "error.sync.emptyList",
            "Sync list contains no valid HTTPS sync server URLs",
        ));
    }
    let title = list.title.and_then(|raw| {
        let cleaned: String = raw
            .chars()
            .filter(|c| !c.is_control())
            .collect::<String>()
            .trim()
            .chars()
            .take(MAX_LIST_TITLE_CHARS)
            .collect();
        if cleaned.is_empty() {
            None
        } else {
            Some(cleaned)
        }
    });

    Ok(ParsedSyncList {
        title,
        servers,
        verified_manifest: false,
    })
}

fn format_u64_ascii(mut value: u64, buf: &mut [u8; 20]) -> &[u8] {
    if value == 0 {
        buf[19] = b'0';
        return &buf[19..];
    }
    let mut pos = 20usize;
    while value > 0 {
        pos -= 1;
        buf[pos] = b'0' + (value % 10) as u8;
        value /= 10;
    }
    &buf[pos..]
}

fn current_unix_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn solve_pow_challenge_blocking(
    challenge: &str,
    difficulty_bits: u8,
    cancel: &AtomicBool,
    timeout: Duration,
) -> Result<String, FrontendError> {
    solve_pow_challenge_blocking_with_expiry(challenge, difficulty_bits, None, cancel, timeout)
}

pub fn solve_pow_challenge_blocking_with_expiry(
    challenge: &str,
    difficulty_bits: u8,
    expires_at: Option<u64>,
    cancel: &AtomicBool,
    timeout: Duration,
) -> Result<String, FrontendError> {
    if difficulty_bits >= POW_HARD_REJECT_BITS {
        return Err(FrontendError::with_code(
            "error.sync.powDifficultyTooHigh",
            format!(
                "Server requested PoW difficulty {} bits (hard limit < {} bits)",
                difficulty_bits, POW_HARD_REJECT_BITS
            ),
        ));
    }
    let clean_challenge = challenge.trim();
    if clean_challenge.is_empty() {
        return Err(FrontendError::with_code(
            "error.sync.invalidPowChallenge",
            "Empty PoW challenge from server",
        ));
    }
    let mut base_hasher = Sha256::new();
    base_hasher.update(clean_challenge.as_bytes());
    base_hasher.update(b":");

    let started = Instant::now();
    let mut nonce_buf = [0u8; 20];
    for nonce in 0u64.. {
        if nonce % POW_CANCEL_CHECK_INTERVAL == 0 {
            if cancel.load(Ordering::Relaxed) {
                return Err(FrontendError::with_code(
                    "error.sync.cancelled",
                    "Sync connection cancelled",
                ));
            }
            if started.elapsed() >= timeout {
                return Err(FrontendError::with_code(
                    "error.sync.powTimeout",
                    "PoW computation timed out",
                ));
            }
            if let Some(exp) = expires_at {
                if current_unix_secs().saturating_add(POW_EXPIRY_SAFETY_MARGIN_SECS) >= exp {
                    return Err(FrontendError::with_code(
                        "error.sync.powChallengeExpired",
                        "PoW challenge expired before completion",
                    ));
                }
            }
        }
        let nonce_bytes = format_u64_ascii(nonce, &mut nonce_buf);
        let mut hasher = base_hasher.clone();
        hasher.update(nonce_bytes);
        let digest = hasher.finalize();
        if leading_zero_bits(&digest) >= difficulty_bits {
            return Ok(String::from_utf8(nonce_bytes.to_vec()).expect("ASCII digits"));
        }
    }
    unreachable!("u64 nonce loop exhausted")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PowDifficultyTier {
    Direct,
    HighLoadFallback,
    HardReject,
}

pub(crate) fn classify_pow_difficulty(bits: u8) -> PowDifficultyTier {
    if bits >= POW_HARD_REJECT_BITS {
        PowDifficultyTier::HardReject
    } else if bits > POW_DIRECT_MAX_BITS {
        PowDifficultyTier::HighLoadFallback
    } else {
        PowDifficultyTier::Direct
    }
}

fn extract_host_lower(url: &str) -> Option<String> {
    reqwest::Url::parse(url)
        .ok()
        .and_then(|p| p.host_str().map(|h| h.to_ascii_lowercase()))
}

#[allow(clippy::too_many_arguments)]
fn emit_connect_progress(
    state: &AppState,
    app: Option<&tauri::AppHandle>,
    job_id: u64,
    phase: &str,
    server_url: Option<&str>,
    register_url: Option<&str>,
    registration_gates: &[String],
    difficulty_bits: Option<u8>,
    attempt: usize,
    total: usize,
    high_load_fallback: bool,
    is_starter_sync: bool,
) {
    let status = FrontendSyncConnectStatus {
        job_id,
        phase: phase.to_string(),
        server_host: server_url.and_then(extract_host_lower),
        write_url: server_url.map(str::to_string),
        register_url: register_url.map(str::to_string),
        registration_gates: registration_gates.to_vec(),
        difficulty_bits,
        attempt,
        total,
        high_load_fallback,
        is_starter_sync,
        error_code: None,
        error_message: None,
    };
    if !state.update_sync_connect_status(job_id, status.clone()) {
        return;
    }
    if let Some(app_handle) = app {
        let _ = app_handle.emit("humoco://sync-connect-progress", status);
    }
}

#[derive(Debug, Clone)]
struct HighLoadCandidate {
    canonical_url: String,
    read_url: String,
    drop_pub: String,
    register_url: String,
    registration_gates: Vec<String>,
    difficulty_bits: u8,
}

enum PassOneOutcome {
    Connected(FrontendPublicSyncInfo),
    DeferredHighLoad(HighLoadCandidate),
    Failed(FrontendError),
}

pub async fn probe_sync_or_list_impl(
    url: String,
    password: Option<String>,
    state: &AppState,
) -> Result<FrontendProbeSyncOrListResult, FrontendError> {
    let trimmed = url.trim().to_string();
    if trimmed.is_empty() {
        return Err(FrontendError::from("Sync URL cannot be empty".to_string()));
    }
    if update_service::is_json_list_url(&trimmed) {
        let _ =
            state.authorize_session(crate::state::RequiredAccess::Unlocked, password.as_deref())?;
        let candidate_url = if !trimmed.contains("://") {
            format!("https://{}", trimmed)
        } else {
            trimmed
        };
        sync_client::validate_sync_url(&candidate_url).map_err(FrontendError::from)?;
        let client = sync_client::create_sync_probe_client();
        let bytes = sync_client::fetch_bounded_json_list_bytes(&client, &candidate_url)
            .await
            .map_err(FrontendError::from)?;
        let parsed = parse_sync_list_json_bytes(&bytes)?;
        return Ok(FrontendProbeSyncOrListResult::List {
            list_url: candidate_url,
            title: parsed.title,
            server_count: parsed.servers.len(),
            servers: parsed.servers,
            verified_manifest: parsed.verified_manifest,
        });
    }

    let probe = probe_public_sync_impl(trimmed, password, state).await?;
    Ok(FrontendProbeSyncOrListResult::Server { probe })
}

pub(crate) fn emit_sync_connect_status_event(
    app: Option<&tauri::AppHandle>,
    status: FrontendSyncConnectStatus,
) {
    if let Some(app_handle) = app {
        let _ = app_handle.emit("humoco://sync-connect-progress", status);
    }
}

pub fn cancel_sync_connect_impl(
    state: &AppState,
    app: Option<&tauri::AppHandle>,
) -> Result<(), FrontendError> {
    if let Some(cancelled) = state.cancel_active_sync_connect() {
        emit_sync_connect_status_event(app, cancelled);
    }
    Ok(())
}

pub fn get_sync_connect_status_impl(state: &AppState) -> FrontendSyncConnectStatus {
    state.get_sync_connect_status()
}

pub async fn probe_sync_connect_candidate_impl(
    list_url: Option<String>,
    exclude_urls: Option<Vec<String>>,
    password: Option<String>,
    state: &AppState,
    app: &tauri::AppHandle,
) -> Result<FrontendSyncConnectCandidate, FrontendError> {
    let auth =
        state.authorize_session(crate::state::RequiredAccess::Unlocked, password.as_deref())?;
    let pw = auth.pw().map(str::to_string);

    let raw_urls = match list_url.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw_list_url) => {
            if !update_service::is_json_list_url(raw_list_url) {
                return Err(FrontendError::from(
                    "URL does not point to a .json sync list".to_string(),
                ));
            }
            let normalized_list_url = if !raw_list_url.contains("://") {
                format!("https://{}", raw_list_url)
            } else {
                raw_list_url.to_string()
            };
            sync_client::validate_sync_url(&normalized_list_url).map_err(FrontendError::from)?;
            let client = sync_client::create_sync_probe_client();
            let bytes = sync_client::fetch_bounded_json_list_bytes(&client, &normalized_list_url)
                .await
                .map_err(FrontendError::from)?;
            parse_sync_list_json_bytes(&bytes)?.servers
        }
        None => {
            let raw = update_service::fetch_verified_starter_sync_urls(app).await;
            update_service::validate_sync_list_urls_for_client(&raw)
        }
    };

    let (id_ctx_opt, existing_excluded) = state.with_session_required(
        &auth.token,
        "Active wallet session changed before probing sync candidates",
        |service| {
            let id_ctx_opt = if pw.is_some() || service.is_session_active() {
                Some(SyncIdentityContext::from_service(service, pw.as_deref())?)
            } else {
                None
            };
            let policy = state
                .get_or_load_security_policy(service, pw.as_deref())
                .map_err(FrontendError::from)?;
            let mut excl: HashSet<String> = exclude_urls
                .unwrap_or_default()
                .iter()
                .map(|u| {
                    humoco_market::canonicalize_write_url(u)
                        .map(|c| normalize_sync_url(&c))
                        .unwrap_or_else(|_| normalize_sync_url(u))
                })
                .filter(|u| !u.is_empty())
                .collect();
            for ps in &policy.public_syncs {
                if ps.enabled
                    && !crate::services::sync_endpoints::is_endpoint_revoked(&ps.status)
                    && !ps.authorized_channels.is_empty()
                {
                    let nw = normalize_sync_url(&ps.write_url);
                    if !nw.is_empty() {
                        excl.insert(nw);
                    }
                }
            }
            Ok((id_ctx_opt, excl))
        },
    )?;

    let mut candidates = Vec::new();
    for raw in raw_urls {
        let Ok(canon) = humoco_market::canonicalize_write_url(&raw) else {
            continue;
        };
        let norm = normalize_sync_url(&canon);
        if norm.is_empty()
            || existing_excluded.contains(&norm)
            || candidates.contains(&canon)
            || sync_client::validate_sync_url(&canon).is_err()
        {
            continue;
        }
        candidates.push(canon);
    }
    if candidates.is_empty() {
        return Err(FrontendError::with_code(
            "error.sync.noCandidates",
            "No new sync servers available to connect",
        ));
    }

    candidates.shuffle(&mut rand::rngs::OsRng);
    let total_candidates = candidates.len();
    let client = sync_client::create_sync_probe_client();
    let is_starter = list_url.as_deref().is_none_or(|s| s.trim().is_empty());

    let mut last_error: Option<FrontendError> = None;
    for (idx, canonical_url) in candidates.iter().enumerate() {
        let info = match sync_client::fetch_sync_info(&client, canonical_url).await {
            Ok(info) => info,
            Err(e) => {
                last_error = Some(FrontendError::from(e));
                continue;
            }
        };
        if info.revocation.is_some() {
            continue;
        }
        let norm_read_url = normalize_sync_url(&info.read_url);
        if sync_client::validate_sync_read_url(&norm_read_url).is_err() {
            continue;
        }
        let Ok(clean_drop_pub) = canonical_drop_pub_hex(&info.drop_pub) else {
            continue;
        };

        let (registration_gates, pow_difficulty_bits) = usable_registration_gates(&info);
        let (access_pubkey, authorized_channels) = if let Some(ref id_ctx) = id_ctx_opt {
            let (_sk, _vk, ap) =
                humoco_market::derive_public_drop_keypair(&id_ctx.master_seed, &clean_drop_pub)
                    .map_err(|e| FrontendError::from(e.to_string()))?;
            let channels = sync_client::head_slot_capability(&client, canonical_url, &ap, "post")
                .await
                .ok()
                .filter(|cap| cap.authorized)
                .map(|_| vec!["post".to_string()])
                .unwrap_or_default();
            (ap, channels)
        } else {
            (String::new(), Vec::new())
        };

        let has_usable_reg = info.register_url.is_some()
            && (!registration_gates.is_empty() || info.registration.is_none());
        if authorized_channels.is_empty() && !has_usable_reg {
            last_error = Some(FrontendError::with_code(
                "error.sync.powDifficultyTooHigh",
                "Server does not offer a usable registration method",
            ));
            continue;
        }

        let registration_mode = if registration_gates.iter().any(|g| g == "pow") {
            Some("pow".to_string())
        } else if registration_gates.iter().any(|g| g == "email") {
            Some("email".to_string())
        } else {
            None
        };

        let safe_register_url = info
            .register_url
            .filter(|u| sync_client::validate_sync_url(u).is_ok());
        let primary = FrontendPublicSyncInfo {
            write_url: canonical_url.clone(),
            read_url: norm_read_url,
            drop_pub: clean_drop_pub,
            register_url: safe_register_url,
            access_pubkey,
            authorized_channels,
            is_starter_sync: is_starter,
            registration_mode,
            backup_ttl_days: is_starter.then_some(STARTER_BACKUP_DEFAULT_TTL_DAYS),
            registration_gates,
            pow_difficulty_bits,
        };
        let fallback_urls: Vec<String> = candidates[idx + 1..].to_vec();
        return Ok(FrontendSyncConnectCandidate {
            primary,
            fallback_urls,
            total_candidates,
        });
    }

    Err(last_error.unwrap_or_else(|| {
        FrontendError::with_code(
            "error.sync.noReachableServer",
            "Could not connect to any public sync server",
        )
    }))
}

pub async fn start_background_pow_connect_impl(
    raw_urls: Vec<String>,
    is_starter_sync: bool,
    password: Option<String>,
    state: &AppState,
    app: tauri::AppHandle,
) -> Result<FrontendSyncConnectStatus, FrontendError> {
    let auth = state.authorize_session(crate::state::RequiredAccess::Full, password.as_deref())?;
    let expected_generation = auth.generation();
    let worker_pw = auth.pw().map(|s| zeroize::Zeroizing::new(s.to_string()));
    let id_ctx = state.with_session_required(
        &auth.token,
        "Active wallet session changed before background sync connection",
        |service| SyncIdentityContext::from_service(service, auth.pw()),
    )?;

    let mut candidates = Vec::new();
    for raw in raw_urls {
        let Ok(canon) = humoco_market::canonicalize_write_url(&raw) else {
            continue;
        };
        if !candidates.contains(&canon) && sync_client::validate_sync_url(&canon).is_ok() {
            candidates.push(canon);
        }
    }
    if candidates.is_empty() {
        return Err(FrontendError::with_code(
            "error.sync.noCandidates",
            "No new sync servers available to connect",
        ));
    }

    let first_url = candidates[0].clone();
    let total = candidates.len();
    let initial = FrontendSyncConnectStatus {
        job_id: 0,
        phase: "probing".to_string(),
        server_host: extract_host_lower(&first_url),
        write_url: Some(first_url),
        register_url: None,
        registration_gates: Vec::new(),
        difficulty_bits: None,
        attempt: 1,
        total,
        high_load_fallback: false,
        is_starter_sync,
        error_code: None,
        error_message: None,
    };
    let (job_id, cancel_flag) = state.begin_sync_connect_job(initial);
    let initial_snapshot = state.get_sync_connect_status();
    let _ = app.emit("humoco://sync-connect-progress", initial_snapshot.clone());

    tauri::async_runtime::spawn(async move {
        let state_ref = app.state::<AppState>();
        let pw_ref = worker_pw.as_deref().map(String::as_str);
        let result = connect_sync_candidates_ordered(
            candidates,
            &id_ctx,
            is_starter_sync,
            pw_ref,
            expected_generation,
            job_id,
            &cancel_flag,
            &state_ref,
            Some(&app),
        )
        .await;

        let current_snap = state_ref.get_sync_connect_status();
        let final_status = match result {
            Ok(saved) => {
                if state_ref.is_generation_current(expected_generation) {
                    state_ref.wake_sync_coordinator(crate::state::SyncWakeRequest {
                        market: true,
                        post: true,
                        sync_backup: true,
                        lock_refresh: true,
                        ..Default::default()
                    });
                    let _ = app.emit("humoco://sync-status-updated", serde_json::Value::Null);
                }
                FrontendSyncConnectStatus {
                    job_id,
                    phase: "succeeded".to_string(),
                    server_host: extract_host_lower(&saved.write_url),
                    write_url: Some(saved.write_url),
                    register_url: saved.register_url,
                    registration_gates: saved.registration_gates,
                    difficulty_bits: saved.pow_difficulty_bits,
                    attempt: current_snap.attempt,
                    total: current_snap.total,
                    high_load_fallback: current_snap.high_load_fallback,
                    is_starter_sync,
                    error_code: None,
                    error_message: None,
                }
            }
            Err(e)
                if e.code == "error.sync.cancelled"
                    || cancel_flag.load(Ordering::Relaxed)
                    || !state_ref.is_generation_current(expected_generation) =>
            {
                log::info!(
                    "Background PoW connect cancelled (job_id={}, host={})",
                    job_id,
                    current_snap.server_host.as_deref().unwrap_or("")
                );
                FrontendSyncConnectStatus {
                    job_id,
                    phase: "cancelled".to_string(),
                    error_code: Some("error.sync.cancelled".to_string()),
                    error_message: Some("Sync connection cancelled".to_string()),
                    ..current_snap
                }
            }
            Err(e) => {
                log::warn!(
                    "Background PoW connect failed (job_id={}, host={}, code={}): {}",
                    job_id,
                    current_snap.server_host.as_deref().unwrap_or(""),
                    e.code,
                    e.message
                );
                FrontendSyncConnectStatus {
                    job_id,
                    phase: "failed".to_string(),
                    error_code: Some(e.code),
                    error_message: Some(e.message),
                    ..current_snap
                }
            }
        };

        if state_ref.finish_sync_connect_job(job_id, &cancel_flag, final_status.clone()) {
            let _ = app.emit("humoco://sync-connect-progress", final_status);
        }
    });

    Ok(initial_snapshot)
}

fn is_daily_registration_limit_snippet(snippet: &str) -> bool {
    if let Ok(val) = serde_json::from_str::<serde_json::Value>(snippet.trim()) {
        if val
            .get("code")
            .and_then(|v| v.as_str())
            .is_some_and(|c| c == "daily_registration_limit")
        {
            return true;
        }
    }
    let lower = snippet.to_ascii_lowercase();
    lower.contains("daily_registration_limit") || lower.contains("daily subnet registration limit")
}

/// Maps PoW registration errors cleanly without populating `retryAfterSecs` for daily subnet
/// limits so the global `rateLimitManager` does not freeze already-connected postboxes.
fn map_pow_registration_error(err: sync_client::SyncClientError) -> FrontendError {
    if let sync_client::SyncClientError::RateLimited { ref snippet, .. } = err {
        if is_daily_registration_limit_snippet(snippet) {
            return FrontendError::with_code(
                "error.sync.dailyRegistrationLimit",
                "Daily subnet registration limit reached on this postbox",
            );
        }
    }
    FrontendError::from(err)
}

#[allow(clippy::too_many_arguments)]
async fn complete_pow_registration_on_server(
    client: &reqwest::Client,
    canonical_url: &str,
    norm_read_url: &str,
    clean_drop_pub: &str,
    register_url: &str,
    registration_gates: &[String],
    master_seed: &[u8; 32],
    password: Option<&str>,
    is_starter_sync: bool,
    max_allowed_bits: u8,
    high_load_fallback: bool,
    attempt: usize,
    total: usize,
    job_id: u64,
    expected_generation: u64,
    cancel_flag: &Arc<AtomicBool>,
    state: &AppState,
    app: Option<&tauri::AppHandle>,
) -> Result<FrontendPublicSyncInfo, FrontendError> {
    if cancel_flag.load(Ordering::Relaxed) {
        return Err(FrontendError::with_code(
            "error.sync.cancelled",
            "Sync connection cancelled",
        ));
    }
    if !state.is_generation_current(expected_generation) {
        return Err(FrontendError::from("Wallet session locked".to_string()));
    }
    let (drop_sk, _drop_vk, access_pubkey) =
        humoco_market::derive_public_drop_keypair(master_seed, clean_drop_pub)
            .map_err(|e| FrontendError::from(e.to_string()))?;

    let metadata = PublicSyncSaveMetadata {
        is_starter_sync: Some(is_starter_sync),
        registration_mode: Some("pow".to_string()),
        backup_ttl_days: is_starter_sync.then_some(STARTER_BACKUP_DEFAULT_TTL_DAYS),
    };

    let mut expired_retries_left: u8 = 1;
    let (chal, nonce) = loop {
        let chal_res =
            sync_client::request_pow_challenge(client, register_url, &access_pubkey).await;
        let chal = match chal_res {
            Ok(c) => c,
            Err(sync_client::SyncClientError::HttpStatus { status: 409, .. }) => {
                // Key is already registered on this server; verify and reuse if authorized.
                if let Ok(cap) =
                    sync_client::head_slot_capability(client, canonical_url, &access_pubkey, "post")
                        .await
                {
                    if cap.authorized {
                        return save_public_sync_with_metadata_for_generation_impl(
                            canonical_url.to_string(),
                            norm_read_url.to_string(),
                            clean_drop_pub.to_string(),
                            Some(register_url.to_string()),
                            true,
                            Some(metadata),
                            Some(expected_generation),
                            password.map(str::to_string),
                            state,
                        )
                        .await;
                    }
                }
                return Err(FrontendError::with_code(
                    "error.sync.alreadyRegistered",
                    "Server reported conflict on registration",
                ));
            }
            Err(e) => return Err(map_pow_registration_error(e)),
        };

        if chal.difficulty_bits >= POW_HARD_REJECT_BITS {
            return Err(FrontendError::with_code(
                "error.sync.powDifficultyTooHigh",
                format!(
                    "Server requested PoW difficulty {} bits (hard limit < {} bits)",
                    chal.difficulty_bits, POW_HARD_REJECT_BITS
                ),
            ));
        }
        if chal.difficulty_bits > max_allowed_bits {
            return Err(FrontendError::with_code(
                "error.sync.powHighLoadDeferred",
                format!(
                    "Server PoW difficulty {} bits exceeds direct threshold {}",
                    chal.difficulty_bits, max_allowed_bits
                ),
            ));
        }

        emit_connect_progress(
            state,
            app,
            job_id,
            "solving_pow",
            Some(canonical_url),
            Some(register_url),
            registration_gates,
            Some(chal.difficulty_bits),
            attempt,
            total,
            high_load_fallback || chal.difficulty_bits > POW_DIRECT_MAX_BITS,
            is_starter_sync,
        );

        let timeout = if high_load_fallback || chal.difficulty_bits > POW_DIRECT_MAX_BITS {
            Duration::from_secs(POW_HIGH_LOAD_TIMEOUT_SECS)
        } else {
            Duration::from_secs(POW_DIRECT_TIMEOUT_SECS)
        };
        let cancel_worker = Arc::clone(cancel_flag);
        let chal_str = chal.challenge.clone();
        let diff = chal.difficulty_bits;
        let exp = Some(chal.expires_at).filter(|&v| v > 0);

        let solve_res = tokio::task::spawn_blocking(move || {
            solve_pow_challenge_blocking_with_expiry(&chal_str, diff, exp, &cancel_worker, timeout)
        })
        .await
        .map_err(|e| FrontendError::from(format!("PoW task join failed: {}", e)))?;

        match solve_res {
            Ok(nonce) => break (chal, nonce),
            Err(e)
                if e.code == "error.sync.powChallengeExpired"
                    && expired_retries_left > 0
                    && !cancel_flag.load(Ordering::Relaxed)
                    && state.is_generation_current(expected_generation) =>
            {
                expired_retries_left -= 1;
                continue;
            }
            Err(e) => return Err(e),
        }
    };

    if cancel_flag.load(Ordering::Relaxed) {
        return Err(FrontendError::with_code(
            "error.sync.cancelled",
            "Sync connection cancelled",
        ));
    }
    if !state.is_generation_current(expected_generation) {
        return Err(FrontendError::from(
            "Active wallet changed before PoW registration could be submitted".to_string(),
        ));
    }

    emit_connect_progress(
        state,
        app,
        job_id,
        "registering",
        Some(canonical_url),
        Some(register_url),
        registration_gates,
        Some(chal.difficulty_bits),
        attempt,
        total,
        high_load_fallback || chal.difficulty_bits > POW_DIRECT_MAX_BITS,
        is_starter_sync,
    );

    let msg =
        format_pow_registration_message(clean_drop_pub, &access_pubkey, &chal.challenge, &nonce);
    let sig_hex = hex::encode(drop_sk.sign(msg.as_bytes()).to_bytes());
    let submit_res = sync_client::submit_pow_registration(
        client,
        register_url,
        &access_pubkey,
        &chal.challenge,
        &nonce,
        &sig_hex,
    )
    .await
    .map_err(map_pow_registration_error)?;
    if !submit_res.registered {
        return Err(FrontendError::from(
            "Sync server rejected PoW registration".to_string(),
        ));
    }
    if cancel_flag.load(Ordering::Relaxed) {
        return Err(FrontendError::with_code(
            "error.sync.cancelled",
            "Sync connection cancelled",
        ));
    }

    save_public_sync_with_metadata_for_generation_impl(
        canonical_url.to_string(),
        norm_read_url.to_string(),
        clean_drop_pub.to_string(),
        Some(register_url.to_string()),
        true,
        Some(metadata),
        Some(expected_generation),
        password.map(str::to_string),
        state,
    )
    .await
}

#[cfg(test)]
struct SyncConnectAttemptGuard<'a> {
    state: &'a AppState,
    job_id: u64,
    token: Arc<AtomicBool>,
}

#[cfg(test)]
impl Drop for SyncConnectAttemptGuard<'_> {
    fn drop(&mut self) {
        let snap = self.state.get_sync_connect_status();
        let _ = self
            .state
            .finish_sync_connect_job(self.job_id, &self.token, snap);
    }
}

#[cfg(test)]
pub(crate) async fn connect_sync_candidates_impl(
    raw_candidates: Vec<String>,
    exclude_urls: Vec<String>,
    is_starter_sync: bool,
    password: Option<String>,
    state: &AppState,
    app: Option<&tauri::AppHandle>,
) -> Result<FrontendPublicSyncInfo, FrontendError> {
    let auth = state.authorize_session(crate::state::RequiredAccess::Full, password.as_deref())?;
    let expected_generation = auth.generation();
    let pw = auth.pw().map(str::to_string);
    let (job_id, cancel_flag) = state.begin_sync_connect_job(FrontendSyncConnectStatus::default());
    let _attempt_guard = SyncConnectAttemptGuard {
        state,
        job_id,
        token: Arc::clone(&cancel_flag),
    };

    let (id_ctx, existing_excluded) = state.with_session_required(
        &auth.token,
        "Active wallet session changed before sync connection",
        |service| {
            let id_ctx = SyncIdentityContext::from_service(service, pw.as_deref())?;
            let policy = state
                .get_or_load_security_policy(service, pw.as_deref())
                .map_err(FrontendError::from)?;
            let mut excl: HashSet<String> = exclude_urls
                .iter()
                .map(|u| {
                    humoco_market::canonicalize_write_url(u)
                        .map(|c| normalize_sync_url(&c))
                        .unwrap_or_else(|_| normalize_sync_url(u))
                })
                .filter(|u| !u.is_empty())
                .collect();
            for ps in &policy.public_syncs {
                if ps.enabled
                    && !crate::services::sync_endpoints::is_endpoint_revoked(&ps.status)
                    && !ps.authorized_channels.is_empty()
                {
                    let nw = normalize_sync_url(&ps.write_url);
                    if !nw.is_empty() {
                        excl.insert(nw);
                    }
                }
            }
            Ok((id_ctx, excl))
        },
    )?;

    let mut candidates: Vec<String> = Vec::new();
    for raw in raw_candidates {
        let Ok(canon) = humoco_market::canonicalize_write_url(&raw) else {
            continue;
        };
        let norm = normalize_sync_url(&canon);
        if norm.is_empty()
            || existing_excluded.contains(&norm)
            || candidates.contains(&canon)
            || sync_client::validate_sync_url(&canon).is_err()
        {
            continue;
        }
        candidates.push(canon);
    }
    if candidates.is_empty() {
        return Err(FrontendError::with_code(
            "error.sync.noCandidates",
            "No new sync servers available to connect",
        ));
    }

    // Strict decentralized random selection (never compare or pick lowest PoW across servers).
    candidates.shuffle(&mut rand::rngs::OsRng);

    connect_sync_candidates_ordered(
        candidates,
        &id_ctx,
        is_starter_sync,
        pw.as_deref(),
        expected_generation,
        job_id,
        &cancel_flag,
        state,
        app,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn connect_sync_candidates_ordered(
    candidates: Vec<String>,
    id_ctx: &SyncIdentityContext,
    is_starter_sync: bool,
    password: Option<&str>,
    expected_generation: u64,
    job_id: u64,
    cancel_flag: &Arc<AtomicBool>,
    state: &AppState,
    app: Option<&tauri::AppHandle>,
) -> Result<FrontendPublicSyncInfo, FrontendError> {
    let client = sync_client::create_sync_probe_client();
    let total = candidates.len();
    let mut high_load_candidates: Vec<HighLoadCandidate> = Vec::new();
    let mut last_error: Option<FrontendError> = None;

    // Pass 1: probe candidates in given order, connecting only to <= POW_DIRECT_MAX_BITS (25).
    for (idx, canonical_url) in candidates.iter().enumerate() {
        if cancel_flag.load(Ordering::Relaxed) {
            return Err(FrontendError::with_code(
                "error.sync.cancelled",
                "Sync connection cancelled",
            ));
        }
        if !state.is_generation_current(expected_generation) {
            return Err(FrontendError::from("Wallet session locked".to_string()));
        }

        emit_connect_progress(
            state,
            app,
            job_id,
            "probing",
            Some(canonical_url),
            None,
            &[],
            None,
            idx + 1,
            total,
            false,
            is_starter_sync,
        );

        let info = match sync_client::fetch_sync_info(&client, canonical_url).await {
            Ok(info) => info,
            Err(e) => {
                last_error = Some(FrontendError::from(e));
                continue;
            }
        };
        if info.revocation.is_some() {
            continue;
        }
        let norm_read_url = normalize_sync_url(&info.read_url);
        if sync_client::validate_sync_read_url(&norm_read_url).is_err() {
            continue;
        }
        let Ok(clean_drop_pub) = canonical_drop_pub_hex(&info.drop_pub) else {
            continue;
        };
        let Some(ref reg_url) = info.register_url else {
            continue;
        };
        let (all_gates, _) = usable_registration_gates(&info);
        let supports_pow = info
            .registration
            .as_ref()
            .is_some_and(|r| r.gates.iter().any(|g| g.trim().eq_ignore_ascii_case("pow")));
        if !supports_pow {
            continue;
        }
        let info_bits = info
            .registration
            .as_ref()
            .and_then(|r| r.pow_difficulty_bits)
            .unwrap_or(21);

        match classify_pow_difficulty(info_bits) {
            PowDifficultyTier::HardReject => {
                last_error = Some(FrontendError::with_code(
                    "error.sync.powDifficultyTooHigh",
                    format!(
                        "Server PoW difficulty {} bits exceeds safe maximum",
                        info_bits
                    ),
                ));
                continue;
            }
            PowDifficultyTier::HighLoadFallback => {
                high_load_candidates.push(HighLoadCandidate {
                    canonical_url: canonical_url.clone(),
                    read_url: norm_read_url,
                    drop_pub: clean_drop_pub,
                    register_url: reg_url.clone(),
                    registration_gates: all_gates,
                    difficulty_bits: info_bits,
                });
                continue;
            }
            PowDifficultyTier::Direct => {}
        }

        let outcome = match complete_pow_registration_on_server(
            &client,
            canonical_url,
            &norm_read_url,
            &clean_drop_pub,
            reg_url,
            &all_gates,
            &id_ctx.master_seed,
            password,
            is_starter_sync,
            POW_DIRECT_MAX_BITS,
            false,
            idx + 1,
            total,
            job_id,
            expected_generation,
            cancel_flag,
            state,
            app,
        )
        .await
        {
            Ok(saved) => PassOneOutcome::Connected(saved),
            Err(e) if e.code == "error.sync.powHighLoadDeferred" => {
                PassOneOutcome::DeferredHighLoad(HighLoadCandidate {
                    canonical_url: canonical_url.clone(),
                    read_url: norm_read_url,
                    drop_pub: clean_drop_pub,
                    register_url: reg_url.clone(),
                    registration_gates: all_gates,
                    difficulty_bits: POW_DIRECT_MAX_BITS + 1,
                })
            }
            Err(e) if e.code == "error.sync.cancelled" => return Err(e),
            Err(e) => PassOneOutcome::Failed(e),
        };

        match outcome {
            PassOneOutcome::Connected(saved) => {
                state.wake_sync_coordinator(crate::state::SyncWakeRequest {
                    market: true,
                    post: true,
                    sync_backup: true,
                    lock_refresh: true,
                    ..Default::default()
                });
                return Ok(saved);
            }
            PassOneOutcome::DeferredHighLoad(cand) => {
                high_load_candidates.push(cand);
            }
            PassOneOutcome::Failed(e) => {
                last_error = Some(e);
            }
        }
    }

    // Pass 2: Elevated spam-protection fallback (26-27 bits) only if no lighter server worked.
    let fb_total = high_load_candidates.len();
    for (idx, cand) in high_load_candidates.into_iter().enumerate() {
        if cancel_flag.load(Ordering::Relaxed) {
            return Err(FrontendError::with_code(
                "error.sync.cancelled",
                "Sync connection cancelled",
            ));
        }
        if !state.is_generation_current(expected_generation) {
            return Err(FrontendError::from("Wallet session locked".to_string()));
        }
        emit_connect_progress(
            state,
            app,
            job_id,
            "high_load_fallback",
            Some(&cand.canonical_url),
            Some(&cand.register_url),
            &cand.registration_gates,
            Some(cand.difficulty_bits),
            idx + 1,
            fb_total,
            true,
            is_starter_sync,
        );
        match complete_pow_registration_on_server(
            &client,
            &cand.canonical_url,
            &cand.read_url,
            &cand.drop_pub,
            &cand.register_url,
            &cand.registration_gates,
            &id_ctx.master_seed,
            password,
            is_starter_sync,
            POW_FALLBACK_MAX_BITS,
            true,
            idx + 1,
            fb_total,
            job_id,
            expected_generation,
            cancel_flag,
            state,
            app,
        )
        .await
        {
            Ok(saved) => {
                state.wake_sync_coordinator(crate::state::SyncWakeRequest {
                    market: true,
                    post: true,
                    sync_backup: true,
                    lock_refresh: true,
                    ..Default::default()
                });
                return Ok(saved);
            }
            Err(e) if e.code == "error.sync.cancelled" => return Err(e),
            Err(e) => {
                last_error = Some(e);
            }
        }
    }

    Err(last_error.unwrap_or_else(|| {
        FrontendError::with_code(
            "error.sync.noReachableServer",
            "Could not connect to any public sync server",
        )
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signature, Verifier, VerifyingKey};
    use std::path::PathBuf;
    use std::sync::Mutex as StdMutex;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    struct LocalTempDir(PathBuf);
    impl Drop for LocalTempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    fn make_temp_dir(prefix: &str) -> LocalTempDir {
        let p = std::env::temp_dir().join(format!("{prefix}_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&p).unwrap();
        LocalTempDir(p)
    }

    #[test]
    fn parse_sync_list_json_bytes_accepts_list_v1_and_rejects_invalid_or_recursive() {
        let valid_json = br#"{
            "schema": "humoco-sync-list-v1",
            "title": "Community Syncs",
            "servers": [
                "https://alpha.example.org",
                "https://nested.example.org/other.json",
                "http://insecure.example.org/sync.php",
                "https://192.168.1.5/sync.php",
                "https://beta.example.org/sub/sync.php"
            ]
        }"#;
        let parsed = parse_sync_list_json_bytes(valid_json).unwrap();
        assert!(!parsed.verified_manifest);
        assert_eq!(parsed.title.as_deref(), Some("Community Syncs"));
        assert_eq!(
            parsed.servers,
            vec![
                "https://alpha.example.org/sync.php".to_string(),
                "https://beta.example.org/sub/sync.php".to_string(),
            ]
        );

        let recursive_only =
            br#"{"schema":"humoco-sync-list-v1","servers":["https://evil.example/loop.json"]}"#;
        let err = parse_sync_list_json_bytes(recursive_only).unwrap_err();
        assert_eq!(err.code, "error.sync.emptyList");

        let wrong_schema = br#"{"schema":"other-v1","servers":["https://a.example.org"]}"#;
        let err_schema = parse_sync_list_json_bytes(wrong_schema).unwrap_err();
        assert_eq!(err_schema.code, "error.sync.invalidListFormat");

        let oversized = vec![b' '; sync_client::MAX_SYNC_LIST_JSON_BYTES + 1];
        let err_big = parse_sync_list_json_bytes(&oversized).unwrap_err();
        assert_eq!(err_big.code, "error.sync.listTooLarge");
    }

    #[test]
    fn classify_and_solve_pow_enforces_exact_tier_bounds_and_cancel() {
        assert_eq!(classify_pow_difficulty(25), PowDifficultyTier::Direct);
        assert_eq!(
            classify_pow_difficulty(26),
            PowDifficultyTier::HighLoadFallback
        );
        assert_eq!(
            classify_pow_difficulty(27),
            PowDifficultyTier::HighLoadFallback
        );
        assert_eq!(classify_pow_difficulty(28), PowDifficultyTier::HardReject);

        let never_cancel = AtomicBool::new(false);
        let too_high = solve_pow_challenge_blocking(
            "abc.28.9999999999.1.tag",
            POW_HARD_REJECT_BITS,
            &never_cancel,
            Duration::from_secs(5),
        )
        .unwrap_err();
        assert_eq!(too_high.code, "error.sync.powDifficultyTooHigh");

        let pre_cancelled = AtomicBool::new(true);
        let cancel_err = solve_pow_challenge_blocking(
            "abc.8.9999999999.1.tag",
            8,
            &pre_cancelled,
            Duration::from_secs(5),
        )
        .unwrap_err();
        assert_eq!(cancel_err.code, "error.sync.cancelled");

        let challenge = "pk.6.9999999999.rnd.tag";
        let nonce =
            solve_pow_challenge_blocking(challenge, 6, &never_cancel, Duration::from_secs(5))
                .unwrap();
        let mut hasher = Sha256::new();
        hasher.update(challenge.as_bytes());
        hasher.update(b":");
        hasher.update(nonce.as_bytes());
        let digest = hasher.finalize();
        assert!(leading_zero_bits(&digest) >= 6);
    }

    async fn read_http_request(
        stream: &mut tokio::net::TcpStream,
    ) -> (String, String, Vec<(String, String)>, Vec<u8>) {
        let mut buf = Vec::new();
        let mut chunk = [0u8; 4096];
        let mut header_end = None;
        while header_end.is_none() {
            let n = stream.read(&mut chunk).await.unwrap_or(0);
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..n]);
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                header_end = Some(pos + 4);
            }
        }
        let h_end = header_end.unwrap_or(buf.len());
        let header_str = String::from_utf8_lossy(&buf[..h_end]).to_string();
        let mut lines = header_str.lines();
        let req_line = lines.next().unwrap_or("");
        let mut parts = req_line.split_whitespace();
        let method = parts.next().unwrap_or("").to_string();
        let path = parts.next().unwrap_or("").to_string();
        let mut headers = Vec::new();
        let mut content_len = 0usize;
        for line in lines {
            if let Some((k, v)) = line.split_once(':') {
                let kl = k.trim().to_ascii_lowercase();
                let vt = v.trim().to_string();
                if kl == "content-length" {
                    content_len = vt.parse::<usize>().unwrap_or(0);
                }
                headers.push((kl, vt));
            }
        }
        while buf.len() < h_end + content_len {
            let n = stream.read(&mut chunk).await.unwrap_or(0);
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..n]);
        }
        let body = buf[h_end..buf.len().min(h_end + content_len)].to_vec();
        (method, path, headers, body)
    }

    async fn spawn_mock_pow_sync_server(
        difficulty_bits: u8,
    ) -> (
        String,
        Arc<StdMutex<Vec<String>>>,
        Arc<StdMutex<usize>>,
        tokio::task::JoinHandle<()>,
    ) {
        let sk = ed25519_dalek::SigningKey::from_bytes(&[difficulty_bits.wrapping_add(11); 32]);
        let drop_pub_hex = hex::encode(sk.verifying_key().to_bytes());
        let reg_keys = Arc::new(StdMutex::new(Vec::<String>::new()));
        let chal_reqs = Arc::new(StdMutex::new(0usize));

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let base_url = format!("http://127.0.0.1:{port}");
        let base_ret = base_url.clone();
        let reg_keys_srv = Arc::clone(&reg_keys);
        let chal_reqs_srv = Arc::clone(&chal_reqs);

        let handle = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let base_url = base_url.clone();
                let drop_pub_hex = drop_pub_hex.clone();
                let reg_keys = Arc::clone(&reg_keys_srv);
                let chal_reqs = Arc::clone(&chal_reqs_srv);
                tokio::spawn(async move {
                    let (method, path, headers, body) = read_http_request(&mut stream).await;
                    let resp_bytes = match (method.as_str(), path.as_str()) {
                        ("GET", "/sync.php?info") => {
                            let payload = serde_json::json!({
                                "protocol_version": 1,
                                "drop_pub": drop_pub_hex,
                                "read_url": format!("{base_url}/d"),
                                "register_url": format!("{base_url}/register"),
                                "channels": ["post", "card", "wot", "backup"],
                                "registration": {
                                    "gates": ["pow"],
                                    "pow_difficulty_bits": difficulty_bits,
                                }
                            })
                            .to_string();
                            format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                                payload.len(),
                                payload
                            )
                            .into_bytes()
                        }
                        ("HEAD", "/sync.php") => {
                            let pk = headers
                                .iter()
                                .find(|(k, _)| k == "x-drop-pubkey")
                                .map(|(_, v)| v.as_str())
                                .unwrap_or("");
                            let authorized = reg_keys.lock().unwrap().iter().any(|k| k == pk);
                            let val = if authorized { "true" } else { "false" };
                            format!(
                                "HTTP/1.1 200 OK\r\nX-Drop-Authorized: {val}\r\nContent-Length: 0\r\n\r\n"
                            )
                            .into_bytes()
                        }
                        ("POST", "/register/pow/challenge") => {
                            *chal_reqs.lock().unwrap() += 1;
                            let json_body: serde_json::Value =
                                serde_json::from_slice(&body).unwrap_or_default();
                            let pk = json_body["pubkey"].as_str().unwrap_or("");
                            let payload = serde_json::json!({
                                "challenge": format!("{pk}.{difficulty_bits}.9999999999.1.sig"),
                                "difficulty_bits": difficulty_bits,
                                "expires_at": 9999999999u64,
                            })
                            .to_string();
                            format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                                payload.len(),
                                payload
                            )
                            .into_bytes()
                        }
                        ("POST", "/register/pow/submit") => {
                            let json_body: serde_json::Value =
                                serde_json::from_slice(&body).unwrap_or_default();
                            let pk = json_body["pubkey"].as_str().unwrap_or("").to_string();
                            let chal = json_body["challenge"].as_str().unwrap_or("");
                            let nonce = json_body["nonce"].as_str().unwrap_or("");
                            let sig_hex = json_body["signature"].as_str().unwrap_or("");
                            let msg = format!(
                                "HUMOCO-SYNC-POW-REG-V1\n{}\n{}\n{}\n{}",
                                drop_pub_hex.trim().to_ascii_lowercase(),
                                pk.trim().to_ascii_lowercase(),
                                chal.trim(),
                                nonce.trim()
                            );
                            let pk_bytes: [u8; 32] = hex::decode(&pk).unwrap().try_into().unwrap();
                            let sig_bytes: [u8; 64] =
                                hex::decode(sig_hex).unwrap().try_into().unwrap();
                            let vk = VerifyingKey::from_bytes(&pk_bytes).unwrap();
                            let sig = Signature::from_bytes(&sig_bytes);
                            vk.verify(msg.as_bytes(), &sig).unwrap();
                            let mut h = Sha256::new();
                            h.update(chal.as_bytes());
                            h.update(b":");
                            h.update(nonce.as_bytes());
                            assert!(leading_zero_bits(&h.finalize()) >= difficulty_bits);
                            reg_keys.lock().unwrap().push(pk);
                            let payload = serde_json::json!({
                                "registered": true,
                                "profile": "free",
                                "channels": ["post", "card", "wot", "backup"]
                            })
                            .to_string();
                            format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                                payload.len(),
                                payload
                            )
                            .into_bytes()
                        }
                        _ => b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n".to_vec(),
                    };
                    let _ = stream.write_all(&resp_bytes).await;
                });
            }
        });
        (base_ret, reg_keys, chal_reqs, handle)
    }

    #[tokio::test]
    async fn connect_sync_candidates_rejects_28bit_defers_26bit_and_persists_pow_registration() {
        let dir = make_temp_dir("starter_pow_e2e");
        let pw = "MasterPw123!";
        let (mut svc, _) = human_money_core::test_utils::setup_service_with_profile(
            &dir.0,
            &human_money_core::test_utils::ACTORS.alice,
            "Alice",
            pw,
        );
        svc.unlock_session(pw, 600).unwrap();
        let state = crate::test_support::create_test_state(svc);

        // 1. 28-bit server must be hard-rejected even as sole candidate.
        let (b28, _rk28, ch28, h28) = spawn_mock_pow_sync_server(28).await;
        let err28 = connect_sync_candidates_impl(
            vec![format!("{b28}/sync.php")],
            Vec::new(),
            true,
            Some(pw.to_string()),
            &state,
            None,
        )
        .await
        .unwrap_err();
        assert_eq!(err28.code, "error.sync.powDifficultyTooHigh");
        assert_eq!(*ch28.lock().unwrap(), 0);
        h28.abort();

        // 2. Between a 26-bit elevated-spam-protection server and a 4-bit server, Pass 1 must
        // connect to 4-bit without calling /pow/challenge on the 26-bit server regardless of shuffle order.
        let (b26, _rk26, ch26, h26) = spawn_mock_pow_sync_server(26).await;
        let (b4, rk4, _ch4, h4) = spawn_mock_pow_sync_server(4).await;
        let saved = connect_sync_candidates_impl(
            vec![format!("{b26}/sync.php"), format!("{b4}/sync.php")],
            Vec::new(),
            true,
            Some(pw.to_string()),
            &state,
            None,
        )
        .await
        .unwrap();
        h26.abort();
        h4.abort();

        assert_eq!(saved.write_url, format!("{b4}/sync.php"));
        assert!(saved.is_starter_sync);
        assert_eq!(saved.registration_mode.as_deref(), Some("pow"));
        assert_eq!(saved.backup_ttl_days, Some(90));
        assert_eq!(
            *ch26.lock().unwrap(),
            0,
            "26-bit server must be deferred behind lighter server"
        );
        assert_eq!(rk4.lock().unwrap().len(), 1);
    }

    #[test]
    fn parse_sync_list_json_bytes_verifies_signed_release_manifest_envelope() {
        use base64::Engine;
        let sk = ed25519_dalek::SigningKey::from_bytes(&[0x42; 32]);
        let pk_hex = hex::encode(sk.verifying_key().to_bytes());
        let backup_hex = hex::encode(
            ed25519_dalek::SigningKey::from_bytes(&[0x43; 32])
                .verifying_key()
                .to_bytes(),
        );
        let payload_json = serde_json::json!({
            "schema_version": 1,
            "manifest_seq": 5,
            "published_at": "2026-12-04T00:00:00Z",
            "app": {
                "version": "0.6.5",
                "release_url": "https://github.com/Human-Money-Project/human-money-app/releases/tag/v0.6.5"
            },
            "sync": {
                "latest_version": "0.1.6",
                "min_protocol_version": 1,
                "php_zip_url": "https://example.org/sync.zip",
                "php_zip_sha256": "0000000000000000000000000000000000000000000000000000000000000000",
                "release_url": "https://example.org/sync"
            },
            "starter_sync_urls": ["https://s1.example.org", "http://bad.example.org/sync.php"]
        });
        let payload_bytes = serde_json::to_vec(&payload_json).unwrap();
        let payload_b64 = base64::engine::general_purpose::STANDARD.encode(&payload_bytes);
        let mut signed_msg = b"HUMOCO-RELEASE-MANIFEST-V1\n".to_vec();
        signed_msg.extend_from_slice(&payload_bytes);
        let sig_hex = hex::encode(sk.sign(&signed_msg).to_bytes());
        let envelope_bytes = serde_json::to_vec(&serde_json::json!({
            "payload_b64": payload_b64,
            "key_id": crate::services::release_keys::ACTIVE_RELEASE_KEY_ID,
            "sig": sig_hex,
        }))
        .unwrap();

        let parsed =
            parse_sync_list_json_bytes_with_keys(&envelope_bytes, &pk_hex, &backup_hex).unwrap();
        assert!(parsed.verified_manifest);
        assert_eq!(
            parsed.servers,
            vec!["https://s1.example.org/sync.php".to_string()]
        );

        // Tampered key MUST NOT verify as a signed manifest and falls back to invalidListFormat.
        let wrong_pk_hex = hex::encode([0x11; 32]);
        let err = parse_sync_list_json_bytes_with_keys(&envelope_bytes, &wrong_pk_hex, &backup_hex)
            .unwrap_err();
        assert_eq!(err.code, "error.sync.invalidListFormat");
    }

    #[test]
    fn leading_zero_bits_and_sync_list_size_boundaries() {
        assert_eq!(leading_zero_bits(&[]), 0);
        assert_eq!(leading_zero_bits(&[0xff]), 0);
        assert_eq!(leading_zero_bits(&[0x7f]), 1);
        assert_eq!(leading_zero_bits(&[0x00, 0x0f]), 12);
        assert_eq!(leading_zero_bits(&[0x00, 0x00, 0x01, 0xff]), 23);

        let prefix =
            r#"{"schema":"humoco-sync-list-v1","servers":["https://s1.example.org"],"title":""#;
        let suffix = r#""}"#;
        let exact_pad = sync_client::MAX_SYNC_LIST_JSON_BYTES - prefix.len() - suffix.len();
        let exact_bytes = format!("{prefix}{}{suffix}", "a".repeat(exact_pad));
        assert_eq!(exact_bytes.len(), sync_client::MAX_SYNC_LIST_JSON_BYTES);
        let parsed = parse_sync_list_json_bytes(exact_bytes.as_bytes()).unwrap();
        assert_eq!(
            parsed.servers,
            vec!["https://s1.example.org/sync.php".to_string()]
        );

        let over_bytes = format!("{exact_bytes} ");
        assert_eq!(over_bytes.len(), sync_client::MAX_SYNC_LIST_JSON_BYTES + 1);
        let err = parse_sync_list_json_bytes(over_bytes.as_bytes()).unwrap_err();
        assert_eq!(err.code, "error.sync.listTooLarge");
    }

    #[tokio::test]
    async fn connect_sync_candidates_runs_high_load_fallback_and_aborts_on_generation_change() {
        let dir = make_temp_dir("starter_pow_fallback_gen");
        let pw = "MasterPw123!";
        let (mut svc, _) = human_money_core::test_utils::setup_service_with_profile(
            &dir.0,
            &human_money_core::test_utils::ACTORS.alice,
            "Alice",
            pw,
        );
        svc.unlock_session(pw, 600).unwrap();
        let state = crate::test_support::create_test_state(svc);

        // 1. Dynamic escalation: info says 26 bits (deferred in Pass 1) -> Pass 2 fallback runs.
        // We reuse challenge_bits = 4 inside a custom mock that advertises 26 in ?info so solving stays fast!
        let sk = ed25519_dalek::SigningKey::from_bytes(&[0x77; 32]);
        let drop_pub_hex = hex::encode(sk.verifying_key().to_bytes());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let base_url = format!("http://127.0.0.1:{port}");
        let srv_url = base_url.clone();
        let dp_srv = drop_pub_hex.clone();
        let handle = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let srv_url = srv_url.clone();
                let dp = dp_srv.clone();
                tokio::spawn(async move {
                    let (method, path, _headers, body) = read_http_request(&mut stream).await;
                    let resp_bytes = match (method.as_str(), path.as_str()) {
                        ("GET", "/sync.php?info") => {
                            let p = serde_json::json!({
                                "protocol_version": 1,
                                "drop_pub": dp,
                                "read_url": format!("{srv_url}/d"),
                                "register_url": format!("{srv_url}/register"),
                                "channels": ["post", "card", "wot", "backup"],
                                "registration": { "gates": ["pow"], "pow_difficulty_bits": 26 }
                            })
                            .to_string();
                            format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{}", p.len(), p).into_bytes()
                        }
                        ("HEAD", "/sync.php") => b"HTTP/1.1 200 OK\r\nX-Drop-Authorized: true\r\nX-Drop-Authorized-Channels: post,card,wot,backup\r\nContent-Length: 0\r\n\r\n".to_vec(),
                        ("POST", "/register/pow/challenge") => {
                            let j: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
                            let pk = j["pubkey"].as_str().unwrap_or("");
                            let p = serde_json::json!({
                                "challenge": format!("{pk}.4.9999999999.1.sig"),
                                "difficulty_bits": 4,
                                "expires_at": 9999999999u64,
                            }).to_string();
                            format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{}", p.len(), p).into_bytes()
                        }
                        ("POST", "/register/pow/submit") => {
                            let p = serde_json::json!({ "registered": true, "profile": "free", "channels": ["post", "card", "wot", "backup"] }).to_string();
                            format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{}", p.len(), p).into_bytes()
                        }
                        _ => b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n".to_vec(),
                    };
                    stream.write_all(&resp_bytes).await.unwrap();
                });
            }
        });

        let saved = connect_sync_candidates_impl(
            vec![format!("{base_url}/sync.php")],
            Vec::new(),
            true,
            Some(pw.to_string()),
            &state,
            None,
        )
        .await
        .unwrap();
        handle.abort();
        assert_eq!(saved.write_url, format!("{base_url}/sync.php"));

        let dir2 = make_temp_dir("starter_pow_gen_bump");
        let (mut svc2, _) = human_money_core::test_utils::setup_service_with_profile(
            &dir2.0,
            &human_money_core::test_utils::ACTORS.bob,
            "Bob",
            pw,
        );
        svc2.unlock_session(pw, 600).unwrap();
        let state2 = crate::test_support::create_test_state(svc2);
        let (job_id, cancel_tok) =
            state2.begin_sync_connect_job(FrontendSyncConnectStatus::default());
        // Bump generation while simulating mid-PoW session switch before save_public_sync_with_metadata_for_generation_impl
        let stale_gen = state2.current_session_generation();
        state2.session_generation.fetch_add(1, Ordering::SeqCst);
        let err = complete_pow_registration_on_server(
            &sync_client::create_sync_probe_client(),
            "https://unused.example.org/sync.php",
            "https://unused.example.org/d",
            &"aa".repeat(32),
            "https://unused.example.org/register",
            &[],
            &[0x11; 32],
            Some(pw),
            true,
            POW_DIRECT_MAX_BITS,
            false,
            1,
            1,
            job_id,
            stale_gen,
            &cancel_tok,
            &state2,
            None,
        )
        .await
        .unwrap_err();
        assert!(state2.finish_sync_connect_job(
            job_id,
            &cancel_tok,
            FrontendSyncConnectStatus::default(),
        ));
        assert!(
            err.message.contains("locked"),
            "Expected session lock/change error, got: {err:?}"
        );
        let policy = state2
            .get_or_load_security_policy(&mut state2.lock_service().unwrap(), Some(pw))
            .unwrap();
        assert!(
            policy.public_syncs.is_empty(),
            "No public sync may be written after session switch"
        );
    }

    #[test]
    fn solve_pow_prehashed_matches_naive_sha256_and_enforces_expiry_margin() {
        let cancel = AtomicBool::new(false);
        let challenge = "abc123-challenge";
        let bits = 10u8;
        let nonce = solve_pow_challenge_blocking_with_expiry(
            challenge,
            bits,
            Some(current_unix_secs() + POW_EXPIRY_SAFETY_MARGIN_SECS + 60),
            &cancel,
            Duration::from_secs(5),
        )
        .expect("should solve low-difficulty challenge");

        // Independent naive SHA-256 verification
        let digest = Sha256::digest(format!("{challenge}:{nonce}").as_bytes());
        assert!(
            leading_zero_bits(&digest) >= bits,
            "nonce {nonce} did not satisfy {bits} leading zero bits"
        );

        // Inside the expiry safety margin -> must abort with error.sync.powChallengeExpired
        let err = solve_pow_challenge_blocking_with_expiry(
            challenge,
            bits,
            Some(current_unix_secs() + POW_EXPIRY_SAFETY_MARGIN_SECS - 1),
            &cancel,
            Duration::from_secs(5),
        )
        .unwrap_err();
        assert_eq!(err.code, "error.sync.powChallengeExpired");
    }

    #[test]
    fn usable_registration_gates_filters_unusable_pow_while_keeping_other_gates() {
        let info = sync_client::SyncServerInfo {
            protocol_version: Some(1),
            drop_pub: "aa".repeat(32),
            read_url: "https://s.example.org/d".to_string(),
            register_url: Some("https://s.example.org/register".to_string()),
            channels: vec!["post".to_string()],
            revocation: None,
            lock: None,
            registration: Some(sync_client::SyncServerRegistrationInfo {
                gates: vec![" Email ".to_string(), "POW".to_string(), "code".to_string()],
                pow_difficulty_bits: Some(POW_HARD_REJECT_BITS),
            }),
        };
        let (gates, bits) =
            crate::services::sync_engine::channel_reader::usable_registration_gates(&info);
        assert_eq!(gates, vec!["email".to_string(), "code".to_string()]);
        assert_eq!(bits, Some(POW_HARD_REJECT_BITS));

        // Positive boundary: difficulty just below hard-reject cap must keep "pow".
        let mut usable = info.clone();
        usable.registration = Some(sync_client::SyncServerRegistrationInfo {
            gates: vec![" Email ".to_string(), "POW".to_string(), "code".to_string()],
            pow_difficulty_bits: Some(POW_HARD_REJECT_BITS - 1),
        });
        let (usable_gates, usable_bits) =
            crate::services::sync_engine::channel_reader::usable_registration_gates(&usable);
        assert_eq!(
            usable_gates,
            vec!["email".to_string(), "pow".to_string(), "code".to_string()]
        );
        assert_eq!(usable_bits, Some(POW_HARD_REJECT_BITS - 1));
    }

    #[test]
    fn sync_connect_job_lifecycle_supersedes_cancels_resets_and_throttles_recheck() {
        let dir = make_temp_dir("sync_connect_job_lifecycle");
        let (svc, _) = human_money_core::test_utils::setup_service_with_profile(
            &dir.0,
            &human_money_core::test_utils::ACTORS.alice,
            "Alice",
            "pw",
        );
        let state = crate::test_support::create_test_state(svc);
        let (job1, tok1) = state.begin_sync_connect_job(FrontendSyncConnectStatus {
            phase: "solving_pow".to_string(),
            server_host: Some("first.example.org".to_string()),
            ..Default::default()
        });
        assert!(!tok1.load(Ordering::SeqCst));
        assert_eq!(state.get_sync_connect_status().job_id, job1);

        // Starting job2 supersedes and cancels job1
        let (job2, tok2) = state.begin_sync_connect_job(FrontendSyncConnectStatus {
            phase: "solving_pow".to_string(),
            server_host: Some("second.example.org".to_string()),
            ..Default::default()
        });
        assert!(job2 > job1);
        assert!(tok1.load(Ordering::SeqCst));
        assert!(!tok2.load(Ordering::SeqCst));

        // Explicit cancel marks job2 token
        let cancelled = state.cancel_active_sync_connect();
        assert_eq!(
            cancelled.as_ref().map(|s| s.phase.as_str()),
            Some("cancelled")
        );
        assert!(tok2.load(Ordering::SeqCst));

        // Logout reset clears status back to idle
        state.reset_sync_connect_on_logout();
        assert_eq!(state.get_sync_connect_status().phase, "idle");

        // Recheck throttle allows first call and rejects immediate second call
        assert!(state.try_acquire_pending_auth_recheck_slot(Duration::from_secs(10)));
        assert!(!state.try_acquire_pending_auth_recheck_slot(Duration::from_secs(10)));
    }

    #[test]
    fn map_pow_registration_error_detects_daily_limit_without_cooldown_details() {
        let rl_daily = sync_client::SyncClientError::RateLimited {
            status: 429,
            retry_after_secs: 43200,
            context: "requesting PoW challenge".to_string(),
            snippet: r#"{"error":"Daily subnet registration limit reached","code":"daily_registration_limit"}"#.to_string(),
        };
        let mapped = map_pow_registration_error(rl_daily);
        assert_eq!(mapped.code, "error.sync.dailyRegistrationLimit");
        assert!(
            !mapped.details.contains_key("retryAfterSecs"),
            "dailyRegistrationLimit must not trigger global rateLimitManager cooldown"
        );

        let rl_legacy_text = sync_client::SyncClientError::RateLimited {
            status: 429,
            retry_after_secs: 3600,
            context: "requesting PoW challenge".to_string(),
            snippet: r#"{"error":"Daily subnet registration limit reached"}"#.to_string(),
        };
        assert_eq!(
            map_pow_registration_error(rl_legacy_text).code,
            "error.sync.dailyRegistrationLimit"
        );

        let rl_normal = sync_client::SyncClientError::RateLimited {
            status: 429,
            retry_after_secs: 15,
            context: "requesting PoW challenge".to_string(),
            snippet: r#"{"error":"Too many requests"}"#.to_string(),
        };
        let mapped_normal = map_pow_registration_error(rl_normal);
        assert_eq!(mapped_normal.code, "error.sync.rateLimited");
        assert_eq!(
            mapped_normal.details.get("retryAfterSecs").map(String::as_str),
            Some("15")
        );
    }

    #[tokio::test]
    async fn connect_sync_candidates_falls_back_on_daily_limit_and_reports_single_server_error() {
        let dir = make_temp_dir("starter_daily_limit_fallback");
        let pw = "MasterPw123!";
        let (mut svc, _) = human_money_core::test_utils::setup_service_with_profile(
            &dir.0,
            &human_money_core::test_utils::ACTORS.alice,
            "Alice",
            pw,
        );
        svc.unlock_session(pw, 600).unwrap();
        let state = crate::test_support::create_test_state(svc);
        let auth = state
            .authorize_session(crate::state::RequiredAccess::Full, Some(pw))
            .unwrap();
        let id_ctx = state
            .with_session_required(&auth.token, "session", |s| {
                SyncIdentityContext::from_service(s, auth.pw())
            })
            .unwrap();
        let expected_gen = auth.generation();
        let cancel = Arc::new(AtomicBool::new(false));

        // Server 1 always returns 429 daily_registration_limit on PoW challenge.
        let sk1 = ed25519_dalek::SigningKey::from_bytes(&[0x55; 32]);
        let dp1 = hex::encode(sk1.verifying_key().to_bytes());
        let l1 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base1 = format!("http://127.0.0.1:{}", l1.local_addr().unwrap().port());
        let b1 = base1.clone();
        let h1 = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = l1.accept().await else {
                    break;
                };
                let b1 = b1.clone();
                let dp1 = dp1.clone();
                tokio::spawn(async move {
                    let (method, path, _headers, _body) = read_http_request(&mut stream).await;
                    let resp = match (method.as_str(), path.as_str()) {
                        ("GET", "/sync.php?info") => {
                            let p = serde_json::json!({
                                "protocol_version": 1,
                                "drop_pub": dp1,
                                "read_url": format!("{b1}/d"),
                                "register_url": format!("{b1}/register"),
                                "channels": ["post", "card"],
                                "registration": { "gates": ["pow"], "pow_difficulty_bits": 4 }
                            })
                            .to_string();
                            format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{}", p.len(), p)
                        }
                        ("POST", "/register/pow/challenge") => {
                            let p = r#"{"error":"Daily subnet registration limit reached","code":"daily_registration_limit"}"#;
                            format!("HTTP/1.1 429 Too Many Requests\r\nRetry-After: 43200\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}", p.len(), p)
                        }
                        _ => "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n".to_string(),
                    };
                    stream.write_all(resp.as_bytes()).await.unwrap();
                });
            }
        });

        // Single-server attempt returns error.sync.dailyRegistrationLimit without retryAfterSecs.
        let single_err = connect_sync_candidates_ordered(
            vec![format!("{base1}/sync.php")],
            &id_ctx,
            true,
            Some(pw),
            expected_gen,
            1,
            &cancel,
            &state,
            None,
        )
        .await
        .unwrap_err();
        assert_eq!(single_err.code, "error.sync.dailyRegistrationLimit");
        assert!(!single_err.details.contains_key("retryAfterSecs"));

        // Multi-server list skips server 1 and succeeds on server 2.
        let (base2, _reg2, _chal_reqs2, h2) = spawn_mock_pow_sync_server(4).await;
        let saved = connect_sync_candidates_ordered(
            vec![format!("{base1}/sync.php"), format!("{base2}/sync.php")],
            &id_ctx,
            true,
            Some(pw),
            expected_gen,
            2,
            &cancel,
            &state,
            None,
        )
        .await
        .unwrap();
        assert_eq!(saved.write_url, format!("{base2}/sync.php"));

        h1.abort();
        h2.abort();
    }
}
