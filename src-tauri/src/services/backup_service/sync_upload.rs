use super::*;
use crate::{
    models::{BackupDeltaContainer, FrontendAutoBackupStatusDto, FrontendBackupSyncResult},
    services::{
        common::{normalize_sync_url, DropChannelSigner},
        fs_helpers::collect_custom_standards,
    },
    AppState,
};
use chrono::Utc;

pub(crate) fn is_older_than_14_days(last_backup_at: &Option<String>) -> bool {
    let Some(ts_str) = last_backup_at else {
        return true;
    };
    let Ok(ts) = chrono::DateTime::parse_from_rfc3339(ts_str) else {
        return true;
    };
    let now = Utc::now();
    now.signed_duration_since(ts.with_timezone(&Utc)).num_days() >= 14
}

pub(crate) fn has_authorized_sync_backup_target(
    security_policy: &crate::settings::SecurityPolicy,
    has_own_sync: bool,
    all_sync_targets_unauthorized: bool,
) -> bool {
    if all_sync_targets_unauthorized {
        return false;
    }
    if has_own_sync {
        return true;
    }
    !crate::services::sync_endpoints::resolve_active_prioritized_sync_descriptors(
        security_policy,
        None,
        &[],
        Some("backup"),
        None,
    )
    .is_empty()
}

pub(crate) fn is_sync_backup_effective(
    security_policy: &crate::settings::SecurityPolicy,
    has_own_sync: bool,
    all_sync_targets_unauthorized: bool,
) -> bool {
    security_policy.auto_sync_enabled
        && security_policy.sync_backup_enabled
        && has_authorized_sync_backup_target(
            security_policy,
            has_own_sync,
            all_sync_targets_unauthorized,
        )
}

pub(crate) fn map_backup_slot_pack_error(err: humoco_market::MarketError) -> FrontendError {
    match err {
        humoco_market::MarketError::PayloadTooLarge(msg) => {
            FrontendError::with_code("error.backup.payloadTooLarge", msg)
        }
        other => FrontendError::from(other.to_string()),
    }
}

fn normalize_sync_backup_error_code(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.starts_with("error.") {
        return trimmed.to_string();
    }
    let classified = crate::models::FrontendError::from(trimmed.to_string());
    if classified.code.starts_with("error.") && classified.code != "error.internal.unknown" {
        classified.code
    } else {
        "error.backup.syncFailed".to_string()
    }
}

pub fn compute_backup_status_dto(
    security_policy: &crate::settings::SecurityPolicy,
    lifecycle: &crate::settings::InternalLifecycleState,
    has_own_sync: bool,
    seal_pending_upload: bool,
    all_sync_targets_unauthorized: bool,
    current_seal_hash: Option<&str>,
    last_sync_backup_error: Option<&str>,
) -> FrontendAutoBackupStatusDto {
    let sync_backup_enabled = security_policy.sync_backup_enabled;
    let last_sync_backup_at = lifecycle.last_sync_backup_at.clone();

    let has_authorized_sync_backup_target = has_authorized_sync_backup_target(
        security_policy,
        has_own_sync,
        all_sync_targets_unauthorized,
    );

    let folder_str_opt = security_policy
        .backup_sync_folder
        .as_ref()
        .filter(|f| !f.trim().is_empty());
    let local_configured = folder_str_opt.is_some();
    let folder_str = folder_str_opt.cloned();

    let local_connected = if let Some(ref path_str) = folder_str {
        Path::new(path_str).is_dir()
    } else {
        false
    };

    let has_sync_target =
        is_sync_backup_effective(security_policy, has_own_sync, all_sync_targets_unauthorized);
    let backup_mode = if has_sync_target {
        "onlinePostbox"
    } else if local_configured {
        "localFolder"
    } else if lifecycle.last_backup_at.is_some() {
        "manualOnly"
    } else {
        "none"
    };

    let last_sync_error_code = if backup_mode == "onlinePostbox" {
        last_sync_backup_error
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    } else {
        None
    };
    let local_up_to_date = matches!(
        (
            current_seal_hash,
            lifecycle.last_local_backup_seal_hash.as_deref()
        ),
        (Some(cur), Some(saved)) if !cur.is_empty() && cur == saved
    );
    let local_current = local_configured
        && local_connected
        && !lifecycle.backup_dirty
        && local_up_to_date
        && !is_older_than_14_days(&lifecycle.last_backup_at);
    let sync_current = has_sync_target
        && !lifecycle.backup_dirty
        && !seal_pending_upload
        && last_sync_error_code.is_none()
        && last_sync_backup_at.is_some()
        && !is_older_than_14_days(&last_sync_backup_at);
    let manual_current = !local_configured
        && !has_sync_target
        && lifecycle.last_backup_at.is_some()
        && !lifecycle.backup_dirty
        && local_up_to_date
        && !is_older_than_14_days(&lifecycle.last_backup_at);

    let has_unsaved_changes = match backup_mode {
        "onlinePostbox" => lifecycle.backup_dirty || seal_pending_upload,
        "localFolder" | "manualOnly" => lifecycle.backup_dirty || !local_up_to_date,
        _ => false,
    };

    let is_outdated_14d = (backup_mode == "onlinePostbox"
        && last_sync_backup_at.is_some()
        && is_older_than_14_days(&last_sync_backup_at))
        || (backup_mode != "onlinePostbox"
            && lifecycle.last_backup_at.is_some()
            && is_older_than_14_days(&lifecycle.last_backup_at));

    let has_baseline_backup = match backup_mode {
        "onlinePostbox" => last_sync_backup_at.is_some(),
        _ => lifecycle.last_backup_at.is_some(),
    };

    let status = if backup_mode == "none" {
        "notConfigured"
    } else if local_current || sync_current || manual_current {
        "ok"
    } else if last_sync_error_code.is_some() {
        "error"
    } else if local_configured && !local_connected && !sync_current {
        "disconnected"
    } else if is_outdated_14d {
        "outdated"
    } else if has_unsaved_changes && has_baseline_backup {
        "pending"
    } else if has_baseline_backup {
        "outdated"
    } else {
        "warning"
    };

    FrontendAutoBackupStatusDto {
        status: status.to_string(),
        backup_mode: backup_mode.to_string(),
        has_unsaved_changes,
        last_backup_at: lifecycle.last_backup_at.clone(),
        backup_dirty: lifecycle.backup_dirty,
        critical_backup_pending: lifecycle.critical_backup_pending,
        sync_folder: folder_str,
        changed_blobs: None,
        sync_backup_enabled,
        last_sync_backup_at,
        has_authorized_sync_backup_target,
        last_sync_error_code,
    }
}

pub(crate) fn get_backup_status_impl(
    state: &AppState,
) -> Result<FrontendAutoBackupStatusDto, FrontendError> {
    let mut service = state.authorize_and_lock(crate::state::RequiredAccess::Unlocked, None)?;
    let security_policy = state
        .get_or_load_security_policy(&mut service, None)
        .map_err(FrontendError::from)?;
    let lifecycle = state
        .get_or_load_internal_lifecycle(&mut service, None)
        .map_err(FrontendError::from)?;
    let has_own_sync = state
        .get_or_load_own_sync_descriptor(&mut service, None)?
        .is_some_and(|d| !d.write_url.trim().is_empty());
    let seal_pending_upload = matches!(
        service.get_seal_sync_status(),
        Ok(human_money_core::SyncStatus::PendingUpload)
    );
    let current_seal_hash = super::local_io::current_seal_hash(&service);
    let all_sync_targets_unauthorized = state.is_sync_backup_all_targets_unauthorized();
    let last_sync_backup_error = state.last_sync_backup_error();
    Ok(compute_backup_status_dto(
        &security_policy,
        &lifecycle,
        has_own_sync,
        seal_pending_upload,
        all_sync_targets_unauthorized,
        current_seal_hash.as_deref(),
        last_sync_backup_error.as_deref(),
    ))
}

pub(crate) fn run_auto_backup_sync_impl(
    state: &AppState,
    app: &tauri::AppHandle,
) -> Result<FrontendAutoBackupStatusDto, FrontendError> {
    run_auto_backup_sync_with_standards_impl(state, || collect_custom_standards(app))
}

pub fn mark_critical_backup_pending_in_state(state: &AppState) {
    let Ok((session, resolved_pw)) =
        state.authorize_and_begin_session_secret(crate::state::RequiredAccess::Unlocked, None)
    else {
        return;
    };
    let pw = resolved_pw.as_deref().map(String::as_str);
    let _ = state.mutate_internal_lifecycle_for_session(&session, pw, |lc| {
        if lc.critical_backup_pending {
            return false;
        }
        lc.critical_backup_pending = true;
        true
    });
}

pub(crate) fn run_auto_backup_sync_with_standards_impl(
    state: &AppState,
    load_custom_standards: impl FnOnce() -> HashMap<String, String>,
) -> Result<FrontendAutoBackupStatusDto, FrontendError> {
    let (session, resolved_pw) =
        state.authorize_and_begin_session_secret(crate::state::RequiredAccess::DailyPay, None)?;
    let pw = resolved_pw.as_deref().map(String::as_str);
    let all_sync_targets_unauthorized = state.is_sync_backup_all_targets_unauthorized();
    let last_sync_backup_error = state.last_sync_backup_error();
    let (
        security_policy,
        mut lifecycle,
        has_own_sync,
        mut seal_pending_upload,
        mut current_seal_hash,
    ) = state.with_session_required(
        &session,
        "Active wallet session changed before auto-backup sync",
        |service| {
            let sp = state
                .get_or_load_security_policy(service, pw)
                .map_err(FrontendError::from)?;
            let lc = state
                .get_or_load_internal_lifecycle(service, pw)
                .map_err(FrontendError::from)?;
            let has_own = state
                .get_or_load_own_sync_descriptor(service, pw)?
                .is_some_and(|d| !d.write_url.trim().is_empty());
            let pending = matches!(
                service.get_seal_sync_status(),
                Ok(human_money_core::SyncStatus::PendingUpload)
            );
            let cur_hash = super::local_io::current_seal_hash(service);
            Ok((sp, lc, has_own, pending, cur_hash))
        },
    )?;

    let folder_str = match &security_policy.backup_sync_folder {
        Some(f) if !f.trim().is_empty() => f.clone(),
        _ => {
            return Ok(compute_backup_status_dto(
                &security_policy,
                &lifecycle,
                has_own_sync,
                seal_pending_upload,
                all_sync_targets_unauthorized,
                current_seal_hash.as_deref(),
                last_sync_backup_error.as_deref(),
            ));
        }
    };

    if !security_policy.auto_backup_enabled
        || security_policy.backup_protection_mode.as_deref() == Some("custom_password")
    {
        return Ok(compute_backup_status_dto(
            &security_policy,
            &lifecycle,
            has_own_sync,
            seal_pending_upload,
            all_sync_targets_unauthorized,
            current_seal_hash.as_deref(),
            last_sync_backup_error.as_deref(),
        ));
    }

    let folder_path = Path::new(&folder_str);
    // Crucial USB safety check: verify is_dir(), NEVER call fs::create_dir_all if the folder is missing.
    if !folder_path.is_dir() {
        if !lifecycle.backup_dirty {
            if let Ok(Some(updated)) =
                state.mutate_internal_lifecycle_for_session(&session, pw, |lc| {
                    lc.backup_dirty = true;
                    true
                })
            {
                lifecycle = updated;
            }
        }
        return Ok(compute_backup_status_dto(
            &security_policy,
            &lifecycle,
            has_own_sync,
            seal_pending_upload,
            all_sync_targets_unauthorized,
            current_seal_hash.as_deref(),
            last_sync_backup_error.as_deref(),
        ));
    }

    let custom_standards = load_custom_standards();

    let sync_res = state.with_session(&session, |service| {
        if let Err(e) = service.require_access_mode(human_money_core::AccessMode::DailyPay, pw) {
            return Ok(Err(FrontendError::from(e)));
        }
        let target_dir = resolve_profile_backup_subdir(folder_path, service)?;
        let outcome = sync_backup_folder_impl(
            &target_dir,
            "mnemonic",
            BackupProtection::MnemonicOnly,
            pw,
            false,
            service,
            custom_standards,
        );
        match outcome {
            Ok(summary) => {
                let synced_hash = super::local_io::current_seal_hash(service);
                let has_active_sync_backup = is_sync_backup_effective(
                    &security_policy,
                    has_own_sync,
                    all_sync_targets_unauthorized,
                );
                let updated_lc = state
                    .mutate_internal_lifecycle(service, pw, |lc| {
                        lc.last_backup_at = Some(summary.timestamp.clone());
                        lc.last_local_backup_seal_hash = synced_hash.clone();
                        lc.backup_dirty = false;
                        if !has_active_sync_backup {
                            lc.critical_backup_pending = false;
                        }
                    })
                    .ok();
                let updated_pending = matches!(
                    service.get_seal_sync_status(),
                    Ok(human_money_core::SyncStatus::PendingUpload)
                );
                Ok(Ok((summary, updated_lc, updated_pending, synced_hash)))
            }
            Err(e) => {
                let is_locked = e.code == "error.wallet.locked"
                    || e.code == "error.auth.sessionTimeout"
                    || e.message.to_lowercase().contains("locked")
                    || e.message.to_lowercase().contains("session");
                if !is_locked && !lifecycle.backup_dirty {
                    let _ = state.mutate_internal_lifecycle(service, pw, |lc| {
                        lc.backup_dirty = true;
                    });
                }
                Ok(Err(e))
            }
        }
    })?;

    let Some(inner_res) = sync_res else {
        let mut dto = compute_backup_status_dto(
            &security_policy,
            &lifecycle,
            has_own_sync,
            seal_pending_upload,
            all_sync_targets_unauthorized,
            current_seal_hash.as_deref(),
            last_sync_backup_error.as_deref(),
        );
        dto.status = "locked".to_string();
        return Ok(dto);
    };

    match inner_res {
        Ok((summary, updated_lc, updated_pending, synced_hash)) => {
            if let Some(updated) = updated_lc {
                lifecycle = updated;
            }
            seal_pending_upload = updated_pending;
            current_seal_hash = synced_hash;
            let mut dto = compute_backup_status_dto(
                &security_policy,
                &lifecycle,
                has_own_sync,
                seal_pending_upload,
                all_sync_targets_unauthorized,
                current_seal_hash.as_deref(),
                last_sync_backup_error.as_deref(),
            );
            dto.changed_blobs = Some(summary.changed_blobs);
            Ok(dto)
        }
        Err(e) => {
            let is_locked = e.code == "error.wallet.locked"
                || e.code == "error.auth.sessionTimeout"
                || e.message.to_lowercase().contains("locked")
                || e.message.to_lowercase().contains("session");
            if is_locked {
                let mut dto = compute_backup_status_dto(
                    &security_policy,
                    &lifecycle,
                    has_own_sync,
                    seal_pending_upload,
                    all_sync_targets_unauthorized,
                    current_seal_hash.as_deref(),
                    last_sync_backup_error.as_deref(),
                );
                dto.status = "locked".to_string();
                Ok(dto)
            } else {
                Err(e)
            }
        }
    }
}

