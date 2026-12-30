//! Lightweight `16 KiB` Postbox `seal` channel synchronization and unified 4-way
//! multi-device live lockdown enforcement.
//!
//! Decoupled from `sync_backup_enabled`, `wifi_only`, and Core `SyncStatus::PendingUpload`:
//! - Never calls `AppService::acknowledge_seal_sync`.
//! - Uses strict `If-Match` CAS on `PUT seal`; on `412 Precondition Failed` always fetches,
//!   decrypts, and classifies remote state instead of overwriting.
//! - Immediately enforces `SupersededByHandover`, `ConcurrentCloneDetected`, and
//!   `ForkDetected` atomically (persist lock + wipe Quick-PIN → logout + clear caches →
//!   release profile lock / stop local peer → emit `humoco://security-lockdown`).

use std::collections::{HashMap, HashSet};

use chrono::Utc;
use human_money_core::models::seal::{
    RemoteSealClassification, SEAL_CHANNEL_PADDED_BYTES, SealLockReason,
};
use serde::{Deserialize, Serialize};
use tauri::{Emitter, Manager};

use crate::models::FrontendError;
use crate::services::common::{
    DropChannelSigner, normalize_sync_url, own_sync_to_frontend_descriptor,
};
use crate::services::sync_endpoints::resolve_active_prioritized_sync_descriptors;
use crate::session::SessionToken;
use crate::settings::WalletSyncAlert;
use crate::state::{
    AppState, RequiredAccess, STORE_SEAL_SYNC_STATE, StoredSealSyncState, load_store_or_default,
    save_store,
};
use crate::sync_client::{
    PutSlotOutcome, SlotFetchResult, create_sync_http_client, create_sync_probe_client,
    current_unix_timestamp, generate_sync_nonce, get_slot_bounded, head_slot_capability, put_slot,
};

pub const SECURITY_LOCKDOWN_EVENT: &str = "humoco://security-lockdown";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SecurityLockdownEventPayload {
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_epoch: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_seed_recovery: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mirror_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder_name: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SealSyncPassResult {
    pub checked_mirrors: usize,
    pub uploaded_to: usize,
    pub locked_down: bool,
    pub lock_reason: Option<SealLockReason>,
    pub stale_backup_detected: bool,
    pub errors: Vec<String>,
}

fn seal_lock_reason_from_classification(
    classification: &RemoteSealClassification,
) -> Option<SealLockReason> {
    match classification {
        RemoteSealClassification::SupersededByHandover {
            target_epoch,
            is_seed_recovery,
        } => Some(SealLockReason::SupersededByHandover {
            target_epoch: *target_epoch,
            is_seed_recovery: *is_seed_recovery,
            detected_at: Utc::now().to_rfc3339(),
        }),
        RemoteSealClassification::ConcurrentCloneDetected => {
            Some(SealLockReason::ConcurrentCloneDetected {
                detected_at: Utc::now().to_rfc3339(),
            })
        }
        RemoteSealClassification::ForkDetected => Some(SealLockReason::ForkDetected),
        RemoteSealClassification::StaleLocalBackup { .. }
        | RemoteSealClassification::Synchronized
        | RemoteSealClassification::LocalIsNewer => None,
    }
}

/// Runs an immediate `poll_and_sync_seal_impl(..., force_upload = true)` within `timeout`
/// and maps any resulting lockdown back into its concrete `FrontendError` instead of
/// swallowing re-lockdowns behind `Ok(...)`. Timeouts or offline errors stay non-fatal.
pub(crate) async fn run_immediate_seal_sync_and_propagate_lock(
    state: &AppState,
    app: Option<&tauri::AppHandle>,
    password: String,
    timeout: std::time::Duration,
) -> Result<(), FrontendError> {
    if let Ok(Ok(res)) = tokio::time::timeout(
        timeout,
        poll_and_sync_seal_impl(state, app, Some(password), true),
    )
    .await
    {
        if res.locked_down {
            let reason = res.lock_reason.unwrap_or(SealLockReason::ForkDetected);
            return Err(crate::services::post_service::outbox::map_seal_lock_error(
                reason,
            ));
        }
    }
    Ok(())
}

/// Applies a remote state classification uniformly across Postbox `seal`, Postbox `backup`,
/// and the HMNN virtual-voucher state anchor.
///
/// Returns `Ok(true)` when a hard lockdown (`handover` / `clone` / `fork`) was persisted and
/// the active session was closed immediately.
#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_remote_seal_classification(
    state: &AppState,
    app: Option<&tauri::AppHandle>,
    session: &SessionToken,
    pw: Option<&str>,
    classification: &RemoteSealClassification,
    mirror_url: &str,
    remote_epoch_hint: Option<u32>,
    _remote_tx_nonce_hint: Option<u64>,
    local_epoch: u32,
    local_tx_nonce: u64,
    has_signed_ack_proof: bool,
) -> Result<bool, FrontendError> {
    if let Some(lock_reason) = seal_lock_reason_from_classification(classification) {
        let (reason, target_epoch, is_seed_recovery) = match &lock_reason {
            SealLockReason::SupersededByHandover {
                target_epoch,
                is_seed_recovery,
                ..
            } => (
                "handover".to_string(),
                Some(*target_epoch),
                Some(*is_seed_recovery),
            ),
            SealLockReason::ConcurrentCloneDetected { .. } => {
                ("clone".to_string(), remote_epoch_hint, None)
            }
            SealLockReason::ForkDetected => ("fork".to_string(), remote_epoch_hint, None),
        };
        let payload = SecurityLockdownEventPayload {
            reason,
            target_epoch,
            is_seed_recovery,
            mirror_url: (!mirror_url.is_empty()).then(|| mirror_url.to_string()),
            folder_name: None,
        };
        return execute_atomic_security_lockdown(state, app, session, pw, lock_reason, payload);
    }

    match classification {
        RemoteSealClassification::StaleLocalBackup {
            remote_epoch,
            remote_tx_nonce,
        } => {
            let alert = WalletSyncAlert {
                kind: "stale_local_backup".to_string(),
                mirror_write_url: mirror_url.to_string(),
                remote_epoch: Some(*remote_epoch),
                remote_tx_nonce: Some(*remote_tx_nonce),
                local_epoch,
                local_tx_nonce,
                detected_at: Utc::now().to_rfc3339(),
                has_signed_ack_proof,
            };
            state.mutate_internal_lifecycle_for_session(session, pw, |lc| {
                lc.pending_restore_l2_reconciliation = true;
                lc.wallet_sync_alert = Some(alert);
                true
            })?;
            if let Some(app_handle) = app {
                let _ = app_handle.emit("humoco://backup-updated", serde_json::Value::Null);
            }
            Ok(false)
        }
        _ => Ok(false),
    }
}

fn execute_atomic_security_lockdown(
    state: &AppState,
    app: Option<&tauri::AppHandle>,
    session: &SessionToken,
    pw: Option<&str>,
    lock_reason: SealLockReason,
    mut payload: SecurityLockdownEventPayload,
) -> Result<bool, FrontendError> {
    let (should_lockdown, folder_name) = {
        let mut service = state.lock_service()?;
        state.sync_if_core_locked(&service);
        if !state.is_session_current(session, &service) {
            return Ok(false);
        }
        let folder = service.active_profile_folder_name().ok();
        if let Err(err) = service.persist_seal_lock_reason(lock_reason, pw) {
            log::error!(
                "Failed to persist security lockdown reason ({}): {}",
                payload.reason,
                err
            );
            return Err(FrontendError::from(err));
        }
        // Invalidate the session and clear caches atomically while holding `service` lock.
        service.logout();
        state.clear_all_caches();
        (true, folder)
    };

    if !should_lockdown {
        return Ok(false);
    }

    state.release_profile_lock();
    state.clear_sync_cooldown();
    state.stop_local_peer_host();

    if let (Some(app_handle), Some(folder)) = (app, folder_name.as_deref()) {
        if let Ok(config_dir) = app_handle.path().app_config_dir() {
            let backend = crate::biometric::SystemBiometricBackend::new(app);
            crate::pin_keystore::wipe_daily_auth_for_profile(
                &backend,
                &config_dir,
                folder,
                Some(state),
            );
        }
    }
    if let Some(app_handle) = app {
        payload.folder_name = folder_name;
        let _ = app_handle.emit(SECURITY_LOCKDOWN_EVENT, &payload);
    }
    Ok(true)
}

/// Collects active `seal` targets across own + `market_selected_syncs` + `public_syncs`.
///
/// Passes `channel_filter = None` so Option-B inheritance covers every Postbox where the
/// account is authorized for at least one channel. Never includes unsolicited foreign
/// lock-only notaries.
pub(crate) fn collect_seal_sync_targets(
    security_policy: &crate::settings::SecurityPolicy,
    own_sync_descriptor: Option<&humoco_market::DropDescriptor>,
    own_sunset_at: Option<u64>,
) -> Vec<humoco_market::DropDescriptor> {
    let own_fe =
        own_sync_descriptor.and_then(|d| own_sync_to_frontend_descriptor(d, own_sunset_at));
    let resolved = resolve_active_prioritized_sync_descriptors(
        security_policy,
        own_fe.as_ref(),
        &[],
        None,
        None,
    );
    let mut targets = Vec::new();
    let mut seen_write_urls = HashSet::new();
    for desc in resolved {
        let norm_write = normalize_sync_url(&desc.write_url);
        if norm_write.is_empty() || !seen_write_urls.insert(norm_write) {
            continue;
        }
        targets.push(desc.into());
    }
    targets
}

struct SealSyncPrep {
    targets: Vec<humoco_market::DropDescriptor>,
    envelope_bytes: Vec<u8>,
    local_seal_hash: String,
    local_epoch: u32,
    local_tx_nonce: u64,
    local_instance_id: String,
    local_is_seed_recovery: bool,
    takeover_confirmed_epoch: Option<u32>,
    sync_backup_enabled: bool,
    my_ed_sk: ed25519_dalek::SigningKey,
    master_seed: zeroize::Zeroizing<[u8; 32]>,
    seal_sync_state: StoredSealSyncState,
    probe_lock_pubs: HashMap<String, String>,
}

fn load_seal_sync_prep(
    state: &AppState,
    session: &SessionToken,
    pw: Option<&str>,
) -> Result<Option<SealSyncPrep>, FrontendError> {
    state.with_session_required(
        session,
        "Active wallet session changed before starting seal sync",
        |service| {
            let security_policy = state
                .get_or_load_security_policy(service, pw)
                .map_err(FrontendError::from)?;
            let own_desc_opt = state.get_or_load_own_sync_descriptor(service, pw)?;
            let own_sunset_at = state.get_or_load_own_sync_sunset_at(service, pw)?;
            let targets =
                collect_seal_sync_targets(&security_policy, own_desc_opt.as_ref(), own_sunset_at);
            if targets.is_empty() {
                return Ok(None);
            }
            if service
                .get_seal_lock_reason(pw)
                .map_err(FrontendError::from)?
                .is_some()
            {
                return Ok(None);
            }
            let (envelope_bytes, local_seal_hash, local_epoch, local_tx_nonce) = service
                .export_encrypted_seal_envelope(pw)
                .map_err(FrontendError::from)?;
            let (my_ed_sk, local_instance_id) = service
                .with_wallet_and_identity(|w, id| {
                    (id.signing_key.clone(), w.local_instance_id.clone())
                })
                .map_err(FrontendError::from)?;
            let local_is_seed_recovery = service
                .is_current_epoch_seed_recovery(pw)
                .map_err(FrontendError::from)?;
            let master_seed = zeroize::Zeroizing::new(my_ed_sk.to_bytes());
            let mut stored_state: StoredSealSyncState =
                load_store_or_default(service, STORE_SEAL_SYNC_STATE, pw)
                    .map_err(FrontendError::from)?;
            let mut normalized = std::collections::BTreeMap::new();
            for (raw_url, m) in std::mem::take(&mut stored_state.mirrors_by_write_url) {
                normalized.insert(normalize_sync_url(&raw_url), m);
            }
            stored_state.mirrors_by_write_url = normalized;

            let lc = state
                .get_or_load_internal_lifecycle(service, pw)
                .map_err(FrontendError::from)?;
            let mut probe_lock_pubs = HashMap::new();
            for probe in lc.l2_probe_cache.values() {
                if !probe.delegation_valid {
                    continue;
                }
                let norm_write = normalize_sync_url(&probe.write_url);
                let lp = probe.lock_pub.trim().to_ascii_lowercase();
                if !norm_write.is_empty() && !lp.is_empty() {
                    probe_lock_pubs.insert(norm_write, lp);
                }
            }

            Ok(Some(SealSyncPrep {
                targets,
                envelope_bytes,
                local_seal_hash,
                local_epoch,
                local_tx_nonce,
                local_instance_id,
                local_is_seed_recovery,
                takeover_confirmed_epoch: lc.takeover_confirmed_epoch,
                sync_backup_enabled: security_policy.sync_backup_enabled,
                my_ed_sk,
                master_seed,
                seal_sync_state: stored_state,
                probe_lock_pubs,
            }))
        },
    )
}

pub(crate) fn record_wallet_sync_alert_preserving_higher(
    lc: &mut crate::settings::InternalLifecycleState,
    alert: WalletSyncAlert,
) -> bool {
    let cur_rank = lc
        .wallet_sync_alert
        .as_ref()
        .map(|cur| match cur.kind.as_str() {
            "fork_detected" | "stale_local_backup" => 2u8,
            "anchor_expired" => 1u8,
            _ => 0u8,
        });
    let next_rank = match alert.kind.as_str() {
        "fork_detected" | "stale_local_backup" => 2u8,
        "anchor_expired" => 1u8,
        _ => 0u8,
    };
    if cur_rank.is_some_and(|r| r > next_rank) {
        return false;
    }
    lc.wallet_sync_alert = Some(alert);
    true
}