struct DeltaMergeError {
    message: String,
    is_base_mismatch: bool,
}

fn merge_backup_delta_into_base_classified(
    base: &mut PortableBackupContainer,
    delta: &BackupDeltaContainer,
) -> Result<(), DeltaMergeError> {
    if base.container_format != BACKUP_CONTAINER_FORMAT_V1 {
        return Err(DeltaMergeError {
            message: format!(
                "Unsupported base backup container format: {}",
                base.container_format
            ),
            is_base_mismatch: false,
        });
    }
    if delta.container_format != BACKUP_DELTA_FORMAT_V1 {
        return Err(DeltaMergeError {
            message: format!(
                "Unsupported backup delta container format: {}",
                delta.container_format
            ),
            is_base_mismatch: false,
        });
    }
    let base_manifest_bytes =
        human_money_core::hex::decode(&base.manifest_hex).map_err(|e| DeltaMergeError {
            message: format!("Invalid base manifest hex: {}", e),
            is_base_mismatch: false,
        })?;
    let actual_sha256 = sha256_hex(&base_manifest_bytes);
    if actual_sha256 != delta.base_manifest_sha256 {
        return Err(DeltaMergeError {
            message: format!(
                "Backup delta base mismatch (expected {}, got {})",
                delta.base_manifest_sha256, actual_sha256
            ),
            is_base_mismatch: true,
        });
    }

    base.manifest_hex = delta.manifest_hex.clone();
    base.created_at = delta.created_at.clone();
    for del_name in &delta.delete_blobs {
        base.blobs_hex.remove(del_name);
    }
    for (name, hex_data) in &delta.put_blobs_hex {
        base.blobs_hex.insert(name.clone(), hex_data.clone());
    }
    base.custom_standards = delta.custom_standards.clone();
    Ok(())
}

#[cfg(test)]
pub(crate) fn merge_backup_delta_into_base(
    base: &mut PortableBackupContainer,
    delta: &BackupDeltaContainer,
) -> Result<(), String> {
    merge_backup_delta_into_base_classified(base, delta).map_err(|e| e.message)
}

pub(crate) enum RemoteBackupFetchOutcome {
    Ready(PortableBackupContainer),
    BaseReadyWithUnreadableDelta {
        base: PortableBackupContainer,
        delta_error: String,
        is_base_mismatch: bool,
    },
    NotFound,
    UnsupportedFutureFormat(String),
    UnreadableLegacyOrCorrupt(String),
    TransientFailure(String),
}

fn classify_slot_open_error(
    err: humoco_market::MarketError,
    ctx: &str,
) -> RemoteBackupFetchOutcome {
    match err {
        humoco_market::MarketError::UnsupportedFutureFormat {
            component,
            found,
            max_supported,
        } => RemoteBackupFetchOutcome::UnsupportedFutureFormat(format!(
            "{} uses unsupported {} format v{} (max supported v{})",
            ctx, component, found, max_supported
        )),
        other => RemoteBackupFetchOutcome::UnreadableLegacyOrCorrupt(format!(
            "Failed to open {}: {}",
            ctx, other
        )),
    }
}