#[allow(clippy::too_many_arguments)]
fn record_server_rollback_alert(
    state: &AppState,
    app: Option<&tauri::AppHandle>,
    session: &SessionToken,
    pw: Option<&str>,
    mirror_url: &str,
    remote_epoch: Option<u32>,
    remote_tx_nonce: Option<u64>,
    local_epoch: u32,
    local_tx_nonce: u64,
) -> Result<(), FrontendError> {
    let alert = WalletSyncAlert {
        kind: "server_rollback".to_string(),
        mirror_write_url: mirror_url.to_string(),
        remote_epoch,
        remote_tx_nonce,
        local_epoch,
        local_tx_nonce,
        detected_at: Utc::now().to_rfc3339(),
        has_signed_ack_proof: true,
    };
    state.mutate_internal_lifecycle_for_session(session, pw, |lc| {
        record_wallet_sync_alert_preserving_higher(lc, alert)
    })?;
    if let Some(app_handle) = app {
        let _ = app_handle.emit("humoco://backup-updated", serde_json::Value::Null);
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn try_refine_same_device_fork_via_backup(
    client: &reqwest::Client,
    state: &AppState,
    session: &SessionToken,
    pw: Option<&str>,
    desc: &humoco_market::DropDescriptor,
    cap_pubkey: &str,
    master_seed: &[u8; 32],
) -> Option<RemoteSealClassification> {
    let crate::services::backup_service::RemoteBackupFetchOutcome::Ready(container) =
        crate::services::backup_service::fetch_and_merge_backup_slot_strict(
            client,
            &desc.read_url,
            cap_pubkey,
            master_seed,
            None,
        )
        .await
    else {
        return None;
    };
    let manifest_bytes = human_money_core::hex::decode(&container.manifest_hex).ok()?;
    let refined = state
        .with_session(session, |service| {
            let report = service
                .inspect_mnemonic_backup_with_unlocked_identity(&manifest_bytes, pw)
                .map_err(FrontendError::from)?;
            service
                .classify_remote_seal_chain(&report.manifest.seal, &report.manifest.seal_chain, pw)
                .map_err(FrontendError::from)
        })
        .ok()??;
    matches!(refined, RemoteSealClassification::StaleLocalBackup { .. }).then_some(refined)
}

#[allow(clippy::too_many_arguments)]
async fn fetch_and_inspect_remote_seal(
    client: &reqwest::Client,
    state: &AppState,
    app: Option<&tauri::AppHandle>,
    session: &SessionToken,
    pw: Option<&str>,
    desc: &humoco_market::DropDescriptor,
    norm_write: &str,
    cap_pubkey: &str,
    prep: &SealSyncPrep,
    existing_mirror: Option<&crate::state::SealMirrorState>,
    has_signed_ack_proof: bool,
) -> Result<
    (
        Option<RemoteSealClassification>,
        Option<String>,
        Option<(u32, u64)>,
        bool,
    ),
    FrontendError,
> {
    let fetch = match get_slot_bounded(
        client,
        &desc.read_url,
        cap_pubkey,
        "seal",
        None,
        SEAL_CHANNEL_PADDED_BYTES,
    )
    .await
    {
        Ok(res) => res,
        Err(err) => {
            state.record_origin_cooldown_for_channel_error(&desc.write_url, "seal", &err);
            return Err(FrontendError::from(format!(
                "GET seal failed on {}: {}",
                desc.write_url, err
            )));
        }
    };

    let (bytes, etag) = match fetch {
        // Always compute SHA-256 content ETag for subsequent PUT If-Match: PHP shared hosting
        // static GET responses emit opaque Apache/Nginx ETags that cause permanent 412 loops.
        SlotFetchResult::Modified { bytes, etag: _ } => {
            let content_etag = crate::sync_client::slot_content_etag(&bytes);
            (bytes, Some(content_etag))
        }
        SlotFetchResult::NotFound => return Ok((None, None, None, false)),
        SlotFetchResult::NotModified => {
            return Ok((
                Some(RemoteSealClassification::Synchronized),
                None,
                None,
                false,
            ));
        }
    };

    let report = state.with_session_required(
        session,
        "Active wallet session changed during seal inspection",
        |service| {
            service
                .inspect_encrypted_seal_envelope(&bytes, pw)
                .map_err(FrontendError::from)
        },
    )?;

    if has_signed_ack_proof {
        if let Some(m) = existing_mirror {
            if (
                report.remote_seal.payload.epoch,
                report.remote_seal.payload.tx_nonce,
            ) < (m.last_synced_epoch, m.last_synced_tx_nonce)
            {
                record_server_rollback_alert(
                    state,
                    app,
                    session,
                    pw,
                    norm_write,
                    Some(report.remote_seal.payload.epoch),
                    Some(report.remote_seal.payload.tx_nonce),
                    prep.local_epoch,
                    prep.local_tx_nonce,
                )?;
            }
        }
    }

    let mut classification = report.classification;
    if matches!(classification, RemoteSealClassification::ForkDetected)
        && report.remote_seal.payload.instance_id == prep.local_instance_id
        && prep.sync_backup_enabled
    {
        if let Some(refined) = try_refine_same_device_fork_via_backup(
            client,
            state,
            session,
            pw,
            desc,
            cap_pubkey,
            &prep.master_seed,
        )
        .await
        {
            classification = refined;
        }
    }

    let locked_down = apply_remote_seal_classification(
        state,
        app,
        session,
        pw,
        &classification,
        norm_write,
        Some(report.remote_seal.payload.epoch),
        Some(report.remote_seal.payload.tx_nonce),
        prep.local_epoch,
        prep.local_tx_nonce,
        has_signed_ack_proof,
    )?;

    let remote_coords = (
        report.remote_seal.payload.epoch,
        report.remote_seal.payload.tx_nonce,
    );
    Ok((Some(classification), etag, Some(remote_coords), locked_down))
}

/// Best-effort online check across all configured Postbox targets of a locked local profile
/// (read-only via `FileStorage`, never holding `state.service` across `.await`) returning the
/// highest cryptographically valid remote seal epoch found within `timeout`.
pub(crate) async fn probe_max_remote_seal_epoch_for_locked_profile(
    profile_dir: &std::path::Path,
    password: &str,
    timeout: std::time::Duration,
) -> Option<u32> {
    if !profile_dir.is_dir() || password.is_empty() {
        return None;
    }
    let storage = human_money_core::storage::FileStorage::new(profile_dir.to_path_buf());
    let auth = human_money_core::AuthMethod::Password(password);
    let (_wallet, identity) =
        human_money_core::Wallet::load(&storage, &auth, "takeover-probe".to_string()).ok()?;
    let security_policy: crate::settings::SecurityPolicy = storage
        .load_blob(
            crate::state::STORE_SECURITY_POLICY.tier,
            &auth,
            crate::state::STORE_SECURITY_POLICY.key,
        )
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    let stored_admin: Option<crate::state::StoredSyncAdmin> = storage
        .load_blob(
            crate::state::STORE_SYNC_ADMIN.tier,
            &auth,
            crate::state::STORE_SYNC_ADMIN.key,
        )
        .ok()
        .and_then(|bytes| {
            serde_json::from_slice::<Option<crate::state::StoredSyncAdmin>>(&bytes)
                .ok()
                .flatten()
        });
    let own_desc = crate::state::active_own_sync_descriptor(stored_admin.as_ref());
    let own_sunset = crate::state::active_own_sync_sunset_at(stored_admin.as_ref());
    let targets = collect_seal_sync_targets(&security_policy, own_desc.as_ref(), own_sunset);
    if targets.is_empty() {
        return None;
    }

    let my_ed_sk = identity.signing_key.clone();
    let master_seed = zeroize::Zeroizing::new(my_ed_sk.to_bytes());
    let probe_client = create_sync_probe_client();
    let deadline = tokio::time::Instant::now() + timeout;
    let mut join_set = tokio::task::JoinSet::new();

    for desc in targets {
        let signer = DropChannelSigner::new(&master_seed, &my_ed_sk, &desc);
        let Ok(cap_pubkey) = signer.derive_slot_pubkey() else {
            continue;
        };
        let client = probe_client.clone();
        let read_url = desc.read_url;
        let id = identity.clone();
        join_set.spawn(async move {
            let Ok(SlotFetchResult::Modified { bytes, .. }) = get_slot_bounded(
                &client,
                &read_url,
                &cap_pubkey,
                "seal",
                None,
                SEAL_CHANNEL_PADDED_BYTES,
            )
            .await
            else {
                return None;
            };
            let Ok(env) = human_money_core::models::seal::decrypt_seal_sync_envelope(&id, &bytes)
            else {
                return None;
            };
            if env.seal.payload.user_id == id.user_id
                && matches!(
                    env.seal.verify_integrity(
                        &id.user_id,
                        &id.user_id,
                        &env.seal.payload.instance_id,
                    ),
                    Ok(human_money_core::models::seal::SealValidationResult::Valid)
                )
            {
                Some(env.seal.payload.epoch)
            } else {
                None
            }
        });
    }

    let mut max_epoch: Option<u32> = None;
    while let Ok(Some(join_res)) = tokio::time::timeout_at(deadline, join_set.join_next()).await {
        if let Ok(Some(ep)) = join_res {
            max_epoch = Some(max_epoch.map_or(ep, |cur| cur.max(ep)));
        }
    }
    join_set.abort_all();
    max_epoch
}

/// Polls and updates the lightweight `16 KiB` Postbox `seal` channel independently of
/// `sync_backup_enabled` and `wifi_only`.
pub(crate) async fn poll_and_sync_seal_impl(
    state: &AppState,
    app: Option<&tauri::AppHandle>,
    password: Option<String>,
    force_upload: bool,
) -> Result<SealSyncPassResult, FrontendError> {
    let _seal_guard = state.seal_op_lock.lock().await;
    let (session, resolved_pw) =
        state.authorize_and_begin_session_secret(RequiredAccess::Unlocked, password.as_deref())?;
    let pw = resolved_pw.as_deref().map(String::as_str);

    let Some(mut prep) = load_seal_sync_prep(state, &session, pw)? else {
        return Ok(SealSyncPassResult::default());
    };

    let probe_client = create_sync_probe_client();
    let client = create_sync_http_client();
    let mut result = SealSyncPassResult::default();
    let mut state_dirty = false;

    for desc in prep.targets.clone() {
        if !state.is_generation_current(session.generation) {
            break;
        }
        let norm_write = normalize_sync_url(&desc.write_url);
        if state.is_origin_cooling_down(&desc.write_url, std::time::Instant::now())
            || state.is_origin_channel_write_unauthorized(
                &desc.write_url,
                "seal",
                std::time::Instant::now(),
            )
        {
            continue;
        }

        let signer = DropChannelSigner::new(&prep.master_seed, &prep.my_ed_sk, &desc);
        let Ok(cap_pubkey) = signer.derive_slot_pubkey() else {
            continue;
        };

        let cap =
            match head_slot_capability(&probe_client, &desc.write_url, &cap_pubkey, "seal").await {
                Ok(c) => c,
                Err(err) => {
                    state.record_origin_cooldown_for_channel_error(&desc.write_url, "seal", &err);
                    result
                        .errors
                        .push(format!("HEAD seal failed on {}: {}", desc.write_url, err));
                    continue;
                }
            };
        result.checked_mirrors += 1;

        if !cap.authorized {
            state.record_write_unauthorized_channel(&desc.write_url, "seal", 900);
            continue;
        }
        state.clear_write_unauthorized_channel(&desc.write_url, "seal");

        let remote_etag = cap
            .slot_etag
            .as_deref()
            .map(|e| e.trim().trim_matches('"').to_string())
            .filter(|s| !s.is_empty());
        let existing_mirror = prep
            .seal_sync_state
            .mirrors_by_write_url
            .get(&norm_write)
            .cloned();
        let has_signed_ack = existing_mirror
            .as_ref()
            .and_then(|m| m.last_slot_ack.as_ref())
            .is_some();
        if has_signed_ack
            && remote_etag.is_none()
            && existing_mirror
                .as_ref()
                .and_then(|m| m.last_seal_etag.as_deref())
                .is_some()
        {
            record_server_rollback_alert(
                state,
                app,
                &session,
                pw,
                &norm_write,
                None,
                None,
                prep.local_epoch,
                prep.local_tx_nonce,
            )?;
        }
        let local_behind_mirror = existing_mirror.as_ref().is_some_and(|m| {
            (prep.local_epoch, prep.local_tx_nonce) < (m.last_synced_epoch, m.last_synced_tx_nonce)
        });
        let needs_get = remote_etag.is_some()
            && (local_behind_mirror
                || existing_mirror
                    .as_ref()
                    .and_then(|m| m.last_seal_etag.as_deref())
                    != remote_etag.as_deref()
                || existing_mirror
                    .as_ref()
                    .and_then(|m| m.last_sealed_hash.as_deref())
                    .is_none());

        let mut inspected_classification: Option<RemoteSealClassification> = None;
        let mut remote_seal_coords: Option<(u32, u64)> = None;
        let mut effective_etag = remote_etag.clone();
        if needs_get {
            match fetch_and_inspect_remote_seal(
                &client,
                state,
                app,
                &session,
                pw,
                &desc,
                &norm_write,
                &cap_pubkey,
                &prep,
                existing_mirror.as_ref(),
                has_signed_ack,
            )
            .await
            {
                Ok((cls, fetched_etag, coords, locked_down)) => {
                    if locked_down {
                        result.locked_down = true;
                        result.lock_reason =
                            cls.as_ref().and_then(seal_lock_reason_from_classification);
                        return Ok(result);
                    }
                    if cls.is_none() {
                        // Remote returned 404 after HEAD: reset ETag so PUT uses If-Match: none.
                        effective_etag = None;
                    } else if let Some(fe) = fetched_etag {
                        effective_etag = Some(fe);
                    }
                    inspected_classification = cls;
                    remote_seal_coords = coords;
                }
                Err(err) => {
                    result.errors.push(err.message);
                    continue;
                }
            }
        }

        match inspected_classification {
            Some(RemoteSealClassification::StaleLocalBackup { .. }) => {
                result.stale_backup_detected = true;
                continue;
            }
            Some(RemoteSealClassification::Synchronized) => {
                let entry = prep
                    .seal_sync_state
                    .mirrors_by_write_url
                    .entry(norm_write)
                    .or_default();
                entry.last_seal_etag = effective_etag;
                entry.last_sealed_hash = Some(prep.local_seal_hash.clone());
                entry.last_synced_epoch = prep.local_epoch;
                entry.last_synced_tx_nonce = prep.local_tx_nonce;
                state_dirty = true;
                continue;
            }
            _ => {}
        }

        // Protect Device A's Epoch-0 seal during initial SeedOnlyRecovery when a remote backup
        // exists on this mirror: never overwrite the seal before the user can restore that backup.
        // An explicitly confirmed device takeover for this exact epoch supersedes that guard.
        if prep.local_is_seed_recovery
            && prep.takeover_confirmed_epoch != Some(prep.local_epoch)
            && existing_mirror.is_none()
            && matches!(
                inspected_classification,
                Some(RemoteSealClassification::LocalIsNewer)
            )
        {
            match head_slot_capability(&probe_client, &desc.write_url, &cap_pubkey, "backup").await
            {
                Ok(backup_cap) if backup_cap.slot_etag.is_some() => {
                    let (remote_epoch, remote_tx_nonce) = remote_seal_coords.unwrap_or((0, 0));
                    let stale_cls = RemoteSealClassification::StaleLocalBackup {
                        remote_epoch,
                        remote_tx_nonce,
                    };
                    let _ = apply_remote_seal_classification(
                        state,
                        app,
                        &session,
                        pw,
                        &stale_cls,
                        &norm_write,
                        Some(remote_epoch),
                        Some(remote_tx_nonce),
                        prep.local_epoch,
                        prep.local_tx_nonce,
                        has_signed_ack,
                    )?;
                    result.stale_backup_detected = true;
                    continue;
                }
                Ok(_) => {}
                Err(err) => {
                    result.errors.push(format!(
                        "HEAD backup pre-check failed on {}: {}",
                        desc.write_url, err
                    ));
                    continue;
                }
            }
        }

        let hash_differs = existing_mirror
            .as_ref()
            .and_then(|m| m.last_sealed_hash.as_deref())
            != Some(prep.local_seal_hash.as_str());
        let needs_put = matches!(
            inspected_classification,
            Some(RemoteSealClassification::LocalIsNewer)
        ) || hash_differs
            || effective_etag.is_none()
            || force_upload;

        if !needs_put {
            continue;
        }

        let now_secs = current_unix_timestamp();
        let nonce = generate_sync_nonce();
        let signed =
            match signer.sign_request("PUT", "seal", now_secs, &nonce, &prep.envelope_bytes) {
                Ok(s) => s,
                Err(err) => {
                    result.errors.push(format!(
                        "Sign PUT seal failed for {}: {}",
                        desc.write_url, err
                    ));
                    continue;
                }
            };
        let if_match_val = effective_etag.as_deref().unwrap_or("none");
        match put_slot(
            &client,
            &desc.write_url,
            &signed,
            "seal",
            &prep.envelope_bytes,
            Some(if_match_val),
        )
        .await
        {
            Ok(PutSlotOutcome::Saved { etag, slot_ack, .. }) => {
                state.clear_write_unauthorized_channel(&desc.write_url, "seal");
                let normalized_etag = etag
                    .map(|e| e.trim().trim_matches('"').to_string())
                    .filter(|s| !s.is_empty());
                let verified_ack = slot_ack.filter(|ack| {
                    let (Some(expected_lp), Some(e)) = (
                        prep.probe_lock_pubs.get(&norm_write),
                        normalized_etag.as_deref(),
                    ) else {
                        return false;
                    };
                    ack.verify(expected_lp, &cap_pubkey, "seal", e)
                });
                let entry = prep
                    .seal_sync_state
                    .mirrors_by_write_url
                    .entry(norm_write)
                    .or_default();
                entry.last_seal_etag = normalized_etag;
                entry.last_sealed_hash = Some(prep.local_seal_hash.clone());
                entry.last_synced_epoch = prep.local_epoch;
                entry.last_synced_tx_nonce = prep.local_tx_nonce;
                if verified_ack.is_some() {
                    entry.last_slot_ack = verified_ack;
                }
                state_dirty = true;
                result.uploaded_to += 1;
            }
            Ok(PutSlotOutcome::PreconditionFailed { .. }) => {
                // CAS race: never blind-overwrite; immediately fetch, inspect, and classify.
                match fetch_and_inspect_remote_seal(
                    &client,
                    state,
                    app,
                    &session,
                    pw,
                    &desc,
                    &norm_write,
                    &cap_pubkey,
                    &prep,
                    existing_mirror.as_ref(),
                    has_signed_ack,
                )
                .await
                {
                    Ok((cls, fetched_etag, _remote_coords, locked_down)) => {
                        if locked_down {
                            result.locked_down = true;
                            result.lock_reason =
                                cls.as_ref().and_then(seal_lock_reason_from_classification);
                            return Ok(result);
                        }
                        if matches!(cls, Some(RemoteSealClassification::StaleLocalBackup { .. })) {
                            result.stale_backup_detected = true;
                        } else if matches!(cls, Some(RemoteSealClassification::Synchronized)) {
                            let entry = prep
                                .seal_sync_state
                                .mirrors_by_write_url
                                .entry(norm_write)
                                .or_default();
                            entry.last_seal_etag = fetched_etag;
                            entry.last_sealed_hash = Some(prep.local_seal_hash.clone());
                            entry.last_synced_epoch = prep.local_epoch;
                            entry.last_synced_tx_nonce = prep.local_tx_nonce;
                            state_dirty = true;
                        }
                    }
                    Err(err) => result.errors.push(err.message),
                }
            }
            Err(err) => {
                state.record_origin_cooldown_for_channel_error(&desc.write_url, "seal", &err);
                result
                    .errors
                    .push(format!("PUT seal failed on {}: {}", desc.write_url, err));
            }
        }
    }

    if state_dirty {
        let _ = state.with_session(&session, |service| {
            save_store(service, STORE_SEAL_SYNC_STATE, &prep.seal_sync_state, pw)
                .map_err(FrontendError::from)
        })?;
    }

    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex as StdMutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    struct TempDirGuard(std::path::PathBuf);
    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[derive(Default)]
    struct MockPostboxState {
        seal_blob: Option<Vec<u8>>,
        seal_etag: Option<String>,
        opaque_get_etag: Option<String>,
        last_put_if_match: Option<String>,
        backup_blob: Option<Vec<u8>>,
        put_count: usize,
        force_next_put_412: bool,
    }

    async fn read_http_request(
        stream: &mut tokio::net::TcpStream,
    ) -> Option<(String, String, HashMap<String, String>, Vec<u8>)> {
        let mut buf = Vec::with_capacity(4096);
        let mut tmp = [0u8; 4096];
        let header_end = loop {
            let n = stream.read(&mut tmp).await.ok()?;
            if n == 0 {
                return None;
            }
            buf.extend_from_slice(&tmp[..n]);
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos + 4;
            }
        };
        let header_str = String::from_utf8_lossy(&buf[..header_end]).to_string();
        let mut lines = header_str.split("\r\n");
        let req_line = lines.next()?;
        let mut parts = req_line.split_whitespace();
        let method = parts.next()?.to_string();
        let path = parts.next()?.to_string();
        let mut headers = HashMap::new();
        for line in lines {
            if let Some((k, v)) = line.split_once(':') {
                headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
            }
        }
        let content_len = headers
            .get("content-length")
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(0);
        let mut body = buf[header_end..].to_vec();
        while body.len() < content_len {
            let n = stream.read(&mut tmp).await.ok()?;
            if n == 0 {
                break;
            }
            body.extend_from_slice(&tmp[..n]);
        }
        body.truncate(content_len);
        Some((method, path, headers, body))
    }

    async fn spawn_mock_seal_postbox(
        shared: Arc<StdMutex<MockPostboxState>>,
        drop_pub_hex: String,
    ) -> (humoco_market::DropDescriptor, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let base_url = format!("http://127.0.0.1:{}", addr.port());
        let handle = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let st = Arc::clone(&shared);
                tokio::spawn(async move {
                    let Some((method, path, headers, body)) = read_http_request(&mut stream).await
                    else {
                        return;
                    };
                    let (status_line, extra_headers, resp_body) = match method.as_str() {
                        "HEAD" => {
                            let guard = st.lock().unwrap();
                            let is_backup_head =
                                headers.get("x-channel").is_some_and(|v| v == "backup");
                            let max_bytes = if is_backup_head { 262144 } else { 16384 };
                            let mut hdrs = format!(
                                "X-Drop-Authorized: true\r\nX-Channel-Max-Bytes: {max_bytes}\r\nX-Channel-TTL-Days: 365\r\n"
                            );
                            if is_backup_head {
                                if let Some(ref b_blob) = guard.backup_blob {
                                    let b_etag = crate::sync_client::slot_content_etag(b_blob);
                                    hdrs.push_str(&format!("ETag: \"{b_etag}\"\r\n"));
                                }
                            } else if let Some(ref etag) = guard.seal_etag {
                                hdrs.push_str(&format!("ETag: \"{etag}\"\r\n"));
                            }
                            ("200 OK", hdrs, Vec::new())
                        }
                        "GET" if path.ends_with(".seal.bin") => {
                            let guard = st.lock().unwrap();
                            if let Some(ref blob) = guard.seal_blob {
                                let get_etag = guard
                                    .opaque_get_etag
                                    .as_deref()
                                    .or(guard.seal_etag.as_deref());
                                let hdrs = match get_etag {
                                    Some(etag) => format!(
                                        "Content-Type: application/octet-stream\r\nETag: \"{etag}\"\r\n"
                                    ),
                                    None => {
                                        "Content-Type: application/octet-stream\r\n".to_string()
                                    }
                                };
                                ("200 OK", hdrs, blob.clone())
                            } else {
                                ("404 Not Found", String::new(), Vec::new())
                            }
                        }
                        "GET" if path.ends_with(".backup.bin") => {
                            let guard = st.lock().unwrap();
                            if let Some(ref blob) = guard.backup_blob {
                                (
                                    "200 OK",
                                    "Content-Type: application/octet-stream\r\n".to_string(),
                                    blob.clone(),
                                )
                            } else {
                                ("404 Not Found", String::new(), Vec::new())
                            }
                        }
                        "PUT" => {
                            let mut guard = st.lock().unwrap();
                            guard.put_count += 1;
                            let if_match = headers
                                .get("if-match")
                                .map(|s| s.trim().trim_matches('"').to_string());
                            guard.last_put_if_match = if_match.clone();
                            if guard.force_next_put_412 {
                                guard.force_next_put_412 = false;
                                let etag_hdr = guard
                                    .seal_etag
                                    .as_ref()
                                    .map(|e| format!("ETag: \"{e}\"\r\n"))
                                    .unwrap_or_default();
                                ("412 Precondition Failed", etag_hdr, Vec::new())
                            } else {
                                // Match real Rust/PHP Postbox contract: If-Match validates SHA-256 content ETag.
                                let cur = guard
                                    .seal_blob
                                    .as_ref()
                                    .map(|b| crate::sync_client::slot_content_etag(b))
                                    .or_else(|| guard.seal_etag.clone())
                                    .unwrap_or_else(|| "none".into());
                                let matches =
                                    if_match.as_deref().is_none_or(|m| m == "*" || m == cur);
                                if !matches {
                                    (
                                        "412 Precondition Failed",
                                        format!("ETag: \"{cur}\"\r\n"),
                                        Vec::new(),
                                    )
                                } else {
                                    let new_etag = crate::sync_client::slot_content_etag(&body);
                                    guard.seal_blob = Some(body);
                                    guard.seal_etag = Some(new_etag.clone());
                                    (
                                        "200 OK",
                                        format!("ETag: \"{new_etag}\"\r\n"),
                                        b"{}".to_vec(),
                                    )
                                }
                            }
                        }
                        _ => ("404 Not Found", String::new(), Vec::new()),
                    };
                    let head = format!(
                        "HTTP/1.1 {status_line}\r\n{extra_headers}Content-Length: {}\r\nConnection: close\r\n\r\n",
                        resp_body.len()
                    );
                    let _ = stream.write_all(head.as_bytes()).await;
                    if !resp_body.is_empty() {
                        let _ = stream.write_all(&resp_body).await;
                    }
                    let _ = stream.flush().await;
                });
            }
        });
        let desc = humoco_market::DropDescriptor {
            write_url: format!("{base_url}/sync"),
            read_url: format!("{base_url}/sync"),
            drop_pub: drop_pub_hex,
            slot_id: None,
        };
        (desc, handle)
    }

    fn setup_profile_with_seal_target(
        dir: &std::path::Path,
        pw: &str,
        desc: &humoco_market::DropDescriptor,
        sync_backup_enabled: bool,
        enable_pin: bool,
    ) -> (AppState, String) {
        let mut svc = crate::test_support::setup_test_app(
            dir,
            "Alice",
            crate::test_support::ALICE_PHRASE,
            pw,
        );
        let folder = svc.active_profile_folder_name().unwrap();
        if enable_pin {
            svc.enable_secondary_auth(pw, "1234", human_money_core::SecondaryScope::DailyPay)
                .unwrap();
        }
        svc.unlock_session(pw, 600).unwrap();
        let state = crate::test_support::create_test_state(svc);
        let mut service = state.lock_service().unwrap();
        let mut policy = state
            .get_or_load_security_policy(&mut service, Some(pw))
            .unwrap();
        policy.sync_backup_enabled = sync_backup_enabled;
        let mut fe_desc = crate::models::FrontendSyncDescriptor::from(desc.clone());
        fe_desc.status = "active".to_string();
        policy.market_selected_syncs.push(fe_desc);
        state
            .save_security_policy(&mut service, policy, Some(pw))
            .unwrap();
        drop(service);
        (state, folder)
    }

    fn clone_profile_to_second_device(
        src_dir: &std::path::Path,
        dst_dir: &std::path::Path,
        pw: &str,
        folder: &str,
        new_instance_id: &str,
        do_handover: bool,
    ) -> human_money_core::app_service::AppService {
        fn copy_dir_recursive(src: &std::path::Path, dst: &std::path::Path) {
            std::fs::create_dir_all(dst).unwrap();
            for entry in std::fs::read_dir(src).unwrap() {
                let entry = entry.unwrap();
                let ty = entry.file_type().unwrap();
                let to = dst.join(entry.file_name());
                if ty.is_dir() {
                    copy_dir_recursive(&entry.path(), &to);
                } else {
                    std::fs::copy(entry.path(), to).unwrap();
                }
            }
        }
        copy_dir_recursive(src_dir, dst_dir);
        let mut svc = human_money_core::app_service::AppService::new(dst_dir).unwrap();
        if do_handover {
            svc.handover_to_this_device(folder, pw, new_instance_id.to_string())
                .unwrap();
        } else if new_instance_id == "device-drops-test" {
            // Same device copy (stale local backup test): keep existing seal & integrity manifest intact.
            svc.login(folder, pw, false, new_instance_id.to_string())
                .unwrap();
        } else {
            // Simulate a parallel clone holding the same epoch with a different device ID.
            let mut fs = human_money_core::storage::FileStorage::new(dst_dir.join(folder));
            let auth = human_money_core::AuthMethod::Password(pw);
            let mut rec = fs.load_seal(&auth).unwrap().unwrap();
            rec.seal.payload.instance_id = new_instance_id.to_string();
            let (_w, id) =
                human_money_core::Wallet::load(&fs, &auth, new_instance_id.to_string()).unwrap();
            let canonical =
                human_money_core::services::utils::to_canonical_json(&rec.seal.payload).unwrap();
            let digest = human_money_core::services::crypto::get_hash(canonical.as_bytes());
            let sig = human_money_core::services::crypto::sign_ed25519_domain(
                &id.signing_key,
                human_money_core::services::crypto::SIG_DOMAIN_SEAL,
                digest.as_bytes(),
            );
            rec.seal.signature = bs58::encode(sig.to_bytes()).into_string();
            fs.save_seal(&auth, &rec).unwrap();
            svc.login(folder, pw, false, new_instance_id.to_string())
                .unwrap();
        }
        svc.unlock_session(pw, 600).unwrap();
        svc
    }

    #[tokio::test]
    async fn live_handover_locks_down_device_a_without_cloud_backup() {
        let dir_a = TempDirGuard(crate::test_support::temp_test_dir("seal_ho_a"));
        let dir_b = TempDirGuard(crate::test_support::temp_test_dir("seal_ho_b"));
        let pw = "pw-seal-ho";
        let postbox_state = Arc::new(StdMutex::new(MockPostboxState::default()));
        let drop_pub = hex::encode(
            ed25519_dalek::SigningKey::from_bytes(&[0x42u8; 32])
                .verifying_key()
                .to_bytes(),
        );
        let (desc, srv) = spawn_mock_seal_postbox(Arc::clone(&postbox_state), drop_pub).await;

        let (state_a, folder) = setup_profile_with_seal_target(&dir_a.0, pw, &desc, false, true);
        let pass_a0 = poll_and_sync_seal_impl(&state_a, None, Some(pw.to_string()), true)
            .await
            .unwrap();
        assert_eq!(pass_a0.uploaded_to, 1);
        assert!(!pass_a0.locked_down);

        // Device B takes over via handover_to_this_device (epoch + 1, new instance_id) and uploads seal.
        let svc_b =
            clone_profile_to_second_device(&dir_a.0, &dir_b.0, pw, &folder, "device-b", true);
        let state_b = crate::test_support::create_test_state(svc_b);
        let pass_b = poll_and_sync_seal_impl(&state_b, None, Some(pw.to_string()), true)
            .await
            .unwrap();
        assert_eq!(pass_b.uploaded_to, 1);
        assert!(!pass_b.locked_down);

        // Device A polls seal with sync_backup_enabled = false -> immediate SupersededByHandover lockdown.
        let pass_a1 = poll_and_sync_seal_impl(&state_a, None, Some(pw.to_string()), false)
            .await
            .unwrap();
        assert!(pass_a1.locked_down);

        let mut svc_a = state_a.lock_service().unwrap();
        assert!(
            !svc_a.is_wallet_unlocked(),
            "Device A session must be closed immediately"
        );
        assert!(
            !svc_a.has_secondary_auth(&folder).unwrap(),
            "Quick-PIN slot must be wiped on handover lockdown"
        );
        svc_a
            .login(&folder, pw, false, "test-device-1".to_string())
            .unwrap_err();
        let fs_a = human_money_core::storage::FileStorage::new(dir_a.0.join(&folder));
        let rec_a = fs_a
            .load_seal(&human_money_core::AuthMethod::Password(pw))
            .unwrap()
            .unwrap();
        assert!(matches!(
            rec_a.lock_reason,
            Some(SealLockReason::SupersededByHandover {
                target_epoch: 1,
                ..
            })
        ));
        srv.abort();
    }

    #[tokio::test]
    async fn parallel_clone_same_epoch_triggers_concurrent_clone_lockdown() {
        let dir_a = TempDirGuard(crate::test_support::temp_test_dir("seal_clone_a"));
        let dir_b = TempDirGuard(crate::test_support::temp_test_dir("seal_clone_b"));
        let pw = "pw-seal-clone";
        let postbox_state = Arc::new(StdMutex::new(MockPostboxState::default()));
        let drop_pub = hex::encode(
            ed25519_dalek::SigningKey::from_bytes(&[0x43u8; 32])
                .verifying_key()
                .to_bytes(),
        );
        let (desc, srv) = spawn_mock_seal_postbox(Arc::clone(&postbox_state), drop_pub).await;

        let (state_a, folder) = setup_profile_with_seal_target(&dir_a.0, pw, &desc, false, true);
        let svc_b = clone_profile_to_second_device(
            &dir_a.0,
            &dir_b.0,
            pw,
            &folder,
            "clone-device-b",
            false,
        );
        let (env_b, _, _, _) = svc_b.export_encrypted_seal_envelope(Some(pw)).unwrap();
        {
            let mut g = postbox_state.lock().unwrap();
            g.seal_blob = Some(env_b);
            g.seal_etag = Some("etag-clone-b".to_string());
        }

        let pass = poll_and_sync_seal_impl(&state_a, None, Some(pw.to_string()), false)
            .await
            .unwrap();
        assert!(pass.locked_down);

        let svc_a = state_a.lock_service().unwrap();
        assert!(!svc_a.is_wallet_unlocked());
        assert!(!svc_a.has_secondary_auth(&folder).unwrap());
        let fs_a = human_money_core::storage::FileStorage::new(dir_a.0.join(&folder));
        let rec_a = fs_a
            .load_seal(&human_money_core::AuthMethod::Password(pw))
            .unwrap()
            .unwrap();
        assert!(matches!(
            rec_a.lock_reason,
            Some(SealLockReason::ConcurrentCloneDetected { .. })
        ));
        srv.abort();
    }

    #[tokio::test]
    async fn same_device_stale_backup_sets_alert_without_lockdown() {
        let dir_old = TempDirGuard(crate::test_support::temp_test_dir("seal_stale_old"));
        let dir_new = TempDirGuard(crate::test_support::temp_test_dir("seal_stale_new"));
        let pw = "pw-seal-stale";
        let postbox_state = Arc::new(StdMutex::new(MockPostboxState::default()));
        let drop_pub = hex::encode(
            ed25519_dalek::SigningKey::from_bytes(&[0x44u8; 32])
                .verifying_key()
                .to_bytes(),
        );
        let (desc, srv) = spawn_mock_seal_postbox(Arc::clone(&postbox_state), drop_pub).await;

        let (state_old, folder) =
            setup_profile_with_seal_target(&dir_old.0, pw, &desc, false, true);
        // Create a newer state on the SAME device instance_id by writing a Sealed store entry on a copy.
        let svc_new = clone_profile_to_second_device(
            &dir_old.0,
            &dir_new.0,
            pw,
            &folder,
            "device-drops-test",
            false,
        );
        let state_new = crate::test_support::create_test_state(svc_new);
        {
            let mut s = state_new.lock_service().unwrap();
            let mut prefs = state_new
                .get_or_load_ui_preferences(&mut s, Some(pw))
                .unwrap();
            prefs.market_show_unknown = !prefs.market_show_unknown;
            state_new
                .save_ui_preferences(&mut s, prefs, Some(pw))
                .unwrap();
            let (env_new, _, _, _) = s.export_encrypted_seal_envelope(Some(pw)).unwrap();
            let mut g = postbox_state.lock().unwrap();
            g.seal_blob = Some(env_new);
            g.seal_etag = Some("etag-newer-same-dev".to_string());
        }
        let puts_before = postbox_state.lock().unwrap().put_count;

        let pass = poll_and_sync_seal_impl(&state_old, None, Some(pw.to_string()), false)
            .await
            .unwrap();
        assert!(!pass.locked_down);
        assert!(pass.stale_backup_detected);
        assert_eq!(
            postbox_state.lock().unwrap().put_count,
            puts_before,
            "stale local backup must never overwrite newer remote seal"
        );

        let mut svc_old = state_old.lock_service().unwrap();
        assert!(
            svc_old.is_wallet_unlocked(),
            "same-device stale backup must not lock out"
        );
        assert!(svc_old.get_seal_lock_reason(Some(pw)).unwrap().is_none());
        let lc = state_old
            .get_or_load_internal_lifecycle(&mut svc_old, Some(pw))
            .unwrap();
        assert!(lc.pending_restore_l2_reconciliation);
        assert_eq!(
            lc.wallet_sync_alert.as_ref().map(|a| a.kind.as_str()),
            Some("stale_local_backup")
        );
        srv.abort();
    }

    #[tokio::test]
    async fn put_seal_preserves_pending_upload_and_412_never_blind_overwrites() {
        let dir_a = TempDirGuard(crate::test_support::temp_test_dir("seal_cas_a"));
        let dir_b = TempDirGuard(crate::test_support::temp_test_dir("seal_cas_b"));
        let pw = "pw-seal-cas";
        let postbox_state = Arc::new(StdMutex::new(MockPostboxState::default()));
        let drop_pub = hex::encode(
            ed25519_dalek::SigningKey::from_bytes(&[0x45u8; 32])
                .verifying_key()
                .to_bytes(),
        );
        let (desc, srv) = spawn_mock_seal_postbox(Arc::clone(&postbox_state), drop_pub).await;

        let (state_a, folder) = setup_profile_with_seal_target(&dir_a.0, pw, &desc, false, false);
        {
            let svc_a = state_a.lock_service().unwrap();
            assert_eq!(
                svc_a.get_seal_sync_status().unwrap(),
                human_money_core::models::seal::SyncStatus::PendingUpload
            );
        }

        let pass_upload = poll_and_sync_seal_impl(&state_a, None, Some(pw.to_string()), true)
            .await
            .unwrap();
        assert_eq!(pass_upload.uploaded_to, 1);
        assert_eq!(
            state_a
                .lock_service()
                .unwrap()
                .get_seal_sync_status()
                .unwrap(),
            human_money_core::models::seal::SyncStatus::PendingUpload,
            "PUT seal must never clear Core SyncStatus::PendingUpload"
        );

        // Advance Device A locally so it tries to PUT, while Device B already pushed a handover seal.
        {
            let mut s = state_a.lock_service().unwrap();
            let mut prefs = state_a
                .get_or_load_ui_preferences(&mut s, Some(pw))
                .unwrap();
            prefs.market_show_unknown = !prefs.market_show_unknown;
            state_a
                .save_ui_preferences(&mut s, prefs, Some(pw))
                .unwrap();
        }
        let svc_b =
            clone_profile_to_second_device(&dir_a.0, &dir_b.0, pw, &folder, "device-b-cas", true);
        let (env_b, _, _, _) = svc_b.export_encrypted_seal_envelope(Some(pw)).unwrap();
        let puts_before_race = {
            let mut g = postbox_state.lock().unwrap();
            g.seal_blob = Some(env_b);
            g.force_next_put_412 = true;
            g.put_count
        };

        // Keep cached ETag stale so Device A attempts PUT and hits 412.
        let pass_race = poll_and_sync_seal_impl(&state_a, None, Some(pw.to_string()), false)
            .await
            .unwrap();
        assert!(pass_race.locked_down);
        assert_eq!(
            postbox_state.lock().unwrap().put_count,
            puts_before_race + 1,
            "412 CAS race must fetch and classify instead of blind-retrying PUT"
        );
        srv.abort();
    }

    #[tokio::test]
    async fn partial_rollback_with_matching_etag_never_overwrites_newer_remote_seal() {
        let dir_old = TempDirGuard(crate::test_support::temp_test_dir("seal_prb_old"));
        let dir_new = TempDirGuard(crate::test_support::temp_test_dir("seal_prb_new"));
        let pw = "pw-seal-prb";
        let postbox_state = Arc::new(StdMutex::new(MockPostboxState::default()));
        let drop_pub = hex::encode(
            ed25519_dalek::SigningKey::from_bytes(&[0x46u8; 32])
                .verifying_key()
                .to_bytes(),
        );
        let (desc, srv) = spawn_mock_seal_postbox(Arc::clone(&postbox_state), drop_pub).await;

        let (state_old, folder) =
            setup_profile_with_seal_target(&dir_old.0, pw, &desc, false, false);
        let svc_new = clone_profile_to_second_device(
            &dir_old.0,
            &dir_new.0,
            pw,
            &folder,
            "device-drops-test",
            false,
        );
        let state_new = crate::test_support::create_test_state(svc_new);
        let (newer_epoch, newer_nonce, newer_hash) = {
            let mut s = state_new.lock_service().unwrap();
            let mut prefs = state_new
                .get_or_load_ui_preferences(&mut s, Some(pw))
                .unwrap();
            prefs.market_show_unknown = !prefs.market_show_unknown;
            state_new
                .save_ui_preferences(&mut s, prefs, Some(pw))
                .unwrap();
            let (env_new, hash, ep, nonce) = s.export_encrypted_seal_envelope(Some(pw)).unwrap();
            let mut g = postbox_state.lock().unwrap();
            g.seal_blob = Some(env_new);
            g.seal_etag = Some("etag-same-match".to_string());
            (ep, nonce, hash)
        };
        // Simulate partial disk rollback: DeviceState STILL matches remote ETag & newer nonce,
        // while local Sealed store rolled back to an older tx_nonce.
        {
            let mut s = state_old.lock_service().unwrap();
            let mut st = StoredSealSyncState::default();
            st.mirrors_by_write_url.insert(
                normalize_sync_url(&desc.write_url),
                crate::state::SealMirrorState {
                    last_seal_etag: Some("etag-same-match".to_string()),
                    last_sealed_hash: Some(newer_hash),
                    last_slot_ack: None,
                    last_synced_epoch: newer_epoch,
                    last_synced_tx_nonce: newer_nonce,
                },
            );
            save_store(&mut s, STORE_SEAL_SYNC_STATE, &st, Some(pw)).unwrap();
        }

        let pass = poll_and_sync_seal_impl(&state_old, None, Some(pw.to_string()), false)
            .await
            .unwrap();
        assert!(!pass.locked_down);
        assert!(
            pass.stale_backup_detected,
            "partial rollback with matching ETag must still GET remote seal and detect stale local state"
        );
        assert_eq!(
            postbox_state.lock().unwrap().put_count,
            0,
            "partial rollback must never overwrite newer remote seal"
        );
        srv.abort();
    }

    #[tokio::test]
    async fn seed_recovery_device_b_supersedes_old_epoch_0_seal_without_self_lockdown() {
        let dir_a = TempDirGuard(crate::test_support::temp_test_dir("seal_seed_a"));
        let dir_b = TempDirGuard(crate::test_support::temp_test_dir("seal_seed_b"));
        let pw = "pw-seal-seed";
        let postbox_state = Arc::new(StdMutex::new(MockPostboxState::default()));
        let drop_pub = hex::encode(
            ed25519_dalek::SigningKey::from_bytes(&[0x47u8; 32])
                .verifying_key()
                .to_bytes(),
        );
        let (desc, srv) = spawn_mock_seal_postbox(Arc::clone(&postbox_state), drop_pub).await;

        let (state_a, _folder_a) =
            setup_profile_with_seal_target(&dir_a.0, pw, &desc, false, false);
        let pass_a = poll_and_sync_seal_impl(&state_a, None, Some(pw.to_string()), true)
            .await
            .unwrap();
        assert_eq!(pass_a.uploaded_to, 1);

        // Device B performs seed-only recovery (epoch 1, tx_nonce 0, prev_seal_hash = get_hash("")).
        let mut svc_b = human_money_core::app_service::AppService::new(&dir_b.0).unwrap();
        svc_b
            .create_profile(
                "Alice-SeedB",
                crate::test_support::ALICE_PHRASE,
                None,
                pw,
                human_money_core::MnemonicLanguage::English,
                "seed-device-b".to_string(),
                false,
                human_money_core::models::seal::ProfileCreationOrigin::SeedOnlyRecovery,
            )
            .unwrap();
        svc_b.unlock_session(pw, 600).unwrap();
        let state_b = crate::test_support::create_test_state(svc_b);
        {
            let mut s = state_b.lock_service().unwrap();
            let mut policy = state_b
                .get_or_load_security_policy(&mut s, Some(pw))
                .unwrap();
            policy.sync_backup_enabled = false;
            let mut fe_desc = crate::models::FrontendSyncDescriptor::from(desc.clone());
            fe_desc.status = "active".to_string();
            policy.market_selected_syncs.push(fe_desc);
            state_b
                .save_security_policy(&mut s, policy, Some(pw))
                .unwrap();
        }

        let pass_b = poll_and_sync_seal_impl(&state_b, None, Some(pw.to_string()), true)
            .await
            .unwrap();
        assert!(
            !pass_b.locked_down,
            "freshly seed-recovered Device B must NOT lock itself out on Device A's old epoch 0 seal"
        );
        assert_eq!(
            pass_b.uploaded_to, 1,
            "Device B must replace the old epoch 0 seal with its epoch 1 seed-recovery seal"
        );
        assert!(state_b.lock_service().unwrap().is_wallet_unlocked());
        srv.abort();
    }

    #[tokio::test]
    async fn seed_recovery_device_b_does_not_overwrite_epoch_0_seal_when_remote_backup_exists() {
        let dir_a = TempDirGuard(crate::test_support::temp_test_dir("seal_seed_bkp_a"));
        let dir_b = TempDirGuard(crate::test_support::temp_test_dir("seal_seed_bkp_b"));
        let pw = "pw-seal-seed-bkp";
        let postbox_state = Arc::new(StdMutex::new(MockPostboxState::default()));
        let drop_pub = hex::encode(
            ed25519_dalek::SigningKey::from_bytes(&[0x49u8; 32])
                .verifying_key()
                .to_bytes(),
        );
        let (desc, srv) = spawn_mock_seal_postbox(Arc::clone(&postbox_state), drop_pub).await;

        let (state_a, _folder_a) =
            setup_profile_with_seal_target(&dir_a.0, pw, &desc, false, false);
        let pass_a = poll_and_sync_seal_impl(&state_a, None, Some(pw.to_string()), true)
            .await
            .unwrap();
        assert_eq!(pass_a.uploaded_to, 1);
        let orig_seal_blob = postbox_state.lock().unwrap().seal_blob.clone().unwrap();
        postbox_state.lock().unwrap().backup_blob = Some(vec![0xAB; 64]);

        let mut svc_b = human_money_core::app_service::AppService::new(&dir_b.0).unwrap();
        svc_b
            .create_profile(
                "Alice-SeedB-Bkp",
                crate::test_support::ALICE_PHRASE,
                None,
                pw,
                human_money_core::MnemonicLanguage::English,
                "seed-device-b-bkp".to_string(),
                false,
                human_money_core::models::seal::ProfileCreationOrigin::SeedOnlyRecovery,
            )
            .unwrap();
        svc_b.unlock_session(pw, 600).unwrap();
        let state_b = crate::test_support::create_test_state(svc_b);
        {
            let mut s = state_b.lock_service().unwrap();
            let mut policy = state_b
                .get_or_load_security_policy(&mut s, Some(pw))
                .unwrap();
            policy.sync_backup_enabled = false;
            let mut fe_desc = crate::models::FrontendSyncDescriptor::from(desc.clone());
            fe_desc.status = "active".to_string();
            policy.market_selected_syncs.push(fe_desc);
            state_b
                .save_security_policy(&mut s, policy, Some(pw))
                .unwrap();
        }

        let pass_b = poll_and_sync_seal_impl(&state_b, None, Some(pw.to_string()), true)
            .await
            .unwrap();
        assert_eq!(
            pass_b.uploaded_to, 0,
            "SeedOnlyRecovery must NOT overwrite Device A's Epoch-0 seal when a remote backup exists"
        );
        assert!(
            pass_b.stale_backup_detected,
            "SeedOnlyRecovery must surface stale_backup_detected when remote backup exists"
        );
        assert_eq!(
            postbox_state.lock().unwrap().seal_blob.as_deref(),
            Some(orig_seal_blob.as_slice()),
            "Device A's remote seal must stay bit-for-bit untouched"
        );
        srv.abort();
    }

    #[tokio::test]
    async fn static_get_opaque_apache_etag_still_uses_sha256_if_match_on_put() {
        let dir_old = TempDirGuard(crate::test_support::temp_test_dir("seal_opaque_old"));
        let dir_new = TempDirGuard(crate::test_support::temp_test_dir("seal_opaque_new"));
        let pw = "pw-seal-opaque";
        let postbox_state = Arc::new(StdMutex::new(MockPostboxState::default()));
        let drop_pub = hex::encode(
            ed25519_dalek::SigningKey::from_bytes(&[0x48u8; 32])
                .verifying_key()
                .to_bytes(),
        );
        let (desc, srv) = spawn_mock_seal_postbox(Arc::clone(&postbox_state), drop_pub).await;

        let (state_old, folder) =
            setup_profile_with_seal_target(&dir_old.0, pw, &desc, false, false);
        let old_blob = {
            let s = state_old.lock_service().unwrap();
            s.export_encrypted_seal_envelope(Some(pw)).unwrap().0
        };
        let expected_sha256_etag = crate::sync_client::slot_content_etag(&old_blob);
        {
            let mut g = postbox_state.lock().unwrap();
            g.seal_blob = Some(old_blob);
            g.seal_etag = Some("4000-65a1b2c3".to_string());
            g.opaque_get_etag = Some("4000-65a1b2c3".to_string());
        }

        // Advance a copy on the same device so PUT is required after GET.
        let svc_new = clone_profile_to_second_device(
            &dir_old.0,
            &dir_new.0,
            pw,
            &folder,
            "device-drops-test",
            false,
        );
        let state_new = crate::test_support::create_test_state(svc_new);
        {
            let mut s = state_new.lock_service().unwrap();
            let mut prefs = state_new
                .get_or_load_ui_preferences(&mut s, Some(pw))
                .unwrap();
            prefs.market_show_unknown = !prefs.market_show_unknown;
            state_new
                .save_ui_preferences(&mut s, prefs, Some(pw))
                .unwrap();
        }

        let pass = poll_and_sync_seal_impl(&state_new, None, Some(pw.to_string()), true)
            .await
            .unwrap();
        assert_eq!(pass.errors, Vec::<String>::new());
        assert_eq!(pass.uploaded_to, 1);
        assert_eq!(
            postbox_state.lock().unwrap().last_put_if_match.as_deref(),
            Some(expected_sha256_etag.as_str()),
            "PUT seal must send SHA-256 content ETag, never opaque Apache/Nginx GET ETag"
        );
        srv.abort();
    }

    #[tokio::test]
    async fn try_refine_same_device_fork_via_backup_accepts_portable_container() {
        let dir_old = TempDirGuard(crate::test_support::temp_test_dir("seal_refine_old"));
        let dir_new = TempDirGuard(crate::test_support::temp_test_dir("seal_refine_new"));
        let pw = "pw-seal-refine";
        let postbox_state = Arc::new(StdMutex::new(MockPostboxState::default()));
        let drop_pub = hex::encode(
            ed25519_dalek::SigningKey::from_bytes(&[0x49u8; 32])
                .verifying_key()
                .to_bytes(),
        );
        let (desc, srv) = spawn_mock_seal_postbox(Arc::clone(&postbox_state), drop_pub).await;

        let (state_old, folder) =
            setup_profile_with_seal_target(&dir_old.0, pw, &desc, false, false);
        let svc_new = clone_profile_to_second_device(
            &dir_old.0,
            &dir_new.0,
            pw,
            &folder,
            "device-drops-test",
            false,
        );
        let state_new = crate::test_support::create_test_state(svc_new);
        // Advance the newer copy twice on the same device so its seal chain supersedes state_old.
        for _ in 0..2 {
            let mut s = state_new.lock_service().unwrap();
            let mut prefs = state_new
                .get_or_load_ui_preferences(&mut s, Some(pw))
                .unwrap();
            prefs.market_show_unknown = !prefs.market_show_unknown;
            state_new
                .save_ui_preferences(&mut s, prefs, Some(pw))
                .unwrap();
        }
        let (session_old, cap_pubkey, master_seed) = {
            let s = state_old.lock_service().unwrap();
            let session = state_old.session_token_for_service(&s).unwrap();
            let my_ed_sk = s
                .with_wallet_and_identity(|_w, id| id.signing_key.clone())
                .unwrap();
            let master_seed = my_ed_sk.to_bytes();
            let signer = DropChannelSigner::new(&master_seed, &my_ed_sk, &desc);
            let cap = signer.derive_slot_pubkey().unwrap();
            (session, cap, master_seed)
        };
        let diff = {
            let mut s = state_new.lock_service().unwrap();
            s.create_differential_backup(
                None,
                human_money_core::models::backup::BackupProtection::MnemonicOnly,
                Some(pw),
            )
            .unwrap()
        };
        let container = crate::models::PortableBackupContainer {
            container_format: "humoco-app-backup-v1".to_string(),
            created_at: Utc::now().to_rfc3339(),
            manifest_hex: human_money_core::hex::encode(&diff.encrypted_manifest_bytes),
            blobs_hex: HashMap::new(),
            custom_standards: HashMap::new(),
        };
        let container_bytes = serde_json::to_vec(&container).unwrap();
        let padded = humoco_market::seal_backup_slot_bytes(
            &container_bytes,
            container_bytes.len().max(64 * 1024),
            &master_seed,
            "backup",
        )
        .unwrap();
        postbox_state.lock().unwrap().backup_blob = Some(padded);

        let client = create_sync_http_client();
        let refined = try_refine_same_device_fork_via_backup(
            &client,
            &state_old,
            &session_old,
            Some(pw),
            &desc,
            &cap_pubkey,
            &master_seed,
        )
        .await;
        assert!(
            matches!(
                refined,
                Some(RemoteSealClassification::StaleLocalBackup { .. })
            ),
            "expected StaleLocalBackup from real PortableBackupContainer, got {:?}",
            refined
        );
        srv.abort();
    }

    #[test]
    fn record_wallet_sync_alert_preserving_higher_keeps_stale_over_rollback() {
        let mk = |kind: &str| WalletSyncAlert {
            kind: kind.to_string(),
            mirror_write_url: "https://m.example/sync.php".to_string(),
            remote_epoch: Some(1),
            remote_tx_nonce: Some(2),
            local_epoch: 1,
            local_tx_nonce: 1,
            detected_at: "2026-12-20T00:00:00Z".to_string(),
            has_signed_ack_proof: false,
        };
        let mut lc = crate::settings::InternalLifecycleState::default();
        assert!(record_wallet_sync_alert_preserving_higher(
            &mut lc,
            mk("server_rollback")
        ));
        assert!(record_wallet_sync_alert_preserving_higher(
            &mut lc,
            mk("anchor_expired")
        ));
        assert_eq!(
            lc.wallet_sync_alert.as_ref().map(|a| a.kind.as_str()),
            Some("anchor_expired")
        );
        assert!(record_wallet_sync_alert_preserving_higher(
            &mut lc,
            mk("stale_local_backup")
        ));
        assert!(!record_wallet_sync_alert_preserving_higher(
            &mut lc,
            mk("anchor_expired")
        ));
        assert!(!record_wallet_sync_alert_preserving_higher(
            &mut lc,
            mk("server_rollback")
        ));
        assert_eq!(
            lc.wallet_sync_alert.as_ref().map(|a| a.kind.as_str()),
            Some("stale_local_backup")
        );
        assert!(record_wallet_sync_alert_preserving_higher(
            &mut lc,
            mk("fork_detected")
        ));
        assert_eq!(
            lc.wallet_sync_alert.as_ref().map(|a| a.kind.as_str()),
            Some("fork_detected")
        );
    }

    #[tokio::test]
    async fn restore_takeover_publishes_higher_epoch_and_locks_down_old_device() {
        let dir_a = TempDirGuard(crate::test_support::temp_test_dir("seal_takeover_a"));
        let dir_b = TempDirGuard(crate::test_support::temp_test_dir("seal_takeover_b"));
        let pw = "pw-seal-takeover";
        let postbox_state = Arc::new(StdMutex::new(MockPostboxState::default()));
        let drop_pub = hex::encode(
            ed25519_dalek::SigningKey::from_bytes(&[0x51u8; 32])
                .verifying_key()
                .to_bytes(),
        );
        let (desc, srv) = spawn_mock_seal_postbox(Arc::clone(&postbox_state), drop_pub).await;

        let (state_a, folder_a) =
            setup_profile_with_seal_target(&dir_a.0, pw, &desc, false, false);
        let pass_a0 = poll_and_sync_seal_impl(&state_a, None, Some(pw.to_string()), true)
            .await
            .unwrap();
        assert_eq!(pass_a0.uploaded_to, 1);
        postbox_state.lock().unwrap().backup_blob = Some(vec![0xCD; 64]);

        // Device B restores with confirmed takeover above remote epoch 0 -> epoch 1.
        let mut svc_b = human_money_core::app_service::AppService::new(&dir_b.0).unwrap();
        svc_b
            .create_profile(
                "Alice-TakeoverB",
                crate::test_support::ALICE_PHRASE,
                None,
                pw,
                human_money_core::MnemonicLanguage::English,
                "takeover-device-b".to_string(),
                false,
                human_money_core::models::seal::ProfileCreationOrigin::SeedRecoveryTakeover {
                    min_epoch: 1,
                },
            )
            .unwrap();
        svc_b.unlock_session(pw, 600).unwrap();
        let state_b = crate::test_support::create_test_state(svc_b);
        {
            let mut s = state_b.lock_service().unwrap();
            let mut policy = state_b
                .get_or_load_security_policy(&mut s, Some(pw))
                .unwrap();
            policy.sync_backup_enabled = false;
            let mut fe_desc = crate::models::FrontendSyncDescriptor::from(desc.clone());
            fe_desc.status = "active".to_string();
            policy.market_selected_syncs.push(fe_desc);
            state_b
                .save_security_policy(&mut s, policy, Some(pw))
                .unwrap();
            state_b
                .mutate_internal_lifecycle(&mut s, Some(pw), |lc| {
                    lc.takeover_confirmed_epoch = Some(1);
                })
                .unwrap();
        }

        let pass_b = poll_and_sync_seal_impl(&state_b, None, Some(pw.to_string()), true)
            .await
            .unwrap();
        assert_eq!(
            pass_b.uploaded_to, 1,
            "confirmed takeover must publish epoch 1 even when a remote backup exists"
        );
        assert!(!pass_b.stale_backup_detected);
        assert!(state_b.lock_service().unwrap().is_wallet_unlocked());

        // Old device A polls the postbox and must lock down with SupersededByHandover(epoch 1).
        let pass_a1 = poll_and_sync_seal_impl(&state_a, None, Some(pw.to_string()), false)
            .await
            .unwrap();
        assert!(pass_a1.locked_down);
        assert!(!state_a.lock_service().unwrap().is_wallet_unlocked());
        let fs_a = human_money_core::storage::file_storage::FileStorage::new(dir_a.0.join(folder_a));
        let rec_a = fs_a
            .load_seal(&human_money_core::AuthMethod::Password(pw))
            .unwrap()
            .unwrap();
        assert!(matches!(
            rec_a.lock_reason,
            Some(SealLockReason::SupersededByHandover {
                target_epoch: 1,
                ..
            })
        ));
        srv.abort();
    }

    #[tokio::test]
    async fn takeover_from_locked_profile_probes_multi_mirror_max_epoch_and_supersedes_old_device() {
        let dir_a = TempDirGuard(crate::test_support::temp_test_dir("seal_mm_takeover_a"));
        let dir_b = TempDirGuard(crate::test_support::temp_test_dir("seal_mm_takeover_b"));
        let pw = "pw-mm-takeover";
        let mirror1_state = Arc::new(StdMutex::new(MockPostboxState::default()));
        let mirror2_state = Arc::new(StdMutex::new(MockPostboxState::default()));
        let drop_pub_1 = hex::encode(
            ed25519_dalek::SigningKey::from_bytes(&[0x52u8; 32])
                .verifying_key()
                .to_bytes(),
        );
        let drop_pub_2 = hex::encode(
            ed25519_dalek::SigningKey::from_bytes(&[0x53u8; 32])
                .verifying_key()
                .to_bytes(),
        );
        let (desc1, srv1) = spawn_mock_seal_postbox(Arc::clone(&mirror1_state), drop_pub_1).await;
        let (desc2, srv2) = spawn_mock_seal_postbox(Arc::clone(&mirror2_state), drop_pub_2).await;

        let (state_a, folder_a) =
            setup_profile_with_seal_target(&dir_a.0, pw, &desc1, false, false);
        {
            let mut s = state_a.lock_service().unwrap();
            let mut policy = state_a
                .get_or_load_security_policy(&mut s, Some(pw))
                .unwrap();
            let mut fe_desc2 = crate::models::FrontendSyncDescriptor::from(desc2.clone());
            fe_desc2.status = "active".to_string();
            policy.market_selected_syncs.push(fe_desc2);
            state_a
                .save_security_policy(&mut s, policy, Some(pw))
                .unwrap();
            // Persist a ForkDetected lock on device A at epoch 0.
            let mut fs_a =
                human_money_core::storage::file_storage::FileStorage::new(dir_a.0.join(&folder_a));
            let mut rec = fs_a
                .load_seal(&human_money_core::AuthMethod::Password(pw))
                .unwrap()
                .unwrap();
            rec.lock_reason = Some(SealLockReason::ForkDetected);
            fs_a.save_seal(&human_money_core::AuthMethod::Password(pw), &rec)
                .unwrap();
            s.logout();
        }

        // Old device B holds epoch 1 on mirror 1 and epoch 3 on mirror 2.
        let mut svc_b = human_money_core::app_service::AppService::new(&dir_b.0).unwrap();
        svc_b
            .create_profile(
                "Alice-OldB",
                crate::test_support::ALICE_PHRASE,
                None,
                pw,
                human_money_core::MnemonicLanguage::English,
                "old-device-b".to_string(),
                false,
                human_money_core::models::seal::ProfileCreationOrigin::SeedRecoveryTakeover {
                    min_epoch: 1,
                },
            )
            .unwrap();
        let folder_b = svc_b.active_profile_folder_name().unwrap();
        svc_b.unlock_session(pw, 600).unwrap();
        {
            let (env1, _, _, _) = svc_b.export_encrypted_seal_envelope(Some(pw)).unwrap();
            let mut g1 = mirror1_state.lock().unwrap();
            g1.seal_blob = Some(env1);
            g1.seal_etag = Some("etag-ep1".to_string());
        }
        // Bump device B up to epoch 3 on mirror 2.
        svc_b
            .takeover_to_this_device(&folder_b, pw, "old-device-b-2".to_string(), Some(2))
            .unwrap();
        svc_b.unlock_session(pw, 600).unwrap();
        let state_b = crate::test_support::create_test_state(svc_b);
        {
            let mut s = state_b.lock_service().unwrap();
            let mut policy = state_b
                .get_or_load_security_policy(&mut s, Some(pw))
                .unwrap();
            policy.sync_backup_enabled = false;
            let mut fe_desc2 = crate::models::FrontendSyncDescriptor::from(desc2.clone());
            fe_desc2.status = "active".to_string();
            policy.market_selected_syncs.push(fe_desc2);
            state_b
                .save_security_policy(&mut s, policy, Some(pw))
                .unwrap();
            let (env3, _, _, _) = s.export_encrypted_seal_envelope(Some(pw)).unwrap();
            let mut g2 = mirror2_state.lock().unwrap();
            g2.seal_blob = Some(env3);
            g2.seal_etag = Some("etag-ep3".to_string());
        }

        // Device A takes over from ForkDetected lock -> must probe both mirrors, jump to epoch 4,
        // and publish epoch 4 so old device B locks down with SupersededByHandover(4).
        let profile_dir_a = dir_a.0.join(&folder_a);
        let committed_epoch = crate::commands::auth::takeover_to_this_device_impl(
            &folder_a,
            pw,
            "new-device-a".to_string(),
            Some(&profile_dir_a),
            &state_a,
            None,
        )
        .await
        .unwrap();
        assert_eq!(
            committed_epoch, 4,
            "must jump strictly above max remote epoch (3) across all mirrors"
        );
        assert!(state_a.lock_service().unwrap().is_wallet_unlocked());

        let pass_b = poll_and_sync_seal_impl(&state_b, None, Some(pw.to_string()), false)
            .await
            .unwrap();
        assert!(pass_b.locked_down);
        let fs_b = human_money_core::storage::file_storage::FileStorage::new(dir_b.0.join(folder_b));
        let rec_b = fs_b
            .load_seal(&human_money_core::AuthMethod::Password(pw))
            .unwrap()
            .unwrap();
        assert!(matches!(
            rec_b.lock_reason,
            Some(SealLockReason::SupersededByHandover {
                target_epoch: 4,
                ..
            })
        ));
        srv1.abort();
        srv2.abort();
    }

    #[tokio::test]
    async fn takeover_from_locked_profile_succeeds_offline_when_postbox_unreachable() {
        let dir_a = TempDirGuard(crate::test_support::temp_test_dir("seal_offline_takeover"));
        let pw = "pw-offline-takeover";
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let dead_port = listener.local_addr().unwrap().port();
        drop(listener);
        let drop_pub = hex::encode(
            ed25519_dalek::SigningKey::from_bytes(&[0x54u8; 32])
                .verifying_key()
                .to_bytes(),
        );
        let desc = humoco_market::DropDescriptor {
            write_url: format!("http://127.0.0.1:{dead_port}/sync.php"),
            read_url: format!("http://127.0.0.1:{dead_port}/postbox_data"),
            drop_pub,
            slot_id: None,
        };

        let (state_a, folder_a) = setup_profile_with_seal_target(&dir_a.0, pw, &desc, false, false);
        let profile_dir_a = dir_a.0.join(&folder_a);
        {
            let mut s = state_a.lock_service().unwrap();
            let mut fs_a = human_money_core::storage::file_storage::FileStorage::new(&profile_dir_a);
            let mut rec = fs_a
                .load_seal(&human_money_core::AuthMethod::Password(pw))
                .unwrap()
                .unwrap();
            rec.lock_reason = Some(SealLockReason::ConcurrentCloneDetected {
                detected_at: Utc::now().to_rfc3339(),
            });
            fs_a.save_seal(&human_money_core::AuthMethod::Password(pw), &rec)
                .unwrap();
            s.logout();
        }

        let committed_epoch = crate::commands::auth::takeover_to_this_device_impl(
            &folder_a,
            pw,
            "offline-device-a".to_string(),
            Some(&profile_dir_a),
            &state_a,
            None,
        )
        .await
        .unwrap();
        assert_eq!(committed_epoch, 1);
        let mut s = state_a.lock_service().unwrap();
        assert!(s.is_wallet_unlocked());
        let lc = state_a
            .get_or_load_internal_lifecycle(&mut s, Some(pw))
            .unwrap();
        assert_eq!(lc.takeover_confirmed_epoch, Some(1));
    }

    #[tokio::test]
    async fn probe_max_remote_seal_epoch_handles_hanging_mirror_without_starving_healthy_mirror() {
        let dir_a = TempDirGuard(crate::test_support::temp_test_dir("seal_hang_probe_a"));
        let dir_b = TempDirGuard(crate::test_support::temp_test_dir("seal_hang_probe_b"));
        let pw = "pw-hang-probe";

        // Mirror 1 accepts connections and never replies (blackhole/hanging server).
        let hang_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let hang_port = hang_listener.local_addr().unwrap().port();
        let hang_srv = tokio::spawn(async move {
            let mut held = Vec::new();
            while let Ok((stream, _)) = hang_listener.accept().await {
                held.push(stream);
            }
        });
        let hang_pub = hex::encode(
            ed25519_dalek::SigningKey::from_bytes(&[0x55u8; 32])
                .verifying_key()
                .to_bytes(),
        );
        let desc_hang = humoco_market::DropDescriptor {
            write_url: format!("http://127.0.0.1:{hang_port}/sync"),
            read_url: format!("http://127.0.0.1:{hang_port}/sync"),
            drop_pub: hang_pub,
            slot_id: None,
        };

        // Mirror 2 is healthy and holds a verified seal at epoch 5.
        let healthy_state = Arc::new(StdMutex::new(MockPostboxState::default()));
        let healthy_pub = hex::encode(
            ed25519_dalek::SigningKey::from_bytes(&[0x56u8; 32])
                .verifying_key()
                .to_bytes(),
        );
        let (desc_healthy, healthy_srv) =
            spawn_mock_seal_postbox(Arc::clone(&healthy_state), healthy_pub).await;

        let (state_a, folder_a) =
            setup_profile_with_seal_target(&dir_a.0, pw, &desc_hang, false, false);
        {
            let mut s = state_a.lock_service().unwrap();
            let mut policy = state_a
                .get_or_load_security_policy(&mut s, Some(pw))
                .unwrap();
            let mut fe_healthy = crate::models::FrontendSyncDescriptor::from(desc_healthy.clone());
            fe_healthy.status = "active".to_string();
            policy.market_selected_syncs.push(fe_healthy);
            state_a
                .save_security_policy(&mut s, policy, Some(pw))
                .unwrap();
            s.logout();
        }

        let mut svc_b = human_money_core::app_service::AppService::new(&dir_b.0).unwrap();
        svc_b
            .create_profile(
                "Alice-Ep5",
                crate::test_support::ALICE_PHRASE,
                None,
                pw,
                human_money_core::MnemonicLanguage::English,
                "healthy-dev-b".to_string(),
                false,
                human_money_core::models::seal::ProfileCreationOrigin::SeedRecoveryTakeover {
                    min_epoch: 5,
                },
            )
            .unwrap();
        svc_b.unlock_session(pw, 600).unwrap();
        let (env5, _, _, _) = svc_b.export_encrypted_seal_envelope(Some(pw)).unwrap();
        {
            let mut g = healthy_state.lock().unwrap();
            g.seal_blob = Some(env5);
            g.seal_etag = Some("etag-ep5".to_string());
        }

        let profile_dir_a = dir_a.0.join(&folder_a);
        let started = std::time::Instant::now();
        let result = probe_max_remote_seal_epoch_for_locked_profile(
            &profile_dir_a,
            pw,
            std::time::Duration::from_millis(800),
        )
        .await;
        assert_eq!(result, Some(5));
        assert!(
            started.elapsed() < std::time::Duration::from_secs(2),
            "shared deadline must cap total probe wait time, took {:?}",
            started.elapsed()
        );
        hang_srv.abort();
        healthy_srv.abort();
    }

    #[tokio::test]
    async fn same_device_takeover_from_locked_profile_publishes_higher_epoch_without_relocking() {
        let dir_a = TempDirGuard(crate::test_support::temp_test_dir("seal_same_dev_takeover"));
        let pw = "pw-same-dev-takeover";
        let postbox_state = Arc::new(StdMutex::new(MockPostboxState::default()));
        let drop_pub = hex::encode(
            ed25519_dalek::SigningKey::from_bytes(&[0x57u8; 32])
                .verifying_key()
                .to_bytes(),
        );
        let (desc, srv) = spawn_mock_seal_postbox(Arc::clone(&postbox_state), drop_pub).await;
        let (state_a, folder_a) =
            setup_profile_with_seal_target(&dir_a.0, pw, &desc, false, false);

        // Determine the exact same local instance_id and upload an epoch-0 remote seal with it.
        let same_instance_id = {
            let mut s = state_a.lock_service().unwrap();
            let iid = s
                .with_wallet_and_identity(|w, _| w.local_instance_id.clone())
                .unwrap();
            let (env0, _, _, _) = s.export_encrypted_seal_envelope(Some(pw)).unwrap();
            let mut g = postbox_state.lock().unwrap();
            g.seal_blob = Some(env0.clone());
            g.seal_etag = Some(crate::sync_client::slot_content_etag(&env0));
            drop(g);

            // Simulate ForkDetected lock on the same device.
            let mut fs_a =
                human_money_core::storage::file_storage::FileStorage::new(dir_a.0.join(&folder_a));
            let mut rec = fs_a
                .load_seal(&human_money_core::AuthMethod::Password(pw))
                .unwrap()
                .unwrap();
            rec.lock_reason = Some(SealLockReason::ForkDetected);
            fs_a.save_seal(&human_money_core::AuthMethod::Password(pw), &rec)
                .unwrap();
            s.logout();
            iid
        };

        let profile_dir_a = dir_a.0.join(&folder_a);
        let committed_epoch = crate::commands::auth::takeover_to_this_device_impl(
            &folder_a,
            pw,
            same_instance_id,
            Some(&profile_dir_a),
            &state_a,
            None,
        )
        .await
        .unwrap();
        assert_eq!(committed_epoch, 1);
        assert!(
            state_a.lock_service().unwrap().is_wallet_unlocked(),
            "same-device takeover must not immediately re-lock on older epoch-0 remote seal"
        );

        let follow_up = poll_and_sync_seal_impl(&state_a, None, Some(pw.to_string()), false)
            .await
            .unwrap();
        assert!(!follow_up.locked_down);
        assert!(state_a.lock_service().unwrap().is_wallet_unlocked());
        srv.abort();
    }

    #[tokio::test]
    async fn takeover_to_this_device_propagates_relock_when_remote_supersedes_during_sync() {
        let dir_a = TempDirGuard(crate::test_support::temp_test_dir("seal_relock_prop_a"));
        let dir_b = TempDirGuard(crate::test_support::temp_test_dir("seal_relock_prop_b"));
        let pw = "pw-relock-prop";
        let postbox_state = Arc::new(StdMutex::new(MockPostboxState::default()));
        let drop_pub = hex::encode(
            ed25519_dalek::SigningKey::from_bytes(&[0x58u8; 32])
                .verifying_key()
                .to_bytes(),
        );
        let (desc, srv) = spawn_mock_seal_postbox(Arc::clone(&postbox_state), drop_pub).await;
        let (state_a, folder_a) =
            setup_profile_with_seal_target(&dir_a.0, pw, &desc, false, false);
        {
            let mut s = state_a.lock_service().unwrap();
            let mut fs_a =
                human_money_core::storage::file_storage::FileStorage::new(dir_a.0.join(&folder_a));
            let mut rec = fs_a
                .load_seal(&human_money_core::AuthMethod::Password(pw))
                .unwrap()
                .unwrap();
            rec.lock_reason = Some(SealLockReason::ForkDetected);
            fs_a.save_seal(&human_money_core::AuthMethod::Password(pw), &rec)
                .unwrap();
            s.logout();
        }

        // Another device holds epoch 3 on the postbox. Passing profile_dir = None skips pre-probe
        // so immediate sync hits epoch 3 and locks down with SupersededByHandover(3).
        let mut svc_b = human_money_core::app_service::AppService::new(&dir_b.0).unwrap();
        svc_b
            .create_profile(
                "Alice-Higher",
                crate::test_support::ALICE_PHRASE,
                None,
                pw,
                human_money_core::MnemonicLanguage::English,
                "other-device-ep3".to_string(),
                false,
                human_money_core::models::seal::ProfileCreationOrigin::SeedRecoveryTakeover {
                    min_epoch: 3,
                },
            )
            .unwrap();
        svc_b.unlock_session(pw, 600).unwrap();
        let (env3, _, _, _) = svc_b.export_encrypted_seal_envelope(Some(pw)).unwrap();
        {
            let mut g = postbox_state.lock().unwrap();
            g.seal_blob = Some(env3.clone());
            g.seal_etag = Some(crate::sync_client::slot_content_etag(&env3));
        }

        let err = crate::commands::auth::takeover_to_this_device_impl(
            &folder_a,
            pw,
            "same-dev-a".to_string(),
            None,
            &state_a,
            None,
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, "error.security.supersededByHandover");
        assert_eq!(err.details.get("targetEpoch").map(String::as_str), Some("3"));
        assert!(!state_a.lock_service().unwrap().is_wallet_unlocked());
        srv.abort();
    }
}