pub(crate) async fn fetch_backup_pair_resumable<F>(
    client: &reqwest::Client,
    read_url: &str,
    pubkey_hex: &str,
    master_seed: &[u8; 32],
    expected_etags: Option<(Option<&str>, Option<&str>)>,
    seen_base_etags: Option<&std::collections::HashMap<String, Vec<u8>>>,
    mut on_progress: F,
) -> (RemoteBackupFetchOutcome, Option<(String, Vec<u8>)>)
where
    F: FnMut(&'static str, crate::sync_client::DownloadProgress),
{
    let if_none_match_header = seen_base_etags
        .filter(|m| !m.is_empty())
        .map(|m| m.keys().cloned().collect::<Vec<_>>().join(", "));

    let base_res = crate::sync_client::get_slot_resumable(
        client,
        read_url,
        pubkey_hex,
        "backup",
        crate::sync_client::MAX_SLOT_BLOB_BODY_BYTES,
        if_none_match_header.as_deref(),
        |p| on_progress("downloading_backup", p),
    )
    .await;

    let (base_slot_bytes, downloaded_base_entry) = match base_res {
        Ok(crate::sync_client::DownloadSlotResult::Found { bytes, etag: _ }) => {
            // Key cross-mirror deduplication strictly by SHA-256 content hash, never opaque
            // Apache/Nginx ETags (which can collide across fixed-size padded backup buckets).
            let entry = Some((sha256_hex(&bytes), bytes.clone()));
            (bytes, entry)
        }
        Ok(crate::sync_client::DownloadSlotResult::NotModified { etag }) => {
            // Re-use cached base bytes strictly by matching ETag (only fall back to sole entry
            // when exactly one base has been seen; otherwise re-fetch without If-None-Match).
            let matched = seen_base_etags.and_then(|m| {
                etag.as_deref()
                    .and_then(|t| m.get(t))
                    .or_else(|| (m.len() == 1).then(|| m.values().next()).flatten())
            });
            if let Some(cached) = matched {
                (cached.clone(), None)
            } else {
                match crate::sync_client::get_slot_resumable(
                    client,
                    read_url,
                    pubkey_hex,
                    "backup",
                    crate::sync_client::MAX_SLOT_BLOB_BODY_BYTES,
                    None,
                    |p| on_progress("downloading_backup", p),
                )
                .await
                {
                    Ok(crate::sync_client::DownloadSlotResult::Found { bytes, etag: _ }) => {
                        let entry = Some((sha256_hex(&bytes), bytes.clone()));
                        (bytes, entry)
                    }
                    Ok(crate::sync_client::DownloadSlotResult::NotFound) => {
                        return (RemoteBackupFetchOutcome::NotFound, None);
                    }
                    Ok(crate::sync_client::DownloadSlotResult::NotModified { .. }) => {
                        return (
                            RemoteBackupFetchOutcome::TransientFailure(format!(
                                "Unexpected 304 NotModified without If-None-Match on {}",
                                read_url
                            )),
                            None,
                        );
                    }
                    Err(e) => {
                        return (
                            RemoteBackupFetchOutcome::TransientFailure(format!(
                                "Failed to re-fetch backup base from {}: {}",
                                read_url, e
                            )),
                            None,
                        );
                    }
                }
            }
        }
        Ok(crate::sync_client::DownloadSlotResult::NotFound) => {
            return (RemoteBackupFetchOutcome::NotFound, None);
        }
        Err(e) => {
            return (
                RemoteBackupFetchOutcome::TransientFailure(format!(
                    "Failed to fetch backup base from {}: {}",
                    read_url, e
                )),
                None,
            );
        }
    };

    let delta_res = crate::sync_client::get_slot_resumable(
        client,
        read_url,
        pubkey_hex,
        "backup_delta",
        crate::sync_client::MAX_SLOT_BLOB_BODY_BYTES,
        None,
        |p| on_progress("downloading_delta", p),
    )
    .await;

    let delta_slot_bytes_opt = match delta_res {
        Ok(crate::sync_client::DownloadSlotResult::Found { bytes, .. }) => Some(bytes),
        Ok(crate::sync_client::DownloadSlotResult::NotFound) => None,
        Ok(crate::sync_client::DownloadSlotResult::NotModified { .. }) => {
            return (
                RemoteBackupFetchOutcome::TransientFailure(format!(
                    "Unexpected NotModified on backup_delta fetch from {}",
                    read_url
                )),
                downloaded_base_entry,
            );
        }
        Err(e) => {
            // CRITICAL anti-double-spend invariant: transient delta failure MUST NOT fall back to base!
            return (
                RemoteBackupFetchOutcome::TransientFailure(format!(
                    "Failed to fetch backup_delta from {}: {}",
                    read_url, e
                )),
                downloaded_base_entry,
            );
        }
    };

    if let Some((exp_base_opt, exp_delta_opt)) = expected_etags {
        let actual_base_sha = sha256_hex(&base_slot_bytes);
        if exp_base_opt != Some(actual_base_sha.as_str()) {
            return (
                RemoteBackupFetchOutcome::TransientFailure(format!(
                    "Remote backup base ETag drifted during GET on {}",
                    read_url
                )),
                downloaded_base_entry,
            );
        }
        let actual_delta_sha = delta_slot_bytes_opt.as_deref().map(sha256_hex);
        if exp_delta_opt != actual_delta_sha.as_deref() {
            return (
                RemoteBackupFetchOutcome::TransientFailure(format!(
                    "Remote backup_delta ETag drifted during GET on {}",
                    read_url
                )),
                downloaded_base_entry,
            );
        }
    }

    let unpadded_base =
        match humoco_market::open_backup_slot_bytes(&base_slot_bytes, master_seed, "backup") {
            Ok(bytes) => bytes,
            Err(e) => {
                return (
                    classify_slot_open_error(e, "backup slot"),
                    downloaded_base_entry,
                )
            }
        };
    let mut base_container = match parse_portable_backup_container(&unpadded_base) {
        Ok(c) => c,
        Err(e) => {
            return (
                RemoteBackupFetchOutcome::UnreadableLegacyOrCorrupt(format!(
                    "Unreadable backup container on {}: {}",
                    read_url, e.message
                )),
                downloaded_base_entry,
            );
        }
    };
    if human_money_core::hex::decode(&base_container.manifest_hex).is_err() {
        return (
            RemoteBackupFetchOutcome::UnreadableLegacyOrCorrupt(format!(
                "Invalid backup manifest hex on {}",
                read_url
            )),
            downloaded_base_entry,
        );
    }

    if let Some(delta_slot_bytes) = delta_slot_bytes_opt {
        let unpadded_delta = match humoco_market::open_backup_slot_bytes(
            &delta_slot_bytes,
            master_seed,
            "backup_delta",
        ) {
            Ok(bytes) => bytes,
            Err(e @ humoco_market::MarketError::UnsupportedFutureFormat { .. }) => {
                return (
                    classify_slot_open_error(e, "backup_delta slot"),
                    downloaded_base_entry,
                );
            }
            Err(e) => {
                return (
                    RemoteBackupFetchOutcome::BaseReadyWithUnreadableDelta {
                        base: base_container,
                        delta_error: format!("Failed to open backup_delta slot: {}", e),
                        is_base_mismatch: false,
                    },
                    downloaded_base_entry,
                );
            }
        };
        let delta_container: BackupDeltaContainer = match serde_json::from_slice(&unpadded_delta) {
            Ok(d) => d,
            Err(e) => {
                return (
                    RemoteBackupFetchOutcome::BaseReadyWithUnreadableDelta {
                        base: base_container,
                        delta_error: format!(
                            "Unreadable backup_delta container on {}: {}",
                            read_url, e
                        ),
                        is_base_mismatch: false,
                    },
                    downloaded_base_entry,
                );
            }
        };
        if let Err(e) =
            merge_backup_delta_into_base_classified(&mut base_container, &delta_container)
        {
            return (
                RemoteBackupFetchOutcome::BaseReadyWithUnreadableDelta {
                    base: base_container,
                    delta_error: format!(
                        "Failed to merge backup_delta on {}: {}",
                        read_url, e.message
                    ),
                    is_base_mismatch: e.is_base_mismatch,
                },
                downloaded_base_entry,
            );
        }
    }

    (
        RemoteBackupFetchOutcome::Ready(base_container),
        downloaded_base_entry,
    )
}

async fn fetch_backup_pair_once(
    client: &reqwest::Client,
    read_url: &str,
    pubkey_hex: &str,
    master_seed: &[u8; 32],
    expected_etags: Option<(Option<&str>, Option<&str>)>,
) -> RemoteBackupFetchOutcome {
    fetch_backup_pair_resumable(
        client,
        read_url,
        pubkey_hex,
        master_seed,
        expected_etags,
        None,
        |_, _| {},
    )
    .await
    .0
}

pub(crate) async fn fetch_and_merge_backup_slot_strict(
    client: &reqwest::Client,
    read_url: &str,
    pubkey_hex: &str,
    master_seed: &[u8; 32],
    expected_etags: Option<(Option<&str>, Option<&str>)>,
) -> RemoteBackupFetchOutcome {
    let first =
        fetch_backup_pair_once(client, read_url, pubkey_hex, master_seed, expected_etags).await;
    if matches!(
        first,
        RemoteBackupFetchOutcome::BaseReadyWithUnreadableDelta {
            is_base_mismatch: true,
            ..
        }
    ) {
        let second =
            fetch_backup_pair_once(client, read_url, pubkey_hex, master_seed, expected_etags).await;
        if expected_etags.is_none() {
            if let RemoteBackupFetchOutcome::BaseReadyWithUnreadableDelta {
                base,
                delta_error,
                is_base_mismatch: true,
            } = second
            {
                log::warn!(
                    "Ignoring orphaned backup_delta from {} during restore probe: {}",
                    read_url,
                    delta_error
                );
                return RemoteBackupFetchOutcome::Ready(base);
            }
        }
        return second;
    }
    first
}

pub(super) struct AuthorizedBackupTarget {
    desc: humoco_market::DropDescriptor,
    norm_write_url: String,
    cap_pubkey: String,
    remote_base_etag: Option<String>,
    remote_delta_etag: Option<String>,
    ttl_days: Option<u32>,
    effective_base_max_bytes: usize,
    effective_delta_max_bytes: usize,
    delta_authorized: bool,
}

pub(super) const BACKUP_DELTA_MAX_SEAL_GAP: u64 = 192;

pub(super) fn target_eligible_for_delta_without_size(
    target: &AuthorizedBackupTarget,
    state: &crate::state::StoredBackupSyncState,
    local_epoch: u32,
    local_tx_nonce: u64,
    now_secs: u64,
    force_base_urls: &std::collections::HashSet<String>,
) -> bool {
    if !target.delta_authorized || force_base_urls.contains(&target.norm_write_url) {
        return false;
    }
    if state.base_seal_epoch != Some(local_epoch) {
        return false;
    }
    if !state.base_seal_tx_nonce.is_some_and(|base_nonce| {
        local_tx_nonce >= base_nonce && local_tx_nonce - base_nonce < BACKUP_DELTA_MAX_SEAL_GAP
    }) {
        return false;
    }
    let Some(cur_sha) = state.base_manifest_sha256.as_deref() else {
        return false;
    };
    let Some(m) = state.mirrors_by_write_url.get(&target.norm_write_url) else {
        return false;
    };
    if m.base_manifest_sha256 != cur_sha {
        return false;
    }
    if target.remote_base_etag.is_none() {
        return false;
    }
    if m.base_slot_etag
        .as_ref()
        .is_some_and(|exp| target.remote_base_etag.as_deref() != Some(exp.as_str()))
    {
        return false;
    }
    if m.delta_slot_etag != target.remote_delta_etag {
        return false;
    }
    let max_delta_age_secs = target
        .ttl_days
        .or_else(|| m.last_known_ttl_days.and_then(|d| u32::try_from(d).ok()))
        .filter(|&d| d > 0)
        .map(|d| BACKUP_BASE_TTL_SECS.min(u64::from((d / 2).max(1)) * 86_400))
        .unwrap_or(BACKUP_BASE_TTL_SECS);
    now_secs.saturating_sub(m.base_uploaded_at) < max_delta_age_secs
}

pub(super) fn target_can_use_delta(
    target: &AuthorizedBackupTarget,
    state: &crate::state::StoredBackupSyncState,
    local_epoch: u32,
    local_tx_nonce: u64,
    delta_len: usize,
    now_secs: u64,
    force_base_urls: &std::collections::HashSet<String>,
) -> bool {
    if !target_eligible_for_delta_without_size(
        target,
        state,
        local_epoch,
        local_tx_nonce,
        now_secs,
        force_base_urls,
    ) {
        return false;
    }
    if delta_len > target.effective_delta_max_bytes {
        return false;
    }
    let Some(m) = state.mirrors_by_write_url.get(&target.norm_write_url) else {
        return false;
    };
    delta_len <= m.base_padded_bytes / 2
}

pub async fn sync_backup_impl(
    password: Option<String>,
    is_wifi: Option<bool>,
    state: &AppState,
    app: &tauri::AppHandle,
) -> Result<FrontendBackupSyncResult, FrontendError> {
    let custom_standards = collect_custom_standards(app);
    sync_backup_with_standards_and_app_impl(password, is_wifi, custom_standards, Some(app), state)
        .await
}

struct BackupSyncReady {
    security_policy: crate::settings::SecurityPolicy,
    my_ed_sk: ed25519_dalek::SigningKey,
    master_seed: zeroize::Zeroizing<[u8; 32]>,
    own_admin_opt: Option<crate::state::StoredSyncAdmin>,
}

enum BackupSyncPrep {
    Disabled,
    SkipWifi,
    Ready(Box<BackupSyncReady>),
}

struct PreflightBackupContext {
    backup_sync_state: crate::state::StoredBackupSyncState,
    preflight_epoch: u32,
    preflight_tx_nonce: u64,
    probe_lock_pubs: HashMap<String, String>,
}

struct MirrorInspectionOutcome {
    errors: Vec<String>,
    skip_urls: std::collections::HashSet<String>,
    force_base_urls: std::collections::HashSet<String>,
    mirror_anomalies: HashMap<String, crate::settings::WalletSyncAlert>,
    pending_sync_alert: Option<crate::settings::WalletSyncAlert>,
    early_abort: Option<FrontendBackupSyncResult>,
}

struct PreparedBackupPayloads {
    base_manifest_bytes: Option<Vec<u8>>,
    base_manifest_sha256: Option<String>,
    base_padded_bytes: Option<Vec<u8>>,
    delta_padded_opt: Option<Vec<u8>>,
    local_epoch: u32,
    local_tx_nonce: u64,
    local_seal_hash: String,
    pending_seal_hash: Option<String>,
}

struct BackupUploadStats {
    uploaded_to: usize,
    last_uploaded_bytes: usize,
    base_uploaded_any: bool,
    state_dirty: bool,
    max_retry_after_secs: Option<u64>,
    errors: Vec<String>,
    errored_urls: std::collections::HashSet<String>,
}

struct BackupTargetClassification {
    private_urls: std::collections::HashSet<String>,
    active_private_drop_pubs: HashMap<String, String>,
    unpinned_starter_urls: std::collections::HashSet<String>,
    unpinned_starters: Vec<crate::settings::StoredPublicSync>,
}

fn is_url_pinned_in_priority(priority_urls: &[String], write_url: &str, read_url: &str) -> bool {
    if priority_urls.is_empty() {
        return false;
    }
    let norm_write = normalize_sync_url(write_url);
    let norm_read = normalize_sync_url(read_url);
    priority_urls.iter().any(|raw| {
        let p = normalize_sync_url(raw);
        !p.is_empty() && (p == norm_write || (!norm_read.is_empty() && p == norm_read))
    })
}

fn canonical_drop_pub_key(raw: &str) -> String {
    crate::services::common::canonical_drop_pub_hex(raw)
        .unwrap_or_else(|_| raw.trim().to_ascii_lowercase())
}

fn classify_backup_targets(
    policy: &crate::settings::SecurityPolicy,
    own_desc_opt: Option<&humoco_market::DropDescriptor>,
    own_sunset_at: Option<u64>,
    candidate_targets: &[humoco_market::DropDescriptor],
) -> BackupTargetClassification {
    let mut private_urls = std::collections::HashSet::new();
    if let Some(own) = own_desc_opt {
        if own_sunset_at.is_none() {
            let norm = normalize_sync_url(&own.write_url);
            if !norm.is_empty() {
                private_urls.insert(norm);
            }
        }
    }
    for contact_sync in &policy.market_selected_syncs {
        if crate::services::sync_endpoints::is_endpoint_deprecating(&contact_sync.status)
            || crate::services::sync_endpoints::is_endpoint_revoked(&contact_sync.status)
        {
            continue;
        }
        let norm = normalize_sync_url(&contact_sync.write_url);
        if !norm.is_empty() {
            private_urls.insert(norm);
        }
    }

    let mut active_private_drop_pubs = HashMap::new();
    for target in candidate_targets {
        let norm = normalize_sync_url(&target.write_url);
        if private_urls.contains(&norm) {
            let drop_pub = canonical_drop_pub_key(&target.drop_pub);
            if !drop_pub.is_empty() {
                active_private_drop_pubs.insert(norm, drop_pub);
            }
        }
    }

    let mut unpinned_starter_urls = std::collections::HashSet::new();
    let mut unpinned_starters = Vec::new();
    for public_sync in &policy.public_syncs {
        let norm = normalize_sync_url(&public_sync.write_url);
        if norm.is_empty() || private_urls.contains(&norm) {
            continue;
        }
        if public_sync.is_starter_sync
            && !is_url_pinned_in_priority(
                &policy.sync_priority_urls,
                &public_sync.write_url,
                &public_sync.read_url,
            )
            && unpinned_starter_urls.insert(norm)
        {
            unpinned_starters.push(public_sync.clone());
        }
    }

    BackupTargetClassification {
        private_urls,
        active_private_drop_pubs,
        unpinned_starter_urls,
        unpinned_starters,
    }
}

fn count_independent_active_private_mirrors(
    active_private_drop_pubs: &HashMap<String, String>,
    mirrors_by_write_url: &std::collections::BTreeMap<String, crate::state::BackupMirrorState>,
    errored_urls: &std::collections::HashSet<String>,
    local_epoch: u32,
    local_tx_nonce: u64,
) -> usize {
    let mut distinct_urls = std::collections::HashSet::new();
    let mut distinct_drop_pubs = std::collections::HashSet::new();
    for (norm_url, drop_pub) in active_private_drop_pubs {
        if errored_urls.contains(norm_url) {
            continue;
        }
        let Some(mirror) = mirrors_by_write_url.get(norm_url) else {
            continue;
        };
        if mirror.anomaly.is_some() {
            continue;
        }
        if mirror.last_synced_epoch == local_epoch && mirror.last_synced_tx_nonce == local_tx_nonce
        {
            distinct_urls.insert(norm_url.as_str());
            distinct_drop_pubs.insert(drop_pub.as_str());
        }
    }
    distinct_urls.len().min(distinct_drop_pubs.len())
}

fn load_backup_sync_prep(
    state: &AppState,
    session: &crate::session::SessionToken,
    pw: Option<&str>,
    is_wifi: Option<bool>,
) -> Result<BackupSyncPrep, FrontendError> {
    state.with_session_required(
        session,
        "Active wallet session changed before starting backup sync",
        |service| {
            let security_policy = state
                .get_or_load_security_policy(service, pw)
                .map_err(FrontendError::from)?;
            if !security_policy.auto_sync_enabled || !security_policy.sync_backup_enabled {
                return Ok(BackupSyncPrep::Disabled);
            }
            let ui_prefs = state
                .get_or_load_ui_preferences(service, pw)
                .map_err(FrontendError::from)?;
            if ui_prefs.market_poll_wifi_only && is_wifi == Some(false) {
                return Ok(BackupSyncPrep::SkipWifi);
            }
            if service
                .get_seal_lock_reason(pw)
                .map_err(FrontendError::from)?
                .is_some()
            {
                return Err(FrontendError::from(
                    "Wallet is locked due to a seal conflict; sync backup upload aborted."
                        .to_string(),
                ));
            }
            let my_ed_sk = service
                .with_wallet_and_identity(|_w, id| id.signing_key.clone())
                .map_err(FrontendError::from)?;
            let master_seed = zeroize::Zeroizing::new(my_ed_sk.to_bytes());
            let own_admin_opt =
                crate::services::sync_engine::admin::load_stored_sync_admin_opt(service, pw)?;
            Ok(BackupSyncPrep::Ready(Box::new(BackupSyncReady {
                security_policy,
                my_ed_sk,
                master_seed,
                own_admin_opt,
            })))
        },
    )
}

async fn discover_authorized_backup_targets(
    state: &AppState,
    probe_client: &reqwest::Client,
    candidate_targets: Vec<humoco_market::DropDescriptor>,
    private_urls: &std::collections::HashSet<String>,
    unpinned_starter_urls: &std::collections::HashSet<String>,
    master_seed: &[u8; 32],
    my_ed_sk: &ed25519_dalek::SigningKey,
) -> (Vec<AuthorizedBackupTarget>, Vec<String>, Option<u64>) {
    // Probe private & pinned/community targets before unpinned starter syncs so
    // unpinned starters are skipped with zero HEAD traffic once >= 2 private mirrors pass.
    let (primary_candidates, starter_candidates): (Vec<_>, Vec<_>) = candidate_targets
        .into_iter()
        .partition(|d| !unpinned_starter_urls.contains(&normalize_sync_url(&d.write_url)));
    let ordered_candidates = primary_candidates.into_iter().chain(starter_candidates);

    let mut authorized_targets: Vec<AuthorizedBackupTarget> = Vec::new();
    let mut probe_errors = Vec::new();
    let mut max_retry_after_secs: Option<u64> = None;
    let mut independent_private_urls = std::collections::HashSet::new();
    let mut independent_private_drop_pubs = std::collections::HashSet::new();
    for sync_desc in ordered_candidates {
        let candidate_norm_url = normalize_sync_url(&sync_desc.write_url);
        if independent_private_urls.len() >= 2
            && independent_private_drop_pubs.len() >= 2
            && unpinned_starter_urls.contains(&candidate_norm_url)
        {
            continue;
        }
        let cap_pubkey =
            match DropChannelSigner::new(master_seed, my_ed_sk, &sync_desc).derive_slot_pubkey() {
                Ok(pk) => pk,
                Err(_) => continue,
            };

        if state.is_origin_cooling_down(&sync_desc.write_url, std::time::Instant::now()) {
            probe_errors.push(format!(
                "Backup probe for {} deferred: server origin cooling down after HTTP 429",
                sync_desc.write_url
            ));
            continue;
        }
        if state.is_origin_channel_write_unauthorized(
            &sync_desc.write_url,
            "backup",
            std::time::Instant::now(),
        ) {
            probe_errors.push(format!(
                "Backup probe for {} deferred: backup channel unauthorized (HTTP 403)",
                sync_desc.write_url
            ));
            continue;
        }

        match crate::sync_client::head_slot_capability(
            probe_client,
            &sync_desc.write_url,
            &cap_pubkey,
            "backup",
        )
        .await
        {
            Ok(cap) => {
                if cap.authorized {
                    state.clear_write_unauthorized_channel(&sync_desc.write_url, "backup");
                    let (delta_authorized, remote_delta_etag, effective_delta_max_bytes) =
                        match crate::sync_client::head_slot_capability(
                            probe_client,
                            &sync_desc.write_url,
                            &cap_pubkey,
                            "backup_delta",
                        )
                        .await
                        {
                            Ok(dcap) => {
                                if dcap.authorized {
                                    state.clear_write_unauthorized_channel(
                                        &sync_desc.write_url,
                                        "backup_delta",
                                    );
                                }
                                (
                                    dcap.authorized,
                                    if dcap.authorized {
                                        dcap.slot_etag
                                    } else {
                                        None
                                    },
                                    dcap.max_bytes
                                        .filter(|&v| v > 0)
                                        .unwrap_or(humoco_market::DROP_BACKUP_DELTA_MAX_BYTES),
                                )
                            }
                            Err(err) => {
                                state.record_origin_cooldown_for_sync_error(
                                    &sync_desc.write_url,
                                    &err,
                                );
                                if let Some(secs) = err.retry_after_secs() {
                                    max_retry_after_secs = Some(
                                        max_retry_after_secs.map_or(secs, |prev| prev.max(secs)),
                                    );
                                }
                                probe_errors.push(format!(
                                    "Backup delta capability probe failed for {}: {}",
                                    sync_desc.write_url, err
                                ));
                                continue;
                            }
                        };
                    let norm_write_url = normalize_sync_url(&sync_desc.write_url);
                    let is_private_independent = private_urls.contains(&norm_write_url)
                        && !state.is_sync_channel_quota_exceeded(
                            &sync_desc.write_url,
                            &["backup", "backup_delta"],
                        );
                    let canon_drop_pub = canonical_drop_pub_key(&sync_desc.drop_pub);
                    if is_private_independent && !canon_drop_pub.is_empty() {
                        independent_private_urls.insert(norm_write_url.clone());
                        independent_private_drop_pubs.insert(canon_drop_pub);
                        if independent_private_urls.len() >= 2
                            && independent_private_drop_pubs.len() >= 2
                        {
                            authorized_targets
                                .retain(|t| !unpinned_starter_urls.contains(&t.norm_write_url));
                        }
                    }
                    if independent_private_urls.len() >= 2
                        && independent_private_drop_pubs.len() >= 2
                        && unpinned_starter_urls.contains(&norm_write_url)
                    {
                        continue;
                    }
                    authorized_targets.push(AuthorizedBackupTarget {
                        desc: sync_desc,
                        norm_write_url,
                        cap_pubkey,
                        remote_base_etag: cap.slot_etag,
                        remote_delta_etag,
                        ttl_days: cap.ttl_days,
                        effective_base_max_bytes: cap
                            .max_bytes
                            .filter(|&v| v > 0)
                            .unwrap_or(humoco_market::DROP_BACKUP_MAX_BYTES),
                        effective_delta_max_bytes,
                        delta_authorized,
                    });
                    if authorized_targets.len() >= humoco_market::MAX_CARD_DROPS {
                        break;
                    }
                }
            }
            Err(err) => {
                state.record_origin_cooldown_for_sync_error(&sync_desc.write_url, &err);
                if let Some(secs) = err.retry_after_secs() {
                    max_retry_after_secs =
                        Some(max_retry_after_secs.map_or(secs, |prev| prev.max(secs)));
                }
                probe_errors.push(format!(
                    "Backup capability probe failed for {}: {}",
                    sync_desc.write_url, err
                ));
            }
        }
    }
    (authorized_targets, probe_errors, max_retry_after_secs)
}

fn load_preflight_backup_context(
    state: &AppState,
    session: &crate::session::SessionToken,
    pw: Option<&str>,
) -> Result<PreflightBackupContext, FrontendError> {
    state.with_session_required(
        session,
        "Active wallet session changed before preparing backup upload",
        |service| {
            let current_seal = service.get_current_seal().map_err(FrontendError::from)?;
            let (local_epoch, local_tx_nonce) = match current_seal {
                Some(s) => (s.payload.epoch, s.payload.tx_nonce),
                None => (0, 0),
            };
            let mut stored_state = crate::state::load_store_or_default(
                service,
                crate::state::STORE_BACKUP_SYNC_STATE,
                pw,
            )
            .map_err(FrontendError::from)?;
            // Normalize mirror keys consistently to canonical normalized write_url.
            let mut normalized_mirrors = std::collections::BTreeMap::new();
            for (raw_url, mirror) in std::mem::take(&mut stored_state.mirrors_by_write_url) {
                normalized_mirrors.insert(normalize_sync_url(&raw_url), mirror);
            }
            stored_state.mirrors_by_write_url = normalized_mirrors;

            let lc = state
                .get_or_load_internal_lifecycle(service, pw)
                .map_err(FrontendError::from)?;
            let mut lock_pubs = HashMap::new();
            for probe in lc.l2_probe_cache.values() {
                if !probe.delegation_valid {
                    continue;
                }
                let norm_write = normalize_sync_url(&probe.write_url);
                let lp = probe.lock_pub.trim().to_ascii_lowercase();
                if !norm_write.is_empty() && !lp.is_empty() {
                    lock_pubs.insert(norm_write, lp);
                }
            }
            Ok(PreflightBackupContext {
                backup_sync_state: stored_state,
                preflight_epoch: local_epoch,
                preflight_tx_nonce: local_tx_nonce,
                probe_lock_pubs: lock_pubs,
            })
        },
    )
}

#[allow(clippy::too_many_arguments)]
async fn inspect_remote_mirrors_for_anomalies(
    state: &AppState,
    app: Option<&tauri::AppHandle>,
    session: &crate::session::SessionToken,
    pw: Option<&str>,
    probe_client: &reqwest::Client,
    authorized_targets: &[AuthorizedBackupTarget],
    master_seed: &[u8; 32],
    backup_sync_state: &crate::state::StoredBackupSyncState,
    preflight_epoch: u32,
    preflight_tx_nonce: u64,
    preflight_now_secs: u64,
) -> Result<MirrorInspectionOutcome, FrontendError> {
    let mut errors = Vec::new();
    let mut skip_urls = std::collections::HashSet::new();
    let mut force_base_urls = std::collections::HashSet::new();
    let mut mirror_anomalies: HashMap<String, crate::settings::WalletSyncAlert> = HashMap::new();
    let mut pending_sync_alert: Option<crate::settings::WalletSyncAlert> = None;

    for target in authorized_targets {
        let mirror_opt = backup_sync_state
            .mirrors_by_write_url
            .get(&target.norm_write_url)
            .cloned();
        let fast_path_match = target.remote_base_etag.is_some()
            && mirror_opt.as_ref().is_some_and(|m| {
                m.base_slot_etag == target.remote_base_etag
                    && m.delta_slot_etag == target.remote_delta_etag
                    && (preflight_epoch, preflight_tx_nonce)
                        >= (m.last_synced_epoch, m.last_synced_tx_nonce)
            });
        if fast_path_match {
            continue;
        }

        if target.remote_base_etag.is_some() {
            let container = match fetch_and_merge_backup_slot_strict(
                probe_client,
                &target.desc.read_url,
                &target.cap_pubkey,
                master_seed,
                Some((
                    target.remote_base_etag.as_deref(),
                    target.remote_delta_etag.as_deref(),
                )),
            )
            .await
            {
                RemoteBackupFetchOutcome::Ready(c) => c,
                RemoteBackupFetchOutcome::BaseReadyWithUnreadableDelta {
                    base,
                    delta_error,
                    ..
                } => {
                    // Corrupt/mismatched delta triggers a fresh CAS base upload, while STILL
                    // running full seal inspection against the valid base container below.
                    log::warn!(
                        "Ignoring unreadable/orphaned backup_delta on {} and scheduling fresh CAS base upload: {}",
                        target.desc.write_url,
                        delta_error
                    );
                    force_base_urls.insert(target.norm_write_url.clone());
                    base
                }
                RemoteBackupFetchOutcome::UnsupportedFutureFormat(msg) => {
                    skip_urls.insert(target.norm_write_url.clone());
                    errors.push(format!(
                        "Inspection stopped for {}: {}",
                        target.desc.write_url, msg
                    ));
                    continue;
                }
                RemoteBackupFetchOutcome::NotFound => {
                    skip_urls.insert(target.norm_write_url.clone());
                    errors.push(format!(
                        "Inspection skipped for {}: remote backup base disappeared unexpectedly",
                        target.desc.write_url
                    ));
                    continue;
                }
                RemoteBackupFetchOutcome::TransientFailure(msg) => {
                    skip_urls.insert(target.norm_write_url.clone());
                    errors.push(format!(
                        "Inspection skipped for {}: {}",
                        target.desc.write_url, msg
                    ));
                    continue;
                }
                RemoteBackupFetchOutcome::UnreadableLegacyOrCorrupt(msg) => {
                    // Fail-closed != deadlock on own slot: never merge legacy/unreadable
                    // remote slot bytes, and force a fresh CAS overwrite instead of blocking.
                    log::warn!(
                        "Replacing unreadable/legacy backup slot on {} cleanly via CAS base upload: {}",
                        target.desc.write_url,
                        msg
                    );
                    force_base_urls.insert(target.norm_write_url.clone());
                    continue;
                }
            };
            let Ok(manifest_bytes) = human_money_core::hex::decode(&container.manifest_hex) else {
                log::warn!(
                    "Replacing backup slot with invalid manifest hex on {} via CAS base upload",
                    target.desc.write_url
                );
                force_base_urls.insert(target.norm_write_url.clone());
                continue;
            };

            let (report, classification, local_seed_recovery_info, inspect_err) = state
                .with_session_required(
                    session,
                    "Active wallet session changed during backup inspection",
                    |service| {
                        let report = match service
                            .inspect_mnemonic_backup_with_unlocked_identity(&manifest_bytes, pw)
                        {
                            Ok(r) => r,
                            Err(err) => return Ok((None, None, None, Some(err))),
                        };
                        let local_is_seed_recovery = service
                            .is_current_epoch_seed_recovery(pw)
                            .map_err(FrontendError::from)?;
                        let takeover_confirmed = state
                            .get_or_load_internal_lifecycle(service, pw)
                            .map_err(FrontendError::from)?
                            .takeover_confirmed_epoch
                            == Some(preflight_epoch);
                        let local_instance_id = service
                            .with_wallet_and_identity(|w, _id| w.local_instance_id.clone())
                            .map_err(FrontendError::from)?;
                        let cls = match report.sync_state {
                            Some(human_money_core::SealSyncState::RemoteIsNewer)
                            | Some(human_money_core::SealSyncState::ForkDetected) => Some(
                                service
                                    .classify_remote_seal_chain(
                                        &report.manifest.seal,
                                        &report.manifest.seal_chain,
                                        pw,
                                    )
                                    .map_err(FrontendError::from)?,
                            ),
                            _ => None,
                        };
                        Ok((
                            Some(report),
                            cls,
                            Some((local_is_seed_recovery, takeover_confirmed, local_instance_id)),
                            None,
                        ))
                    },
                )?;
            if let Some(err) = inspect_err {
                skip_urls.insert(target.norm_write_url.clone());
                errors.push(format!(
                    "Inspection failed for {}: {}",
                    target.desc.write_url, err
                ));
                continue;
            }
            let report = report.expect("report present when inspect_err is None");

            // CRITICAL data-loss guard (checked BEFORE LocalIsNewer/classification!):
            // A freshly seed-recovered empty wallet (Epoch 1) that has NEVER uploaded to any
            // mirror must NEVER silently overwrite a valid remote backup from another device
            // (e.g. Device A's Epoch-0 backup).
            if let Some((true, false, ref local_instance_id)) = local_seed_recovery_info {
                if mirror_opt.is_none()
                    && report.manifest.seal.payload.instance_id != *local_instance_id
                {
                    let has_signed_ack_proof = mirror_opt
                        .as_ref()
                        .and_then(|m| m.last_slot_ack.as_ref())
                        .is_some();
                    let stale_cls =
                        human_money_core::models::seal::RemoteSealClassification::StaleLocalBackup {
                            remote_epoch: report.manifest.seal.payload.epoch,
                            remote_tx_nonce: report.manifest.seal.payload.tx_nonce,
                        };
                    let _locked_down =
                        crate::services::seal_sync::apply_remote_seal_classification(
                            state,
                            app,
                            session,
                            pw,
                            &stale_cls,
                            &target.desc.write_url,
                            Some(report.manifest.seal.payload.epoch),
                            Some(report.manifest.seal.payload.tx_nonce),
                            preflight_epoch,
                            preflight_tx_nonce,
                            has_signed_ack_proof,
                        )?;
                    let err_msg = format!(
                        "SEED_RECOVERY_EXISTING_BACKUP_GUARD: Existing valid backup (epoch {}, nonce {}) found on {} — refusing to overwrite with empty seed-recovered wallet",
                        report.manifest.seal.payload.epoch,
                        report.manifest.seal.payload.tx_nonce,
                        target.desc.write_url
                    );
                    return Ok(MirrorInspectionOutcome {
                        errors,
                        skip_urls,
                        force_base_urls,
                        mirror_anomalies,
                        pending_sync_alert,
                        early_abort: Some(FrontendBackupSyncResult {
                            uploaded_to: 0,
                            authorized_targets: authorized_targets.len(),
                            padded_bytes: 0,
                            timestamp: None,
                            errors: vec![err_msg],
                            retry_after_secs: None,
                            skipped_wifi_only: false,
                        }),
                    });
                }
            }
            if let Some(cls) = classification {
                match cls {
                    human_money_core::models::seal::RemoteSealClassification::Synchronized
                    | human_money_core::models::seal::RemoteSealClassification::LocalIsNewer => {
                        // e.g. freshly seed-recovered Device B seeing Device A's older epoch 0 backup.
                    }
                    other => {
                        let has_signed_ack_proof = mirror_opt
                            .as_ref()
                            .and_then(|m| m.last_slot_ack.as_ref())
                            .is_some();
                        let _locked_down =
                            crate::services::seal_sync::apply_remote_seal_classification(
                                state,
                                app,
                                session,
                                pw,
                                &other,
                                &target.desc.write_url,
                                Some(report.manifest.seal.payload.epoch),
                                Some(report.manifest.seal.payload.tx_nonce),
                                preflight_epoch,
                                preflight_tx_nonce,
                                has_signed_ack_proof,
                            )?;
                        let err_msg = match other {
                            human_money_core::models::seal::RemoteSealClassification::SupersededByHandover {
                                target_epoch,
                                ..
                            } => format!(
                                "SUPERSEDED_BY_HANDOVER: Wallet superseded by epoch {} on {}",
                                target_epoch, target.desc.write_url
                            ),
                            human_money_core::models::seal::RemoteSealClassification::ConcurrentCloneDetected => {
                                format!(
                                    "CONCURRENT_CLONE_DETECTED: Another device uses this wallet epoch on {}",
                                    target.desc.write_url
                                )
                            }
                            human_money_core::models::seal::RemoteSealClassification::ForkDetected => {
                                format!(
                                    "FORK_DETECTED: Conflicting wallet state detected on {}",
                                    target.desc.write_url
                                )
                            }
                            _ => format!(
                                "STALE_LOCAL_BACKUP: Newer backup state (epoch {}, nonce {}) exists on {}",
                                report.manifest.seal.payload.epoch,
                                report.manifest.seal.payload.tx_nonce,
                                target.desc.write_url
                            ),
                        };
                        return Ok(MirrorInspectionOutcome {
                            errors,
                            skip_urls,
                            force_base_urls,
                            mirror_anomalies,
                            pending_sync_alert,
                            early_abort: Some(FrontendBackupSyncResult {
                                uploaded_to: 0,
                                authorized_targets: authorized_targets.len(),
                                padded_bytes: 0,
                                timestamp: None,
                                errors: vec![err_msg],
                                retry_after_secs: None,
                                skipped_wifi_only: false,
                            }),
                        });
                    }
                }
            }

            if let Some(ref m) = mirror_opt {
                if (
                    report.manifest.seal.payload.epoch,
                    report.manifest.seal.payload.tx_nonce,
                ) < (m.last_synced_epoch, m.last_synced_tx_nonce)
                {
                    let alert = crate::settings::WalletSyncAlert {
                        kind: "server_rollback".to_string(),
                        mirror_write_url: target.desc.write_url.clone(),
                        remote_epoch: Some(report.manifest.seal.payload.epoch),
                        remote_tx_nonce: Some(report.manifest.seal.payload.tx_nonce),
                        local_epoch: m.last_synced_epoch,
                        local_tx_nonce: m.last_synced_tx_nonce,
                        detected_at: Utc::now().to_rfc3339(),
                        has_signed_ack_proof: m.last_slot_ack.is_some(),
                    };
                    force_base_urls.insert(target.norm_write_url.clone());
                    mirror_anomalies.insert(target.norm_write_url.clone(), alert.clone());
                    pending_sync_alert = Some(alert);
                }
            }
        } else if let Some(ref m) = mirror_opt {
            if m.base_uploaded_at > 0 {
                let ttl_days_eff = target.ttl_days.map(u64::from).or(m.last_known_ttl_days);
                let ttl_secs = ttl_days_eff
                    .filter(|&d| d > 0)
                    .map(|d| d.saturating_mul(86_400));
                let within_ttl = match ttl_secs {
                    None => true,
                    Some(secs) => {
                        preflight_now_secs
                            .saturating_sub(m.base_uploaded_at)
                            .saturating_add(3600)
                            < secs
                    }
                };
                if within_ttl {
                    let alert = crate::settings::WalletSyncAlert {
                        kind: "unexpected_data_loss".to_string(),
                        mirror_write_url: target.desc.write_url.clone(),
                        remote_epoch: None,
                        remote_tx_nonce: None,
                        local_epoch: m.last_synced_epoch,
                        local_tx_nonce: m.last_synced_tx_nonce,
                        detected_at: Utc::now().to_rfc3339(),
                        has_signed_ack_proof: m.last_slot_ack.is_some(),
                    };
                    mirror_anomalies.insert(target.norm_write_url.clone(), alert.clone());
                    pending_sync_alert = Some(alert);
                }
            }
        }
    }

    Ok(MirrorInspectionOutcome {
        errors,
        skip_urls,
        force_base_urls,
        mirror_anomalies,
        pending_sync_alert,
        early_abort: None,
    })
}

#[allow(clippy::too_many_arguments)]
fn prepare_backup_payloads(
    state: &AppState,
    session: &crate::session::SessionToken,
    pw: Option<&str>,
    master_seed: &[u8; 32],
    custom_standards: HashMap<String, String>,
    authorized_targets: &[AuthorizedBackupTarget],
    backup_sync_state: &crate::state::StoredBackupSyncState,
    inspection: &MirrorInspectionOutcome,
    preflight_now_secs: u64,
    max_base_bytes: usize,
    max_delta_bytes: usize,
) -> Result<PreparedBackupPayloads, FrontendError> {
    state.with_session_required(
        session,
        "Active wallet session changed before creating backup payload",
        |service| {
            // Prune expired outgoing transfer bundles BEFORE pinning the backup seal hash (non-fatal)
            if let Ok(mut outgoing) = crate::state::load_outgoing_bundles(service, pw) {
                if crate::state::prune_expired_outgoing_bundles(service, &mut outgoing) {
                    let mut batch = crate::state::ProfileBatchCommit::new();
                    batch.outgoing_bundles(outgoing);
                    if let Err(err) = batch.commit(state, service, pw) {
                        log::warn!(
                            "Non-fatal failure pruning expired outgoing bundles before backup: {}",
                            err
                        );
                    }
                }
            }
            // Pin current seal hash BEFORE creating/uploading backup payloads (M1 crash safety)
            super::local_io::pin_current_seal_for_backup(service, pw)?;
            let current_seal = service.get_current_seal().map_err(FrontendError::from)?;
            let (local_epoch, local_tx_nonce, local_seal_hash, pending_seal_hash) =
                match current_seal {
                    Some(seal) => {
                        let hash_opt = seal.compute_hash().ok();
                        let hash_str = hash_opt.clone().unwrap_or_default();
                        (
                            seal.payload.epoch,
                            seal.payload.tx_nonce,
                            hash_str,
                            hash_opt,
                        )
                    }
                    None => (0, 0, String::new(), None),
                };

            // Only build a differential delta when at least one mirror is eligible (seal gap < 192,
            // matching epoch, matching base/delta ETags, within TTL half-life); otherwise force Base.
            let any_mirror_eligible_for_delta = authorized_targets
                .iter()
                .filter(|t| !inspection.skip_urls.contains(&t.norm_write_url))
                .any(|target| {
                    target_eligible_for_delta_without_size(
                        target,
                        backup_sync_state,
                        local_epoch,
                        local_tx_nonce,
                        preflight_now_secs,
                        &inspection.force_base_urls,
                    )
                });

            let delta_attempt = if any_mirror_eligible_for_delta {
                if let (Some(prev_manifest), Some(prev_sha256)) = (
                    backup_sync_state.base_manifest_bytes.as_deref(),
                    backup_sync_state.base_manifest_sha256.as_deref(),
                ) {
                    match service.create_differential_backup(
                        Some(prev_manifest),
                        BackupProtection::MnemonicOnly,
                        pw,
                    ) {
                        Ok(diff) => {
                            let put_blobs_hex = encode_blobs_hex(diff.put_blobs);
                            let delta_container = BackupDeltaContainer {
                                container_format: BACKUP_DELTA_FORMAT_V1.to_string(),
                                created_at: Utc::now().to_rfc3339(),
                                base_manifest_sha256: prev_sha256.to_string(),
                                manifest_hex: human_money_core::hex::encode(
                                    &diff.encrypted_manifest_bytes,
                                ),
                                put_blobs_hex,
                                delete_blobs: diff.delete_blobs,
                                custom_standards: custom_standards.clone(),
                            };
                            serde_json::to_vec(&delta_container).ok().and_then(|bytes| {
                                humoco_market::seal_backup_slot_bytes(
                                    &bytes,
                                    max_delta_bytes,
                                    master_seed,
                                    "backup_delta",
                                )
                                .ok()
                            })
                        }
                        Err(e) => return Err(FrontendError::from(e)),
                    }
                } else {
                    None
                }
            } else {
                None
            };

            // Determine if any mirror needs a fresh Base (or if Delta grew too large)
            let any_mirror_needs_base = authorized_targets
                .iter()
                .filter(|t| !inspection.skip_urls.contains(&t.norm_write_url))
                .any(|target| {
                    !delta_attempt.as_ref().is_some_and(|d| {
                        target_can_use_delta(
                            target,
                            backup_sync_state,
                            local_epoch,
                            local_tx_nonce,
                            d.len(),
                            preflight_now_secs,
                            &inspection.force_base_urls,
                        )
                    })
                });

            let (base_manifest_bytes, base_manifest_sha256, base_padded_bytes) =
                if any_mirror_needs_base {
                    let diff = service
                        .create_differential_backup(None, BackupProtection::MnemonicOnly, pw)
                        .map_err(FrontendError::from)?;
                    let blobs_hex = encode_blobs_hex(diff.put_blobs);
                    let container = PortableBackupContainer {
                        container_format: BACKUP_CONTAINER_FORMAT_V1.to_string(),
                        created_at: Utc::now().to_rfc3339(),
                        manifest_hex: human_money_core::hex::encode(&diff.encrypted_manifest_bytes),
                        blobs_hex,
                        custom_standards,
                    };
                    let container_bytes = serde_json::to_vec(&container).map_err(|e| {
                        FrontendError::from(format!("Failed to serialize backup container: {}", e))
                    })?;
                    let padded = humoco_market::seal_backup_slot_bytes(
                        &container_bytes,
                        max_base_bytes,
                        master_seed,
                        "backup",
                    )
                    .map_err(map_backup_slot_pack_error)?;
                    let sha = sha256_hex(&diff.encrypted_manifest_bytes);
                    (Some(diff.encrypted_manifest_bytes), Some(sha), Some(padded))
                } else {
                    (None, None, None)
                };

            Ok(PreparedBackupPayloads {
                base_manifest_bytes,
                base_manifest_sha256,
                base_padded_bytes,
                delta_padded_opt: delta_attempt,
                local_epoch,
                local_tx_nonce,
                local_seal_hash,
                pending_seal_hash,
            })
        },
    )
}

#[allow(clippy::too_many_arguments)]
async fn upload_backup_to_target(
    state: &AppState,
    client: &reqwest::Client,
    target: AuthorizedBackupTarget,
    prep: &BackupSyncReady,
    payloads: &PreparedBackupPayloads,
    inspection: &MirrorInspectionOutcome,
    probe_lock_pubs: &HashMap<String, String>,
    backup_sync_state: &mut crate::state::StoredBackupSyncState,
    stats: &mut BackupUploadStats,
) {
    if inspection.skip_urls.contains(&target.norm_write_url) {
        return;
    }
    if state.is_origin_cooling_down(&target.desc.write_url, std::time::Instant::now()) {
        stats.errored_urls.insert(target.norm_write_url.clone());
        stats.errors.push(format!(
            "Upload to {} deferred: server origin cooling down after HTTP 429",
            target.desc.write_url
        ));
        return;
    }
    let upload_now_secs = crate::sync_client::current_unix_timestamp();
    let can_use_delta = payloads.delta_padded_opt.as_ref().is_some_and(|d| {
        target_can_use_delta(
            &target,
            backup_sync_state,
            payloads.local_epoch,
            payloads.local_tx_nonce,
            d.len(),
            upload_now_secs,
            &inspection.force_base_urls,
        )
    }) && (payloads.base_padded_bytes.is_none()
        || payloads
            .base_padded_bytes
            .as_ref()
            .is_some_and(|b| b.len() > target.effective_base_max_bytes));

    let (upload_channel, upload_bytes, is_delta_upload, if_match_val, if_companion_match, ch_limit) =
        if can_use_delta {
            (
                "backup_delta",
                payloads.delta_padded_opt.as_ref().expect("checked above"),
                true,
                target.remote_delta_etag.as_deref().unwrap_or("none"),
                target.remote_base_etag.as_deref(),
                target.effective_delta_max_bytes,
            )
        } else if let Some(ref base_bytes) = payloads.base_padded_bytes {
            (
                "backup",
                base_bytes,
                false,
                target.remote_base_etag.as_deref().unwrap_or("none"),
                Some(target.remote_delta_etag.as_deref().unwrap_or("none")),
                target.effective_base_max_bytes,
            )
        } else {
            return;
        };

    if state.is_origin_channel_write_unauthorized(
        &target.desc.write_url,
        upload_channel,
        std::time::Instant::now(),
    ) {
        stats.errored_urls.insert(target.norm_write_url.clone());
        stats.errors.push(format!(
            "Upload to {} deferred: {} channel unauthorized (HTTP 403)",
            target.desc.write_url, upload_channel
        ));
        return;
    }

    if upload_bytes.len() > ch_limit {
        stats.errored_urls.insert(target.norm_write_url.clone());
        stats.errors.push(format!(
            "Upload to {} skipped: {} size {} exceeds channel limit {}",
            target.desc.write_url,
            upload_channel,
            upload_bytes.len(),
            ch_limit
        ));
        return;
    }

    let signer = DropChannelSigner::new(&prep.master_seed, &prep.my_ed_sk, &target.desc);
    let nonce = crate::sync_client::generate_sync_nonce();
    let signed_res =
        signer.sign_request("PUT", upload_channel, upload_now_secs, &nonce, upload_bytes);

    match signed_res {
        Ok(signed) => {
            match crate::sync_client::put_slot_with_companion(
                client,
                &target.desc.write_url,
                &signed,
                upload_channel,
                upload_bytes,
                Some(if_match_val),
                if_companion_match,
            )
            .await
            {
                Ok(crate::sync_client::PutSlotOutcome::Saved {
                    etag,
                    slot_ack,
                    companion_cleared,
                }) => {
                    state.update_sync_quota_exceeded(&target.desc.write_url, upload_channel, false);
                    state.clear_write_unauthorized_channel(&target.desc.write_url, upload_channel);
                    stats.uploaded_to += 1;
                    stats.last_uploaded_bytes = stats.last_uploaded_bytes.max(upload_bytes.len());
                    stats.state_dirty = true;
                    let normalized_etag = etag
                        .map(|e| e.trim().trim_matches('"').to_string())
                        .filter(|s| !s.is_empty());
                    let verified_ack = slot_ack.filter(|ack| {
                        let (Some(expected_lp), Some(e)) = (
                            probe_lock_pubs.get(&target.norm_write_url),
                            normalized_etag.as_deref(),
                        ) else {
                            return false;
                        };
                        ack.verify(expected_lp, &target.cap_pubkey, upload_channel, e)
                    });
                    let anomaly = inspection
                        .mirror_anomalies
                        .get(&target.norm_write_url)
                        .cloned();
                    if is_delta_upload {
                        if let Some(m) = backup_sync_state
                            .mirrors_by_write_url
                            .get_mut(&target.norm_write_url)
                        {
                            m.delta_active = true;
                            m.delta_slot_etag = normalized_etag;
                            m.last_synced_epoch = payloads.local_epoch;
                            m.last_synced_tx_nonce = payloads.local_tx_nonce;
                            m.last_synced_seal_hash = payloads.local_seal_hash.clone();
                            if let Some(ack) = verified_ack {
                                m.last_slot_ack = Some(ack);
                            }
                            m.last_known_ttl_days = target.ttl_days.map(u64::from);
                            if anomaly.is_some() {
                                m.anomaly = anomaly;
                            }
                        }
                    } else {
                        stats.base_uploaded_any = true;
                        let delta_cleared = companion_cleared || target.remote_delta_etag.is_none();
                        if let Some(ref new_sha) = payloads.base_manifest_sha256 {
                            backup_sync_state.mirrors_by_write_url.insert(
                                target.norm_write_url.clone(),
                                crate::state::BackupMirrorState {
                                    base_manifest_sha256: new_sha.clone(),
                                    base_slot_etag: normalized_etag,
                                    delta_slot_etag: if delta_cleared {
                                        None
                                    } else {
                                        target.remote_delta_etag.clone()
                                    },
                                    base_uploaded_at: upload_now_secs,
                                    base_padded_bytes: upload_bytes.len(),
                                    delta_active: !delta_cleared,
                                    last_synced_epoch: payloads.local_epoch,
                                    last_synced_tx_nonce: payloads.local_tx_nonce,
                                    last_synced_seal_hash: payloads.local_seal_hash.clone(),
                                    last_slot_ack: verified_ack,
                                    last_known_ttl_days: target.ttl_days.map(u64::from),
                                    anomaly,
                                },
                            );
                        }
                    }
                }
                Ok(crate::sync_client::PutSlotOutcome::PreconditionFailed { .. }) => {
                    stats.errored_urls.insert(target.norm_write_url.clone());
                    stats.errors.push(format!(
                        "Upload skipped for {}: remote backup changed concurrently (HTTP 412)",
                        target.desc.write_url
                    ));
                }
                Err(e) => {
                    stats.errored_urls.insert(target.norm_write_url.clone());
                    state.record_origin_cooldown_for_channel_error(
                        &target.desc.write_url,
                        upload_channel,
                        &e,
                    );
                    if let Some(secs) = e.retry_after_secs() {
                        stats.max_retry_after_secs = Some(
                            stats
                                .max_retry_after_secs
                                .map_or(secs, |prev| prev.max(secs)),
                        );
                    }
                    stats
                        .errors
                        .push(format!("Upload to {} failed: {}", target.desc.write_url, e));
                }
            }
        }
        Err(e) => {
            stats.errored_urls.insert(target.norm_write_url.clone());
            stats.errors.push(format!(
                "Signing failed for {}: {}",
                target.desc.write_url, e
            ));
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn commit_post_upload_backup_state(
    state: &AppState,
    session: &crate::session::SessionToken,
    pw: Option<&str>,
    payloads: PreparedBackupPayloads,
    inspection: &MirrorInspectionOutcome,
    backup_sync_state: &mut crate::state::StoredBackupSyncState,
    stats: &BackupUploadStats,
) -> Result<Option<String>, FrontendError> {
    let mut state_dirty = stats.state_dirty;
    if !inspection.mirror_anomalies.is_empty() {
        for (url, anomaly) in &inspection.mirror_anomalies {
            if let Some(m) = backup_sync_state.mirrors_by_write_url.get_mut(url) {
                m.anomaly = Some(anomaly.clone());
                state_dirty = true;
            }
        }
    }

    if state_dirty {
        if stats.base_uploaded_any {
            if let (Some(new_bytes), Some(new_sha)) =
                (payloads.base_manifest_bytes, payloads.base_manifest_sha256)
            {
                backup_sync_state.base_manifest_bytes = Some(new_bytes);
                backup_sync_state.base_manifest_sha256 = Some(new_sha);
                backup_sync_state.base_seal_epoch = Some(payloads.local_epoch);
                backup_sync_state.base_seal_tx_nonce = Some(payloads.local_tx_nonce);
            }
        }
        state.with_session_required(
            session,
            "Active wallet session changed before backup sync state could be saved",
            |service| {
                crate::state::save_store(
                    service,
                    crate::state::STORE_BACKUP_SYNC_STATE,
                    backup_sync_state,
                    pw,
                )
                .map_err(FrontendError::from)
            },
        )?;
    }

    if let Some(alert) = inspection.pending_sync_alert.clone() {
        let _ = state.mutate_internal_lifecycle_for_session(session, pw, |lc| {
            crate::services::seal_sync::record_wallet_sync_alert_preserving_higher(lc, alert)
        });
    }

    if stats.uploaded_to == 0 {
        return Ok(None);
    }

    let ts = Utc::now().to_rfc3339();
    let ts_clone = ts.clone();
    let all_mirrors_succeeded = stats.errors.is_empty();
    let _ = state.with_session(session, |service| {
        let current_seal_hash = service
            .get_current_seal()
            .ok()
            .flatten()
            .and_then(|seal| seal.compute_hash().ok());
        let seal_unchanged =
            payloads.pending_seal_hash.is_some() && current_seal_hash == payloads.pending_seal_hash;
        let clear_dirty = all_mirrors_succeeded && seal_unchanged;
        let mut lc = state
            .get_or_load_internal_lifecycle(service, pw)
            .map_err(FrontendError::from)?;
        lc.last_sync_backup_at = Some(ts_clone);
        if clear_dirty {
            lc.backup_dirty = false;
            lc.critical_backup_pending = false;
        }
        state
            .save_internal_lifecycle(service, lc, pw)
            .map_err(FrontendError::from)?;
        if clear_dirty {
            if let Some(ref seal_hash) = payloads.pending_seal_hash {
                if let Err(err) = service.acknowledge_seal_sync(seal_hash, pw) {
                    log::warn!("Post-sync seal acknowledgement deferred: {}", err);
                }
            }
        }
        Ok(())
    });
    Ok(Some(ts))
}

async fn retire_unpinned_starter_syncs(
    state: &AppState,
    session: &crate::session::SessionToken,
    pw: Option<&str>,
    starters_to_retire: Vec<crate::settings::StoredPublicSync>,
) {
    if starters_to_retire.is_empty() || !state.is_generation_current(session.generation) {
        return;
    }
    let id_ctx = match state.with_session(session, |service| {
        crate::services::common::SyncIdentityContext::from_service(service, pw)
    }) {
        Ok(Some(ctx)) => ctx,
        Ok(None) => return,
        Err(err) => {
            log::warn!("Starter sync retirement skipped: {}", err.message);
            return;
        }
    };

    let client = crate::sync_client::create_sync_http_client();
    for starter in starters_to_retire {
        if !state.is_generation_current(session.generation) {
            return;
        }
        let canonical_url = match humoco_market::canonicalize_write_url(&starter.write_url) {
            Ok(u) => u,
            Err(err) => {
                log::warn!(
                    "Starter sync retirement skipped invalid URL {}: {}",
                    starter.write_url,
                    err
                );
                continue;
            }
        };
        if !starter.access_pubkey.trim().is_empty() {
            match humoco_market::derive_public_drop_keypair(&id_ctx.master_seed, &starter.drop_pub)
            {
                Ok((r_sk, _, _)) => {
                    let now = crate::sync_client::current_unix_timestamp();
                    let nonce = crate::sync_client::generate_sync_nonce();
                    let signed = humoco_market::sign_delete_account_request(&r_sk, now, &nonce);
                    if let Err(err) =
                        crate::sync_client::delete_account(&client, &canonical_url, &signed).await
                    {
                        log::warn!(
                            "Best-effort starter sync DELETE ?account failed for {} (proceeding with local cleanup): {}",
                            canonical_url,
                            err
                        );
                    }
                }
                Err(err) => {
                    log::warn!(
                        "Failed to derive public drop keypair for starter retirement {}: {}",
                        canonical_url,
                        err
                    );
                }
            }
        }
        if let Err(err) =
            crate::services::sync_engine::channel_reader::finalize_public_sync_local_removal_for_session(
                state,
                session,
                &starter.write_url,
                &canonical_url,
                pw,
            )
            .await
        {
            log::warn!(
                "Local cleanup during starter sync retirement failed for {}: {}",
                canonical_url,
                err.message
            );
        }
    }
}

#[cfg(test)]
pub(crate) async fn sync_backup_with_standards_impl(
    password: Option<String>,
    is_wifi: Option<bool>,
    custom_standards: HashMap<String, String>,
    state: &AppState,
) -> Result<FrontendBackupSyncResult, FrontendError> {
    sync_backup_with_standards_and_app_impl(password, is_wifi, custom_standards, None, state).await
}

pub(crate) async fn sync_backup_with_standards_and_app_impl(
    password: Option<String>,
    is_wifi: Option<bool>,
    custom_standards: HashMap<String, String>,
    app: Option<&tauri::AppHandle>,
    state: &AppState,
) -> Result<FrontendBackupSyncResult, FrontendError> {
    let (session, resolved_pw) = state.authorize_and_begin_session_secret(
        crate::state::RequiredAccess::DailyPay,
        password.as_deref(),
    )?;
    let pw = resolved_pw.as_deref().map(String::as_str);

    // Scope `_backup_guard` strictly to the backup upload + commit phase so it is dropped
    // BEFORE `retire_unpinned_starter_syncs` acquires `backup_op_lock -> post_op_lock -> market_op_lock`
    // and `recovery_op_lock` (prevents self-deadlock & lock-order violations).
    let (result, starters_to_retire) = {
        let _backup_guard = state.backup_op_lock.lock().await;

        let prep = match load_backup_sync_prep(state, &session, pw, is_wifi)? {
            BackupSyncPrep::Disabled => {
                return Ok(FrontendBackupSyncResult {
                    uploaded_to: 0,
                    authorized_targets: 0,
                    padded_bytes: 0,
                    timestamp: None,
                    errors: Vec::new(),
                    retry_after_secs: None,
                    skipped_wifi_only: false,
                });
            }
            BackupSyncPrep::SkipWifi => {
                return Ok(FrontendBackupSyncResult {
                    uploaded_to: 0,
                    authorized_targets: 0,
                    padded_bytes: 0,
                    timestamp: None,
                    errors: Vec::new(),
                    retry_after_secs: None,
                    skipped_wifi_only: true,
                });
            }
            BackupSyncPrep::Ready(boxed) => *boxed,
        };

        // Gather active/deprecating backup sync targets via canonical helper (healthy before deprecating; own -> friend -> public).
        let own_desc_opt = crate::state::active_own_sync_descriptor(prep.own_admin_opt.as_ref());
        let own_sunset_at = crate::state::active_own_sync_sunset_at(prep.own_admin_opt.as_ref());
        let candidate_targets = crate::services::common::collect_backup_sync_targets_with_sunset(
            &prep.security_policy,
            own_desc_opt.as_ref(),
            own_sunset_at,
            None,
        );

        if candidate_targets.is_empty() {
            state.set_sync_backup_all_targets_unauthorized(false);
            return Ok(FrontendBackupSyncResult {
                uploaded_to: 0,
                authorized_targets: 0,
                padded_bytes: 0,
                timestamp: None,
                errors: Vec::new(),
                retry_after_secs: None,
                skipped_wifi_only: false,
            });
        }

        let classification = classify_backup_targets(
            &prep.security_policy,
            own_desc_opt.as_ref(),
            own_sunset_at,
            &candidate_targets,
        );

        // Probe which candidate drops authorize channel "backup"
        let probe_client = crate::sync_client::create_sync_probe_client();
        let (authorized_targets, probe_errors, probe_retry_after) =
            discover_authorized_backup_targets(
                state,
                &probe_client,
                candidate_targets,
                &classification.private_urls,
                &classification.unpinned_starter_urls,
                &prep.master_seed,
                &prep.my_ed_sk,
            )
            .await;

        let authorized_count = authorized_targets.len();
        if authorized_targets.is_empty() {
            state.set_sync_backup_all_targets_unauthorized(probe_errors.is_empty());
            state.set_last_sync_backup_error(
                probe_errors
                    .first()
                    .map(|e| normalize_sync_backup_error_code(e)),
            );
            return Ok(FrontendBackupSyncResult {
                uploaded_to: 0,
                authorized_targets: 0,
                padded_bytes: 0,
                timestamp: None,
                errors: probe_errors,
                retry_after_secs: probe_retry_after,
                skipped_wifi_only: false,
            });
        }
        state.set_sync_backup_all_targets_unauthorized(false);

        let preflight_now_secs = crate::sync_client::current_unix_timestamp();

        let mut preflight = load_preflight_backup_context(state, &session, pw)?;
        let client = crate::sync_client::create_sync_http_client();
        let mut inspection = inspect_remote_mirrors_for_anomalies(
            state,
            app,
            &session,
            pw,
            &client,
            &authorized_targets,
            &prep.master_seed,
            &preflight.backup_sync_state,
            preflight.preflight_epoch,
            preflight.preflight_tx_nonce,
            preflight_now_secs,
        )
        .await?;
        if let Some(early) = inspection.early_abort.take() {
            return Ok(early);
        }

        let mut initial_errors = probe_errors;
        initial_errors.extend(std::mem::take(&mut inspection.errors));

        let authorized_urls: std::collections::HashSet<String> = authorized_targets
            .iter()
            .map(|t| t.norm_write_url.clone())
            .collect();

        let (result, upload_errored_urls, check_epoch, check_tx_nonce) = if authorized_targets
            .iter()
            .all(|t| inspection.skip_urls.contains(&t.norm_write_url))
        {
            (
                FrontendBackupSyncResult {
                    uploaded_to: 0,
                    authorized_targets: authorized_count,
                    padded_bytes: 0,
                    timestamp: None,
                    errors: initial_errors,
                    retry_after_secs: probe_retry_after,
                    skipped_wifi_only: false,
                },
                std::collections::HashSet::new(),
                preflight.preflight_epoch,
                preflight.preflight_tx_nonce,
            )
        } else {
            let max_base_bytes = authorized_targets
                .iter()
                .filter(|t| !inspection.skip_urls.contains(&t.norm_write_url))
                .map(|t| t.effective_base_max_bytes)
                .max()
                .unwrap_or(humoco_market::DROP_BACKUP_MAX_BYTES);
            let max_delta_bytes = authorized_targets
                .iter()
                .filter(|t| !inspection.skip_urls.contains(&t.norm_write_url) && t.delta_authorized)
                .map(|t| t.effective_delta_max_bytes)
                .max()
                .unwrap_or(humoco_market::DROP_BACKUP_DELTA_MAX_BYTES);

            let payloads = match prepare_backup_payloads(
                state,
                &session,
                pw,
                &prep.master_seed,
                custom_standards,
                &authorized_targets,
                &preflight.backup_sync_state,
                &inspection,
                preflight_now_secs,
                max_base_bytes,
                max_delta_bytes,
            ) {
                Ok(p) => p,
                Err(e) => {
                    state.set_last_sync_backup_error(Some(e.code.clone()));
                    return Err(e);
                }
            };

            let mut stats = BackupUploadStats {
                uploaded_to: 0,
                last_uploaded_bytes: 0,
                base_uploaded_any: false,
                state_dirty: false,
                max_retry_after_secs: probe_retry_after,
                errors: initial_errors,
                errored_urls: std::collections::HashSet::new(),
            };

            for target in authorized_targets {
                upload_backup_to_target(
                    state,
                    &client,
                    target,
                    &prep,
                    &payloads,
                    &inspection,
                    &preflight.probe_lock_pubs,
                    &mut preflight.backup_sync_state,
                    &mut stats,
                )
                .await;
            }

            let local_epoch = payloads.local_epoch;
            let local_tx_nonce = payloads.local_tx_nonce;
            let timestamp_str = commit_post_upload_backup_state(
                state,
                &session,
                pw,
                payloads,
                &inspection,
                &mut preflight.backup_sync_state,
                &stats,
            )?;

            (
                FrontendBackupSyncResult {
                    uploaded_to: stats.uploaded_to,
                    authorized_targets: authorized_count,
                    padded_bytes: stats.last_uploaded_bytes,
                    timestamp: timestamp_str,
                    errors: stats.errors,
                    retry_after_secs: stats.max_retry_after_secs,
                    skipped_wifi_only: false,
                },
                stats.errored_urls,
                local_epoch,
                local_tx_nonce,
            )
        };

        let mut failed_urls = upload_errored_urls;
        failed_urls.extend(inspection.skip_urls.iter().cloned());
        failed_urls.extend(inspection.mirror_anomalies.keys().cloned());
        for private_url in &classification.private_urls {
            if !authorized_urls.contains(private_url) {
                failed_urls.insert(private_url.clone());
            }
        }

        let retire_starters = if !classification.unpinned_starters.is_empty()
            && inspection.mirror_anomalies.is_empty()
            && inspection.pending_sync_alert.is_none()
            && count_independent_active_private_mirrors(
                &classification.active_private_drop_pubs,
                &preflight.backup_sync_state.mirrors_by_write_url,
                &failed_urls,
                check_epoch,
                check_tx_nonce,
            ) >= 2
        {
            Some(classification.unpinned_starters)
        } else {
            None
        };

        (result, retire_starters)
    };

    if result.errors.is_empty() {
        state.set_last_sync_backup_error(None);
    } else {
        state.set_last_sync_backup_error(Some(normalize_sync_backup_error_code(&result.errors[0])));
    }

    if let Some(starters) = starters_to_retire {
        retire_unpinned_starter_syncs(state, &session, pw, starters).await;
    }

    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_can_use_delta_rolls_over_at_half_of_short_server_ttl() {
        let write_url = "https://starter.example.org/sync.php".to_string();
        let norm_write_url = normalize_sync_url(&write_url);
        let base_uploaded_at = 1_000_000u64;

        let mut backup_state = crate::state::StoredBackupSyncState {
            base_manifest_sha256: Some("aa".repeat(32)),
            base_seal_epoch: Some(1),
            base_seal_tx_nonce: Some(1),
            ..Default::default()
        };
        backup_state.mirrors_by_write_url.insert(
            norm_write_url.clone(),
            crate::state::BackupMirrorState {
                base_manifest_sha256: "aa".repeat(32),
                base_slot_etag: Some("etag1".to_string()),
                delta_slot_etag: None,
                base_uploaded_at,
                base_padded_bytes: 100_000,
                delta_active: false,
                last_synced_epoch: 1,
                last_synced_tx_nonce: 1,
                last_synced_seal_hash: "bb".repeat(32),
                last_slot_ack: None,
                last_known_ttl_days: Some(10),
                anomaly: None,
            },
        );

        let target = AuthorizedBackupTarget {
            desc: humoco_market::DropDescriptor {
                write_url,
                read_url: "https://starter.example.org/d".to_string(),
                slot_id: Some("cc".repeat(32)),
                drop_pub: "dd".repeat(32),
            },
            norm_write_url,
            cap_pubkey: "cc".repeat(32),
            remote_base_etag: Some("etag1".to_string()),
            remote_delta_etag: None,
            ttl_days: Some(10), // half TTL = 5 days (< 7 day BACKUP_BASE_TTL_SECS)
            effective_base_max_bytes: 1_000_000,
            effective_delta_max_bytes: 524_288,
            delta_authorized: true,
        };
        let empty_force = std::collections::HashSet::new();

        // At 4 days elapsed (< 5d), delta is allowed.
        assert!(target_can_use_delta(
            &target,
            &backup_state,
            1,
            10,
            10_000,
            base_uploaded_at + 4 * 86_400,
            &empty_force,
        ));
        // At exact 5 days elapsed (>= ttl_days / 2), full base rollover is forced.
        assert!(!target_can_use_delta(
            &target,
            &backup_state,
            1,
            10,
            10_000,
            base_uploaded_at + 5 * 86_400,
            &empty_force,
        ));
    }

    #[test]
    fn target_can_use_delta_enforces_delta_authorized_and_channel_limit_boundary() {
        let write_url = "https://starter.example.org/sync.php".to_string();
        let norm_write_url = normalize_sync_url(&write_url);
        let base_uploaded_at = 1_000_000u64;

        let mut backup_state = crate::state::StoredBackupSyncState {
            base_manifest_sha256: Some("aa".repeat(32)),
            base_seal_epoch: Some(1),
            base_seal_tx_nonce: Some(1),
            ..Default::default()
        };
        backup_state.mirrors_by_write_url.insert(
            norm_write_url.clone(),
            crate::state::BackupMirrorState {
                base_manifest_sha256: "aa".repeat(32),
                base_slot_etag: Some("etag1".to_string()),
                delta_slot_etag: None,
                base_uploaded_at,
                base_padded_bytes: 2_000_000,
                delta_active: false,
                last_synced_epoch: 1,
                last_synced_tx_nonce: 1,
                last_synced_seal_hash: "bb".repeat(32),
                last_slot_ack: None,
                last_known_ttl_days: Some(30),
                anomaly: None,
            },
        );

        let mut target = AuthorizedBackupTarget {
            desc: humoco_market::DropDescriptor {
                write_url,
                read_url: "https://starter.example.org/d".to_string(),
                slot_id: Some("cc".repeat(32)),
                drop_pub: "dd".repeat(32),
            },
            norm_write_url,
            cap_pubkey: "cc".repeat(32),
            remote_base_etag: Some("etag1".to_string()),
            remote_delta_etag: None,
            ttl_days: Some(30),
            effective_base_max_bytes: 2_000_000,
            effective_delta_max_bytes: 65_536,
            delta_authorized: true,
        };
        let empty_force = std::collections::HashSet::new();

        assert!(target_can_use_delta(
            &target,
            &backup_state,
            1,
            10,
            65_536,
            base_uploaded_at + 60,
            &empty_force,
        ));
        assert!(!target_can_use_delta(
            &target,
            &backup_state,
            1,
            10,
            65_537,
            base_uploaded_at + 60,
            &empty_force,
        ));

        target.delta_authorized = false;
        assert!(!target_can_use_delta(
            &target,
            &backup_state,
            1,
            10,
            65_536,
            base_uploaded_at + 60,
            &empty_force,
        ));
    }

    #[test]
    fn plan08_target_can_use_delta_enforces_seal_gap_and_epoch_boundaries() {
        let write_url = "https://starter.example.org/sync.php".to_string();
        let norm_write_url = normalize_sync_url(&write_url);
        let base_uploaded_at = 1_000_000u64;
        let base_nonce = 100u64;

        let mut backup_state = crate::state::StoredBackupSyncState {
            base_manifest_sha256: Some("aa".repeat(32)),
            base_seal_epoch: Some(2),
            base_seal_tx_nonce: Some(base_nonce),
            ..Default::default()
        };
        backup_state.mirrors_by_write_url.insert(
            norm_write_url.clone(),
            crate::state::BackupMirrorState {
                base_manifest_sha256: "aa".repeat(32),
                base_slot_etag: Some("etag1".to_string()),
                delta_slot_etag: None,
                base_uploaded_at,
                base_padded_bytes: 2_000_000,
                delta_active: false,
                last_synced_epoch: 2,
                last_synced_tx_nonce: base_nonce,
                last_synced_seal_hash: "bb".repeat(32),
                last_slot_ack: None,
                last_known_ttl_days: Some(30),
                anomaly: None,
            },
        );
        let target = AuthorizedBackupTarget {
            desc: humoco_market::DropDescriptor {
                write_url,
                read_url: "https://starter.example.org/d".to_string(),
                slot_id: Some("cc".repeat(32)),
                drop_pub: "dd".repeat(32),
            },
            norm_write_url,
            cap_pubkey: "cc".repeat(32),
            remote_base_etag: Some("etag1".to_string()),
            remote_delta_etag: None,
            ttl_days: Some(30),
            effective_base_max_bytes: 2_000_000,
            effective_delta_max_bytes: 524_288,
            delta_authorized: true,
        };
        let empty_force = std::collections::HashSet::new();

        // gap == 191 (< 192): allowed
        assert!(target_can_use_delta(
            &target,
            &backup_state,
            2,
            base_nonce + BACKUP_DELTA_MAX_SEAL_GAP - 1,
            65_536,
            base_uploaded_at + 60,
            &empty_force,
        ));
        // gap == 192 (== BACKUP_DELTA_MAX_SEAL_GAP): forces fresh base
        assert!(!target_can_use_delta(
            &target,
            &backup_state,
            2,
            base_nonce + BACKUP_DELTA_MAX_SEAL_GAP,
            65_536,
            base_uploaded_at + 60,
            &empty_force,
        ));
        // Epoch change: forces fresh base
        assert!(!target_can_use_delta(
            &target,
            &backup_state,
            3,
            base_nonce + 1,
            65_536,
            base_uploaded_at + 60,
            &empty_force,
        ));
        // Missing base_seal_epoch / base_seal_tx_nonce (legacy pre-fix state): forces fresh base
        backup_state.base_seal_epoch = None;
        assert!(!target_can_use_delta(
            &target,
            &backup_state,
            2,
            base_nonce + 1,
            65_536,
            base_uploaded_at + 60,
            &empty_force,
        ));
        backup_state.base_seal_epoch = Some(2);
        backup_state.base_seal_tx_nonce = None;
        assert!(!target_can_use_delta(
            &target,
            &backup_state,
            2,
            base_nonce + 1,
            65_536,
            base_uploaded_at + 60,
            &empty_force,
        ));
    }

    #[test]
    fn load_backup_sync_prep_rejects_locked_wallet_fail_closed() {
        struct CleanDir(std::path::PathBuf);
        impl Drop for CleanDir {
            fn drop(&mut self) {
                if let Err(err) = std::fs::remove_dir_all(&self.0) {
                    eprintln!("test temp cleanup skipped: {err}");
                }
            }
        }
        let dir = CleanDir(crate::test_support::temp_test_dir("sync_prep_lock"));
        let pw = "TestSyncLock123!";
        let svc = crate::test_support::setup_test_app(
            &dir.0,
            "LockSyncUser",
            crate::test_support::ALICE_PHRASE,
            pw,
        );
        let policy = crate::settings::SecurityPolicy {
            sync_backup_enabled: true,
            ..Default::default()
        };
        let state = AppState::new(svc);
        let session = {
            let mut s = state.lock_service().unwrap();
            state.initialize_profile_session(&mut s, pw).unwrap();
            state
                .save_security_policy(&mut s, policy, Some(pw))
                .unwrap();
            s.persist_seal_lock_reason(
                human_money_core::models::seal::SealLockReason::ForkDetected,
                Some(pw),
            )
            .unwrap();
            state.session_token_for_service(&s).unwrap()
        };
        let res = load_backup_sync_prep(&state, &session, Some(pw), None);
        assert!(
            matches!(
                res,
                Err(ref err) if err.message.to_lowercase().contains("locked")
            ),
            "#13d: locked wallet must fail closed with locked-wallet error in load_backup_sync_prep before HTTP backup probe/upload, got err={:?}",
            res.err()
        );
    }

    #[test]
    fn paket_b_count_independent_active_private_mirrors_requires_exact_epoch_and_nonce() {
        let mut active = HashMap::new();
        active.insert("https://a.example/sync.php".to_string(), "aa".repeat(32));
        active.insert("https://b.example/sync.php".to_string(), "bb".repeat(32));
        active.insert("https://c.example/sync.php".to_string(), "cc".repeat(32));

        let make_mirror =
            |epoch: u32, tx_nonce: u64, anomaly: Option<crate::settings::WalletSyncAlert>| {
                crate::state::BackupMirrorState {
                    base_manifest_sha256: "deadbeef".into(),
                    base_slot_etag: None,
                    delta_slot_etag: None,
                    base_uploaded_at: 1_760_000_000,
                    base_padded_bytes: 65_536,
                    delta_active: false,
                    last_synced_epoch: epoch,
                    last_synced_tx_nonce: tx_nonce,
                    last_synced_seal_hash: "00".repeat(32),
                    last_slot_ack: None,
                    last_known_ttl_days: None,
                    anomaly,
                }
            };

        let mut mirrors = std::collections::BTreeMap::new();
        mirrors.insert(
            "https://a.example/sync.php".to_string(),
            make_mirror(2, 5, None),
        );
        // Stale tx_nonce with matching epoch MUST NOT count
        mirrors.insert(
            "https://b.example/sync.php".to_string(),
            make_mirror(2, 4, None),
        );
        // Stale epoch with matching tx_nonce MUST NOT count
        mirrors.insert(
            "https://c.example/sync.php".to_string(),
            make_mirror(1, 5, None),
        );

        assert_eq!(
            count_independent_active_private_mirrors(
                &active,
                &mirrors,
                &std::collections::HashSet::new(),
                2,
                5
            ),
            1
        );

        mirrors.insert(
            "https://b.example/sync.php".to_string(),
            make_mirror(2, 5, None),
        );
        assert_eq!(
            count_independent_active_private_mirrors(
                &active,
                &mirrors,
                &std::collections::HashSet::new(),
                2,
                5
            ),
            2
        );
    }

    #[test]
    fn classify_backup_targets_excludes_draining_private_mirrors() {
        let own_desc = humoco_market::DropDescriptor {
            write_url: "https://own.example/sync.php".to_string(),
            read_url: "https://own.example/d".to_string(),
            slot_id: None,
            drop_pub: "aa".repeat(32),
        };
        let policy = crate::settings::SecurityPolicy {
            market_selected_syncs: vec![crate::models::FrontendSyncDescriptor {
                write_url: "https://friend-draining.example/sync.php".to_string(),
                read_url: "https://friend-draining.example/d".to_string(),
                drop_pub: "bb".repeat(32),
                status: "deprecating".to_string(),
                sunset_at: Some(1_850_000_000),
                ..Default::default()
            }],
            public_syncs: vec![crate::settings::StoredPublicSync {
                write_url: "https://starter.example/sync.php".to_string(),
                read_url: "https://starter.example/d".to_string(),
                drop_pub: "cc".repeat(32),
                access_pubkey: "dd".repeat(32),
                enabled: true,
                is_starter_sync: true,
                authorized_channels: vec!["backup".to_string()],
                status: "active".to_string(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let starter_desc = humoco_market::DropDescriptor {
            write_url: "https://starter.example/sync.php".to_string(),
            read_url: "https://starter.example/d".to_string(),
            slot_id: Some("dd".repeat(32)),
            drop_pub: "cc".repeat(32),
        };
        let targets = [own_desc.clone(), starter_desc];
        let active_class = classify_backup_targets(&policy, Some(&own_desc), None, &targets);
        assert!(active_class
            .private_urls
            .contains("https://own.example/sync.php"));

        let draining_class =
            classify_backup_targets(&policy, Some(&own_desc), Some(1_850_000_000), &targets);
        assert!(draining_class.private_urls.is_empty());
        assert!(draining_class.active_private_drop_pubs.is_empty());
        assert!(draining_class
            .unpinned_starter_urls
            .contains("https://starter.example/sync.php"));
    }

    #[test]
    fn outgoing_bundles_and_control_entries_serialize_compact_under_512kib() {
        let mut outgoing = crate::models::StoredOutgoingBundles::default();
        let mut control_entries = Vec::new();
        for i in 0..30u8 {
            let bundle_bytes = (0..4096)
                .map(|j| ((j + i as usize) % 251) as u8)
                .collect::<Vec<_>>();
            outgoing.bundles.insert(
                format!("bundle-{}", i),
                crate::models::StoredOutgoingBundle {
                    bundle_id: format!("bundle-{}", i),
                    recipient_id: "bob:test".to_string(),
                    created_at: "2026-01-01T00:00:00Z".to_string(),
                    bundle_bytes,
                },
            );
            control_entries.push(humoco_market::PostBoxEntry {
                ephemeral_pk: [i; 32],
                msg_nonce: [i; 24],
                tag16: [i; 16],
                ciphertext: (0..humoco_market::POST_BOX_TIERS[0])
                    .map(|j| ((j + i as usize) % 251) as u8)
                    .collect(),
            });
        }
        let outgoing_json = serde_json::to_vec(&outgoing).expect("serialize outgoing");
        let control_json = serde_json::to_vec(&control_entries).expect("serialize control");
        let combined = outgoing_json.len() + control_json.len();
        assert!(
            combined < 512 * 1024,
            "30 outgoing bundles + 30 control entries must serialize < 512 KiB, got {} bytes",
            combined
        );
        let decoded_out: crate::models::StoredOutgoingBundles =
            serde_json::from_slice(&outgoing_json).expect("roundtrip outgoing");
        assert_eq!(decoded_out, outgoing);
        let decoded_ctrl: Vec<humoco_market::PostBoxEntry> =
            serde_json::from_slice(&control_json).expect("roundtrip control");
        assert_eq!(decoded_ctrl, control_entries);
    }

    #[test]
    fn compute_backup_status_dto_error_overrides_clean_sync_current() {
        let policy = crate::settings::SecurityPolicy {
            sync_backup_enabled: true,
            backup_sync_folder: None,
            ..Default::default()
        };
        let lifecycle = crate::settings::InternalLifecycleState {
            last_sync_backup_at: Some(Utc::now().to_rfc3339()),
            backup_dirty: false,
            ..Default::default()
        };
        let baseline =
            compute_backup_status_dto(&policy, &lifecycle, true, false, false, Some("h1"), None);
        assert_eq!(baseline.status, "ok");

        let errored = compute_backup_status_dto(
            &policy,
            &lifecycle,
            true,
            false,
            false,
            Some("h1"),
            Some("error.backup.payloadTooLarge"),
        );
        assert_eq!(errored.status, "error");
        assert_eq!(
            errored.last_sync_error_code.as_deref(),
            Some("error.backup.payloadTooLarge")
        );
    }

    #[test]
    fn seal_backup_slot_payload_too_large_maps_to_typed_error_code() {
        use rand::RngCore as _;
        let mut big_payload = vec![0u8; 80_000];
        rand::rngs::OsRng.fill_bytes(&mut big_payload);
        let seed = [0x42u8; 32];
        let err = humoco_market::seal_backup_slot_bytes(&big_payload, 65_536, &seed, "backup")
            .map_err(map_backup_slot_pack_error)
            .expect_err("incompressible 80 KiB backup must exceed 64 KiB cap");
        assert_eq!(err.code, "error.backup.payloadTooLarge");
        let other = map_backup_slot_pack_error(humoco_market::MarketError::Validation(
            "bad input".to_string(),
        ));
        assert_ne!(other.code, "error.backup.payloadTooLarge");
    }

    #[test]
    fn sync_backup_error_precedes_disconnected_local_and_rejects_pending_public_target() {
        let mut policy = crate::settings::SecurityPolicy {
            sync_backup_enabled: true,
            ..Default::default()
        };
        policy.public_syncs.push(crate::settings::StoredPublicSync {
            write_url: "https://pending.example/sync.php".to_string(),
            read_url: "https://pending.example/d".to_string(),
            drop_pub: "aa".repeat(32),
            access_pubkey: "bb".repeat(32),
            register_url: None,
            enabled: true,
            status: "pending_auth".to_string(),
            authorized_channels: vec![],
            is_starter_sync: false,
            registration_mode: None,
            backup_ttl_days: None,
            sunset_at: None,
            revocation_reason: None,
            replacement: None,
        });
        assert!(!has_authorized_sync_backup_target(&policy, false, false));

        policy.public_syncs[0].status = "active".to_string();
        policy.public_syncs[0].authorized_channels = vec!["backup".to_string()];
        assert!(has_authorized_sync_backup_target(&policy, false, false));

        policy.public_syncs[0].status = "unreachable".to_string();
        assert!(!has_authorized_sync_backup_target(&policy, false, false));

        policy.public_syncs[0].status = "active".to_string();
        policy.backup_sync_folder = Some("/nonexistent/unplugged-usb-folder".to_string());
        let lifecycle = crate::settings::InternalLifecycleState {
            backup_dirty: true,
            ..Default::default()
        };
        let dto = compute_backup_status_dto(
            &policy,
            &lifecycle,
            false,
            true,
            false,
            None,
            Some("error.backup.payloadTooLarge"),
        );
        assert_eq!(dto.status, "error");
        assert_eq!(
            dto.last_sync_error_code.as_deref(),
            Some("error.backup.payloadTooLarge")
        );
        assert_eq!(
            normalize_sync_backup_error_code("some unexpected prose"),
            "error.backup.syncFailed"
        );

        let whitespace_policy = crate::settings::SecurityPolicy {
            backup_sync_folder: Some("   ".to_string()),
            ..Default::default()
        };
        let ws_dto = compute_backup_status_dto(
            &whitespace_policy,
            &crate::settings::InternalLifecycleState::default(),
            false,
            false,
            false,
            None,
            None,
        );
        assert_eq!(ws_dto.backup_mode, "none");
        assert_eq!(ws_dto.status, "notConfigured");
    }

    #[test]
    fn is_sync_backup_effective_and_dto_drop_online_mode_when_auto_sync_disabled() {
        let mut policy = crate::settings::SecurityPolicy {
            auto_sync_enabled: true,
            sync_backup_enabled: true,
            ..Default::default()
        };
        policy.public_syncs.push(crate::settings::StoredPublicSync {
            write_url: "https://ok.example/sync.php".to_string(),
            read_url: "https://ok.example/d".to_string(),
            drop_pub: "aa".repeat(32),
            access_pubkey: "bb".repeat(32),
            register_url: None,
            enabled: true,
            status: "active".to_string(),
            authorized_channels: vec!["backup".to_string()],
            is_starter_sync: false,
            registration_mode: None,
            backup_ttl_days: None,
            sunset_at: None,
            revocation_reason: None,
            replacement: None,
        });
        let lifecycle = crate::settings::InternalLifecycleState {
            last_sync_backup_at: Some(chrono::Utc::now().to_rfc3339()),
            ..Default::default()
        };

        // Positive baseline: auto_sync_enabled && sync_backup_enabled -> onlinePostbox / ok
        assert!(is_sync_backup_effective(&policy, false, false));
        let dto_on =
            compute_backup_status_dto(&policy, &lifecycle, false, false, false, None, None);
        assert_eq!(dto_on.backup_mode, "onlinePostbox");
        assert_eq!(dto_on.status, "ok");

        // Disabling global auto_sync_enabled MUST deactivate effective online backup
        policy.auto_sync_enabled = false;
        assert!(!is_sync_backup_effective(&policy, false, false));
        let dto_off =
            compute_backup_status_dto(&policy, &lifecycle, false, false, false, None, None);
        assert_eq!(dto_off.backup_mode, "none");
        assert_eq!(dto_off.status, "notConfigured");
        assert!(dto_off.sync_backup_enabled);
        assert!(dto_off.has_authorized_sync_backup_target);

        // Local folder remains active as localFolder when auto_sync_enabled is false
        policy.backup_sync_folder = Some("/nonexistent/local-folder".to_string());
        let dto_local =
            compute_backup_status_dto(&policy, &lifecycle, false, false, false, None, None);
        assert_eq!(dto_local.backup_mode, "localFolder");
    }
}
