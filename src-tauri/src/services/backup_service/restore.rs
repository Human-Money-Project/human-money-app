use super::*;
use crate::{
    AppState,
    models::{
        FrontendBackupProbeDto, FrontendRestoreOutcomeDto, FrontendRestoreReconcileResultDto,
        MnemonicLanguage,
    },
    services::fs_helpers::{
        is_canonical_child_of, record_profile_metadata_in_dir,
        remove_profile_metadata_entry_in_dir, restore_custom_standards_to_dir,
    },
};
use human_money_core::{app_service::AppService, models::backup::EncryptedBackupManifest};

#[cfg(test)]
pub(crate) fn restore_backup_impl(
    source_path: &Path,
    credentials: BackupRestoreCredentials<'_>,
    new_password: &str,
    local_instance_id: String,
    service: &mut AppService,
) -> Result<
    (
        human_money_core::models::backup::RestoreOutcome,
        String,
        HashMap<String, String>,
    ),
    FrontendError,
> {
    restore_backup_with_takeover_impl(
        source_path,
        credentials,
        new_password,
        local_instance_id,
        None,
        service,
    )
}

pub(crate) fn restore_backup_with_takeover_impl(
    source_path: &Path,
    credentials: BackupRestoreCredentials<'_>,
    new_password: &str,
    local_instance_id: String,
    takeover_remote_epoch: Option<u32>,
    service: &mut AppService,
) -> Result<
    (
        human_money_core::models::backup::RestoreOutcome,
        String,
        HashMap<String, String>,
    ),
    FrontendError,
> {
    let resolved_path = resolve_backup_dir_for_restore(source_path, service, &credentials)?;
    let parts = read_backup_parts(&resolved_path)?;

    let outcome = match takeover_remote_epoch {
        Some(remote_epoch) => service.restore_backup_with_takeover(
            &parts.manifest_bytes,
            &parts.blobs,
            credentials,
            new_password,
            local_instance_id,
            Some(remote_epoch),
        ),
        None => service.restore_backup(
            &parts.manifest_bytes,
            &parts.blobs,
            credentials,
            new_password,
            local_instance_id,
        ),
    }
    .map_err(FrontendError::from)?;

    let profile_name = service
        .list_profiles()
        .ok()
        .and_then(|profiles| {
            profiles
                .into_iter()
                .find(|p| p.folder_name == outcome.folder_name)
                .map(|p| p.profile_name)
        })
        .unwrap_or_else(|| "Restored Profile".to_string());

    Ok((outcome, profile_name, parts.custom_standards))
}

pub(crate) fn probe_wallet_backup_impl(
    source_path: &str,
) -> Result<FrontendBackupProbeDto, FrontendError> {
    let path = Path::new(source_path);
    let path_meta = fs::symlink_metadata(path)
        .map_err(|_| FrontendError::from(format!("Backup path not found: {}", source_path)))?;
    let (source_kind, manifest_bytes, blob_count, custom_standard_count) = if path_meta
        .file_type()
        .is_file()
    {
        let bytes = read_regular_file_bounded(path, MAX_DROPPED_BACKUP_BYTES)?;
        let container = parse_portable_backup_container(&bytes)?;
        let manifest_bytes = human_money_core::hex::decode(&container.manifest_hex)
            .map_err(|e| FrontendError::from(format!("Invalid manifest hex encoding: {}", e)))?;
        (
            "file",
            manifest_bytes,
            container.blobs_hex.len(),
            container.custom_standards.len(),
        )
    } else if path_meta.file_type().is_dir() {
        let direct_manifest = path.join("manifest.enc");
        let probed_dir = if fs::symlink_metadata(&direct_manifest)
            .is_ok_and(|m| !m.file_type().is_symlink() && m.file_type().is_file())
        {
            path.to_path_buf()
        } else {
            let mut candidates = list_backup_subdir_candidates(path);
            if candidates.is_empty() {
                return Err(FrontendError::from(format!(
                    "Directory does not contain a valid backup: manifest.enc missing at {}",
                    direct_manifest.display()
                )));
            }
            candidates.remove(0)
        };
        let manifest_path = probed_dir.join("manifest.enc");
        let manifest_bytes = read_regular_file_bounded(&manifest_path, MAX_DROPPED_BACKUP_BYTES)?;
        let blob_count = fs::read_dir(probed_dir.join("blobs"))
            .map(|d| d.flatten().filter(|e| e.path().is_file()).count())
            .unwrap_or(0);
        let custom_standard_count = fs::read_dir(probed_dir.join("standards"))
            .map(|d| d.flatten().filter(|e| e.path().is_file()).count())
            .unwrap_or(0);
        ("folder", manifest_bytes, blob_count, custom_standard_count)
    } else {
        return Err(FrontendError::from(format!(
            "Backup path is not a regular file or directory: {}",
            source_path
        )));
    };

    let manifest: EncryptedBackupManifest = serde_json::from_slice(&manifest_bytes)
        .map_err(|e| FrontendError::from(format!("Invalid encrypted backup manifest: {}", e)))?;
    let supports_password = manifest.protection_mode == "backup_password";

    Ok(FrontendBackupProbeDto {
        source_kind: source_kind.to_string(),
        protection_mode: manifest.protection_mode,
        supports_password_restore: supports_password,
        supports_mnemonic_restore: true,
        blob_count,
        custom_standard_count,
    })
}

pub(super) fn replace_local_profile_with_restored(
    service: &mut AppService,
    wallet_data_dir: &Path,
    old_folder: &str,
) -> Result<String, FrontendError> {
    let final_name = service
        .replace_profile_with_active(old_folder)
        .map_err(FrontendError::from)?;
    if let Err(e) = remove_profile_metadata_entry_in_dir(wallet_data_dir, old_folder) {
        log::warn!(
            "Failed to remove replaced profile metadata entry '{}': {}",
            old_folder,
            e
        );
    }
    Ok(final_name)
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn finalize_restored_wallet_and_reconcile_l2(
    source_path: &Path,
    credentials: BackupRestoreCredentials<'_>,
    new_password: &str,
    local_instance_id: String,
    replace_folder_name: Option<&str>,
    wallet_data_dir: &Path,
    standards_dir: &Path,
    tmp_restore_dir: &Path,
    state: &AppState,
    app_opt: Option<&tauri::AppHandle>,
    resolved_sync_targets: Option<&[crate::models::ResolvedSyncTargetDto]>,
) -> Result<(FrontendRestoreOutcomeDto, crate::session::SessionToken), FrontendError> {
    finalize_restored_wallet_and_reconcile_l2_with_takeover(
        source_path,
        credentials,
        new_password,
        local_instance_id,
        replace_folder_name,
        wallet_data_dir,
        standards_dir,
        tmp_restore_dir,
        state,
        app_opt,
        resolved_sync_targets,
        None,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn finalize_restored_wallet_and_reconcile_l2_with_takeover(
    source_path: &Path,
    credentials: BackupRestoreCredentials<'_>,
    new_password: &str,
    local_instance_id: String,
    replace_folder_name: Option<&str>,
    wallet_data_dir: &Path,
    standards_dir: &Path,
    tmp_restore_dir: &Path,
    state: &AppState,
    app_opt: Option<&tauri::AppHandle>,
    resolved_sync_targets: Option<&[crate::models::ResolvedSyncTargetDto]>,
    takeover_remote_epoch: Option<u32>,
) -> Result<(FrontendRestoreOutcomeDto, crate::session::SessionToken), FrontendError> {
    let mut replace_lock = replace_folder_name
        .map(|old_folder| state.acquire_profile_lock(old_folder))
        .transpose()?;

    let (restored_session, outcome, mut profile_name, custom_standards) = {
        let mut service = state.lock_service()?;
        let (outcome, profile_name, custom_standards) = restore_backup_with_takeover_impl(
            source_path,
            credentials,
            new_password,
            local_instance_id,
            takeover_remote_epoch,
            &mut service,
        )?;
        let setup_res = (|| -> Result<_, FrontendError> {
            let pending_lock = if replace_folder_name == Some(outcome.folder_name.as_str()) {
                replace_lock
                    .take()
                    .unwrap_or_else(|| crate::state::PendingProfileLock::None)
            } else {
                state.acquire_profile_lock(&outcome.folder_name)?
            };

            let restored_identity = service
                .with_wallet_and_identity(|_, id| id.clone())
                .map_err(FrontendError::from)?;

            let resolved_name = if let Some(old_folder) = replace_folder_name {
                let name =
                    replace_local_profile_with_restored(&mut service, wallet_data_dir, old_folder)?;
                if let Some(app) = app_opt {
                    if let Ok(config_dir) = app.path().app_config_dir() {
                        let backend = crate::biometric::SystemBiometricBackend::new(app_opt);
                        crate::pin_keystore::wipe_daily_auth_for_profile(
                            &backend,
                            &config_dir,
                            old_folder,
                            Some(state),
                        );
                        crate::pin_keystore::wipe_daily_auth_for_profile(
                            &backend,
                            &config_dir,
                            &outcome.folder_name,
                            Some(state),
                        );
                    }
                }
                if old_folder != outcome.folder_name {
                    state.release_profile_lock_if_matching(old_folder);
                }
                name
            } else {
                profile_name
            };

            if let Err(e) = record_profile_metadata_in_dir(
                wallet_data_dir,
                &outcome.folder_name,
                Some(restored_identity.user_id.clone()),
            ) {
                log::warn!("Failed to update profile metadata: {}", e);
            }

            state
                .initialize_profile_session(&mut service, new_password)
                .map_err(FrontendError::from)?;

            // Fail-closed SST-V4 offline-spend lock (§5): persist pending_restore_l2_reconciliation
            // BEFORE dropping `service` so no spend can slip through during `.await` or after a crash.
            let has_active_anchored = !outcome.voucher_ids_to_check.is_empty()
                || service
                    .with_wallet(|w| {
                        w.voucher_store.vouchers.values().any(|inst| {
                            crate::services::l2_anchor_service::is_reconcilable_voucher_status(
                                &inst.status,
                            ) && inst.voucher.layer2_anchor.is_some()
                        })
                    })
                    .unwrap_or(true);
            let committed_epoch = service
                .get_current_seal()
                .ok()
                .flatten()
                .map(|s| s.payload.epoch);
            if has_active_anchored || takeover_remote_epoch.is_some() {
                state
                    .mutate_internal_lifecycle(&mut service, Some(new_password), |lc| {
                        if has_active_anchored {
                            lc.pending_restore_l2_reconciliation = true;
                        }
                        if takeover_remote_epoch.is_some() {
                            lc.takeover_confirmed_epoch = committed_epoch;
                            lc.wallet_sync_alert = None;
                        }
                    })
                    .map_err(FrontendError::from)?;
            }

            let restored_session = state.session_token_for_service(&service)?;

            Ok((
                restored_session,
                outcome,
                resolved_name,
                custom_standards,
                pending_lock,
            ))
        })();
        match setup_res {
            Ok((restored_session, outcome, resolved_name, custom_standards, pending_lock)) => {
                state.commit_profile_lock(pending_lock);
                drop(service);
                (restored_session, outcome, resolved_name, custom_standards)
            }
            Err(err) => {
                state.rollback_failed_session(&mut service);
                return Err(err);
            }
        }
    };

    if profile_name.is_empty() {
        profile_name = "Restored Profile".to_string();
    }

    let restored_standards_count =
        restore_custom_standards_to_dir(standards_dir, &custom_standards)?;

    if let Some(targets) = resolved_sync_targets.filter(|t| !t.is_empty()) {
        apply_verified_resolved_sync_targets_before_reconcile(
            state,
            &restored_session,
            new_password,
            targets,
        )
        .await;
    }

    let filter_ids = (!outcome.voucher_ids_to_check.is_empty())
        .then_some(outcome.voucher_ids_to_check.as_slice());
    let summary = crate::services::l2_anchor_service::reconcile_vouchers_via_static_locks(
        state,
        &restored_session,
        filter_ids,
        Some(new_password),
    )
    .await?;

    let mut active_voucher_queries_count = summary.active_anchored_count;
    let reconciled_spent_count =
        summary.reconciled_spent_count + outcome.locally_reconciled_spent_count;
    let mut l2_reconciliation_status = summary.status;

    // Mandatory SST-V4 offline-spend lock (§5): only clear after reconciliation resolves ALL
    // reconcilable anchored vouchers, including pre-existing PendingReconciliation { has_l2_anchor: true }.
    if active_voucher_queries_count == 0 || summary.all_resolved {
        let pending_anchored_count = state.with_session_required(
            &restored_session,
            "Restored wallet session changed before saving L2 reconciliation state",
            |service| {
                let mut lc = state
                    .get_or_load_internal_lifecycle(service, Some(new_password))
                    .map_err(FrontendError::from)?;
                let pending_count =
                    crate::services::l2_anchor_service::count_pending_anchored_reconciliation_vouchers(
                        service,
                    );
                if pending_count > 0 {
                    if !lc.pending_restore_l2_reconciliation {
                        lc.pending_restore_l2_reconciliation = true;
                        state
                            .save_internal_lifecycle(service, lc, Some(new_password))
                            .map_err(FrontendError::from)?;
                    }
                    Ok(pending_count)
                } else {
                    if lc.pending_restore_l2_reconciliation {
                        lc.pending_restore_l2_reconciliation = false;
                        state
                            .save_internal_lifecycle(service, lc, Some(new_password))
                            .map_err(FrontendError::from)?;
                    }
                    Ok(0)
                }
            },
        )?;
        if pending_anchored_count > 0 {
            l2_reconciliation_status = "partial".to_string();
            active_voucher_queries_count = active_voucher_queries_count.max(pending_anchored_count);
        }
    }

    // Clean up temporary staged file ONLY if source_path is strictly a canonical non-symlink child of tmp_restore_dir.
    if is_canonical_child_of(source_path, tmp_restore_dir) && source_path.is_file() {
        let _ = fs::remove_file(source_path);
    }

    if let Some(app) = app_opt {
        crate::services::common::spawn_pending_l2_reconciliation(
            app,
            restored_session.clone(),
            new_password,
        );
    }

    if takeover_remote_epoch.is_some() && state.is_generation_current(restored_session.generation) {
        let _ = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            crate::services::seal_sync::poll_and_sync_seal_impl(
                state,
                app_opt,
                Some(new_password.to_string()),
                true,
            ),
        )
        .await;
    }

    state.wake_sync_coordinator(crate::state::SyncWakeRequest {
        seal: true,
        seal_net_immediate: true,
        ..Default::default()
    });

    Ok((
        FrontendRestoreOutcomeDto {
            folder_name: outcome.folder_name,
            profile_name,
            active_voucher_queries_count,
            restored_active_vouchers_count: summary.total_active_vouchers_count,
            restored_pending_confirmation_count: summary.pending_confirmation_count,
            reconciled_spent_count,
            restored_standards_count,
            l2_reconciliation_status,
        },
        restored_session,
    ))
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn restore_wallet_backup_impl(
    source_path: &str,
    credential_mode: &str,
    backup_password: Option<&str>,
    mnemonic: Option<&str>,
    passphrase: Option<&str>,
    language: Option<MnemonicLanguage>,
    new_password: &str,
    local_instance_id: String,
    replace_folder_name: Option<&str>,
    resolved_sync_targets: Option<&[crate::models::ResolvedSyncTargetDto]>,
    confirm_takeover: Option<bool>,
    takeover_remote_epoch: Option<u32>,
    state: &AppState,
    app: &tauri::AppHandle,
) -> Result<FrontendRestoreOutcomeDto, FrontendError> {
    if local_instance_id.is_empty() {
        return Err(FrontendError::from(
            "Device instance ID is required".to_string(),
        ));
    }
    if new_password.is_empty() {
        return Err(FrontendError::from(
            "New password cannot be empty".to_string(),
        ));
    }

    let credentials = parse_credentials(
        credential_mode,
        backup_password,
        mnemonic,
        passphrase,
        language,
    )?;

    let app_dir = resolve_app_data_dir(app)?;
    let wallet_data_dir = app_dir.join("wallet_data");
    let standards_dir = app_dir.join("voucher_standards");
    let tmp_restore_dir = app_dir.join("tmp_restore");

    let effective_takeover_epoch = if confirm_takeover == Some(true) {
        Some(takeover_remote_epoch.unwrap_or(0))
    } else {
        None
    };

    let (outcome, _session) = finalize_restored_wallet_and_reconcile_l2_with_takeover(
        Path::new(source_path),
        credentials,
        new_password,
        local_instance_id,
        replace_folder_name,
        &wallet_data_dir,
        &standards_dir,
        &tmp_restore_dir,
        state,
        Some(app),
        resolved_sync_targets,
        effective_takeover_epoch,
    )
    .await?;
    Ok(outcome)
}

pub(super) async fn apply_verified_resolved_sync_targets_before_reconcile(
    state: &AppState,
    session: &crate::session::SessionToken,
    password: &str,
    resolved_targets: &[crate::models::ResolvedSyncTargetDto],
) {
    let candidates: Vec<(String, String, String, String, String)> =
        match state.with_session(session, |service| {
            let Ok(policy) = state.get_or_load_security_policy(service, Some(password)) else {
                return Ok(Vec::new());
            };
            let mut out = Vec::new();
            for tgt in resolved_targets {
                let dp = tgt.drop_pub.trim().to_ascii_lowercase();
                if dp.len() != 64 || dp.bytes().all(|b| b == b'0') {
                    continue;
                }
                let new_w = crate::services::common::normalize_sync_url(&tgt.write_url);
                let new_r = crate::services::common::normalize_sync_url(&tgt.read_url);
                if new_w.is_empty() || new_r.is_empty() {
                    continue;
                }
                for d in &policy.market_selected_syncs {
                    if crate::services::sync_endpoints::drop_pub_matches(&d.drop_pub, &dp)
                        && (crate::services::common::normalize_sync_url(&d.write_url) != new_w
                            || crate::services::common::normalize_sync_url(&d.read_url) != new_r)
                    {
                        out.push((
                            d.write_url.clone(),
                            d.read_url.clone(),
                            tgt.write_url.clone(),
                            tgt.read_url.clone(),
                            dp.clone(),
                        ));
                    }
                }
                for ps in &policy.public_syncs {
                    if crate::services::sync_endpoints::drop_pub_matches(&ps.drop_pub, &dp)
                        && (crate::services::common::normalize_sync_url(&ps.write_url) != new_w
                            || crate::services::common::normalize_sync_url(&ps.read_url) != new_r)
                    {
                        out.push((
                            ps.write_url.clone(),
                            ps.read_url.clone(),
                            tgt.write_url.clone(),
                            tgt.read_url.clone(),
                            dp.clone(),
                        ));
                    }
                }
            }
            Ok(out)
        }) {
            Ok(Some(list)) => list,
            _ => return,
        };

    if candidates.is_empty() {
        return;
    }

    let client = crate::sync_client::create_sync_probe_client();
    let now_secs = crate::sync_client::current_unix_timestamp();
    let mut seen_candidates = std::collections::HashSet::new();
    let mut verified_updates = Vec::new();
    for (old_w, old_r, new_w, new_r, dp) in candidates {
        let dedup_key = (
            crate::services::common::normalize_sync_url(&old_w),
            crate::services::common::normalize_sync_url(&old_r),
            dp.clone(),
        );
        if !seen_candidates.insert(dedup_key) {
            continue;
        }
        let Ok(canon_new_w) = humoco_market::canonicalize_write_url(&new_w) else {
            continue;
        };
        if crate::sync_client::validate_sync_url(&canon_new_w).is_err()
            || crate::sync_client::validate_sync_read_url(&new_r).is_err()
        {
            continue;
        }
        let norm_new_w = crate::services::common::normalize_sync_url(&canon_new_w);
        let norm_new_r = crate::services::common::normalize_sync_url(&new_r);
        let Ok(Ok(info)) = tokio::time::timeout(
            std::time::Duration::from_secs(3),
            crate::sync_client::fetch_sync_info(&client, &canon_new_w),
        )
        .await
        else {
            continue;
        };
        let info_read_norm = crate::services::common::normalize_sync_url(&info.read_url);
        if info.revocation.is_some()
            || !crate::services::sync_endpoints::drop_pub_matches(&dp, &info.drop_pub)
            || info_read_norm.is_empty()
            || info_read_norm != norm_new_r
            || crate::sync_client::validate_sync_read_url(&info_read_norm).is_err()
        {
            continue;
        }

        // Require cryptographic ownership proof binding `dp` to `(canon_new_w, info_read_norm)`:
        // either a signed lock delegation on the replacement server or a signed revocation notice
        // from the old server referencing this exact replacement.
        let delegation_ok = info
            .lock
            .as_ref()
            .and_then(|l| l.delegation.as_ref().map(|d| (l, d)))
            .is_some_and(|(lock_info, del)| {
                crate::sync_client::verify_lock_delegation(&lock_info.lock_pub, del, Some(&dp))
                    && crate::services::common::normalize_sync_url(&del.write_url) == norm_new_w
                    && crate::services::common::normalize_sync_url(&del.read_url) == info_read_norm
            });
        let notice_ok = if !delegation_ok {
            let old_r_norm = crate::services::common::normalize_sync_url(&old_r);
            let old_w_norm = crate::services::common::normalize_sync_url(&old_w);
            if !old_r_norm.is_empty() && !old_w_norm.is_empty() {
                tokio::time::timeout(
                    std::time::Duration::from_secs(3),
                    crate::sync_client::fetch_revocation_notice(
                        &client,
                        &old_r_norm,
                        &dp,
                        &old_w_norm,
                    ),
                )
                .await
                .ok()
                .and_then(Result::ok)
                .flatten()
                .and_then(|notice| notice.replacement)
                .is_some_and(|rep| {
                    crate::services::sync_endpoints::drop_pub_matches(&rep.drop_pub, &dp)
                        && humoco_market::canonicalize_write_url(&rep.write_url).is_ok_and(|w| {
                            crate::services::common::normalize_sync_url(&w) == norm_new_w
                        })
                        && crate::services::common::normalize_sync_url(&rep.read_url)
                            == info_read_norm
                })
            } else {
                false
            }
        } else {
            false
        };
        if !delegation_ok && !notice_ok {
            continue;
        }
        verified_updates.push(crate::services::sync_engine::VerifiedRelocation {
            old_write_url: old_w,
            old_read_url: old_r,
            new_write_url: canon_new_w,
            new_read_url: info_read_norm,
            drop_pub: dp,
        });
    }

    if !verified_updates.is_empty() {
        let _ = state.with_session(session, |service| {
            let mut batch = crate::state::ProfileBatchCommit::new();
            let _ = crate::services::sync_engine::apply_verified_relocations_to_local_stores(
                state,
                service,
                Some(password),
                &verified_updates,
                now_secs,
                &mut batch,
            );
            let _ = batch.commit(state, service, Some(password));
            Ok(())
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn finalize_local_password_reset_session(
    target_folder_name: &str,
    new_password: &str,
    wallet_data_dir: &Path,
    state: &AppState,
    app_opt: Option<&tauri::AppHandle>,
    pending_lock: crate::state::PendingProfileLock,
    mut service: std::sync::MutexGuard<'_, AppService>,
    preserved_lock_reason: Option<human_money_core::models::seal::SealLockReason>,
) -> Result<crate::session::SessionToken, FrontendError> {
    if let Some(app) = app_opt {
        if let Ok(config_dir) = app.path().app_config_dir() {
            let backend = crate::biometric::SystemBiometricBackend::new(app_opt);
            crate::pin_keystore::wipe_daily_auth_for_profile(
                &backend,
                &config_dir,
                target_folder_name,
                Some(state),
            );
        }
    }
    if let Some(lock_reason) = preserved_lock_reason {
        state.rollback_failed_session(&mut service);
        return Err(crate::services::post_service::outbox::map_seal_lock_error(
            lock_reason,
        ));
    }
    let user_id = service
        .with_wallet_and_identity(|_, id| id.user_id.clone())
        .ok();
    let _ = record_profile_metadata_in_dir(wallet_data_dir, target_folder_name, user_id);
    let session_res = (|| -> Result<crate::session::SessionToken, FrontendError> {
        state
            .initialize_profile_session(&mut service, new_password)
            .map_err(FrontendError::from)?;
        state.session_token_for_service(&service)
    })();
    match session_res {
        Ok(session) => {
            state.commit_profile_lock(pending_lock);
            drop(service);
            Ok(session)
        }
        Err(err) => {
            state.rollback_failed_session(&mut service);
            Err(err)
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn recover_local_profile_with_mnemonic(
    target_folder_name: &str,
    phrase: &str,
    passphrase: Option<&str>,
    new_password: &str,
    core_lang: human_money_core::MnemonicLanguage,
    local_instance_id: String,
    wallet_data_dir: &Path,
    state: &AppState,
    app_opt: Option<&tauri::AppHandle>,
    expected_user_id: Option<&str>,
) -> Result<crate::session::SessionToken, FrontendError> {
    let pending_lock = state.acquire_profile_lock(target_folder_name)?;
    let mut service = state.lock_service()?;
    let preserved_lock_reason = service
        .reset_local_password_with_mnemonic(
            target_folder_name,
            phrase,
            passphrase,
            new_password,
            core_lang,
            local_instance_id,
            expected_user_id,
        )
        .map_err(FrontendError::from)?;
    finalize_local_password_reset_session(
        target_folder_name,
        new_password,
        wallet_data_dir,
        state,
        app_opt,
        pending_lock,
        service,
        preserved_lock_reason,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn reset_local_password_via_backup_impl(
    target_folder_name: &str,
    source_path: &Path,
    credential_mode: &str,
    backup_password: Option<&str>,
    mnemonic: Option<&str>,
    passphrase: Option<&str>,
    language: Option<MnemonicLanguage>,
    new_password: &str,
    local_instance_id: String,
    wallet_data_dir: &Path,
    _tmp_restore_dir: &Path,
    state: &AppState,
    app_opt: Option<&tauri::AppHandle>,
) -> Result<(), FrontendError> {
    if !is_safe_folder_name(target_folder_name) {
        return Err(FrontendError::from(
            "Invalid target profile folder name".to_string(),
        ));
    }
    if new_password.is_empty() {
        return Err(FrontendError::from(
            "New password cannot be empty".to_string(),
        ));
    }
    if local_instance_id.is_empty() {
        return Err(FrontendError::from(
            "Device instance ID is required".to_string(),
        ));
    }

    let restored_session = if credential_mode == "mnemonic" {
        let phrase = mnemonic
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| FrontendError::from("Missing mnemonic phrase".to_string()))?;
        let core_lang: human_money_core::MnemonicLanguage =
            language.unwrap_or(MnemonicLanguage::English).into();

        recover_local_profile_with_mnemonic(
            target_folder_name,
            phrase,
            passphrase,
            new_password,
            core_lang,
            local_instance_id,
            wallet_data_dir,
            state,
            app_opt,
            None,
        )?
    } else if credential_mode == "password" {
        let pwd = backup_password
            .filter(|s| !s.is_empty())
            .ok_or_else(|| FrontendError::from("Missing backup password".to_string()))?;
        let creds = BackupRestoreCredentials::BackupPassword(pwd);

        let mut pending_lock = state.acquire_profile_lock(target_folder_name)?;
        let mut service = state.lock_service()?;
        let was_already_held =
            matches!(pending_lock, crate::state::PendingProfileLock::AlreadyHeld);
        state.rollback_failed_session(&mut service);
        if was_already_held {
            pending_lock = state.acquire_profile_lock(target_folder_name)?;
        }

        let resolved_path = resolve_backup_dir_for_restore(source_path, &service, &creds)?;
        let parts = read_backup_parts(&resolved_path)?;
        let preserved_lock_reason = match service.reset_local_password_with_backup(
            target_folder_name,
            &parts.manifest_bytes,
            &parts.blobs,
            &creds,
            new_password,
            local_instance_id,
            None,
        ) {
            Ok(reason) => reason,
            Err(err) => {
                state.rollback_failed_session(&mut service);
                return Err(FrontendError::from(err));
            }
        };
        finalize_local_password_reset_session(
            target_folder_name,
            new_password,
            wallet_data_dir,
            state,
            app_opt,
            pending_lock,
            service,
            preserved_lock_reason,
        )?
    } else {
        return Err(FrontendError::from(format!(
            "Invalid credential mode: {}",
            credential_mode
        )));
    };

    if let Some(app) = app_opt {
        crate::services::common::spawn_pending_l2_reconciliation(
            app,
            restored_session,
            new_password,
        );
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn reset_local_password_via_backup_for_app_impl(
    target_folder_name: &str,
    source_path: &str,
    credential_mode: &str,
    backup_password: Option<&str>,
    mnemonic: Option<&str>,
    passphrase: Option<&str>,
    language: Option<MnemonicLanguage>,
    new_password: &str,
    local_instance_id: String,
    state: &AppState,
    app: &tauri::AppHandle,
) -> Result<(), FrontendError> {
    let app_dir = resolve_app_data_dir(app)?;
    let wallet_data_dir = app_dir.join("wallet_data");
    let tmp_restore_dir = app_dir.join("tmp_restore");

    reset_local_password_via_backup_impl(
        target_folder_name,
        Path::new(source_path),
        credential_mode,
        backup_password,
        mnemonic,
        passphrase,
        language,
        new_password,
        local_instance_id,
        &wallet_data_dir,
        &tmp_restore_dir,
        state,
        Some(app),
    )
}

pub(crate) async fn reconcile_restored_wallet_l2_impl(
    password: Option<String>,
    state: &AppState,
) -> Result<FrontendRestoreReconcileResultDto, FrontendError> {
    let (session, resolved_pw) = state.authorize_and_begin_session_secret(
        crate::state::RequiredAccess::Full,
        password.as_deref(),
    )?;
    let _backup_guard = state.backup_op_lock.lock().await;
    let pw = resolved_pw.as_deref().map(String::as_str);

    let (reconciled_ids_vec, initial_fork_or_stale): (Vec<String>, bool) = state.with_session_required(
        &session,
        "Active wallet session changed before restore reconciliation",
        |service| {
            let lc = state
                .get_or_load_internal_lifecycle(service, pw)
                .map_err(FrontendError::from)?;
            let (fork_or_stale_alert, _) =
                crate::services::l2_anchor_service::has_fork_or_stale_alert_and_offline_vouchers(
                    service, &lc, pw,
                );
            let ids = service
                .with_wallet(|wallet| {
                    wallet
                        .voucher_store
                        .vouchers
                        .iter()
                        .filter(|(_, inst)| {
                            inst.voucher.layer2_anchor.is_some()
                                && if fork_or_stale_alert {
                                    crate::services::l2_anchor_service::is_reconcilable_voucher_status(&inst.status)
                                } else {
                                    matches!(
                                        inst.status,
                                        human_money_core::wallet::instance::VoucherStatus::PendingReconciliation {
                                            has_l2_anchor: true,
                                            ..
                                        }
                                    )
                                }
                        })
                        .map(|(id, _)| id.clone())
                        .collect()
                })
                .map_err(FrontendError::from)?;
            Ok((ids, fork_or_stale_alert))
        },
    )?;
    let reconciled_ids: std::collections::HashSet<String> =
        reconciled_ids_vec.iter().cloned().collect();

    let summary = crate::services::l2_anchor_service::reconcile_vouchers_via_static_locks(
        state,
        &session,
        Some(&reconciled_ids_vec),
        pw,
    )
    .await?;

    let active_voucher_queries_count = summary.active_anchored_count;
    let reconciled_spent_count = summary.reconciled_spent_count;
    let l2_reconciliation_status = summary.status;

    let pending_restore_l2 =
        state.with_session_required(
            &session,
            "Active wallet session changed during restore reconciliation",
            |service| {
                let mut lc = state
                    .get_or_load_internal_lifecycle(service, pw)
                    .map_err(FrontendError::from)?;
                let (fork_or_stale_alert, has_active_offline_vouchers) =
                crate::services::l2_anchor_service::has_fork_or_stale_alert_and_offline_vouchers(
                    service, &lc, pw,
                );
                let probe_all_reconcilable = initial_fork_or_stale || fork_or_stale_alert;
                let has_new_unreconciled_anchored = service
                    .with_wallet(|wallet| {
                        wallet.voucher_store.vouchers.iter().any(|(id, inst)| {
                            inst.voucher.layer2_anchor.is_some()
                                && !reconciled_ids.contains(id)
                                && if probe_all_reconcilable {
                                    crate::services::l2_anchor_service::is_reconcilable_voucher_status(&inst.status)
                                } else {
                                    matches!(
                                        inst.status,
                                        human_money_core::wallet::instance::VoucherStatus::PendingReconciliation {
                                            has_l2_anchor: true,
                                            ..
                                        }
                                    )
                                }
                        })
                    })
                    .unwrap_or(true);
                let can_clear = !(fork_or_stale_alert && has_active_offline_vouchers)
                    && (active_voucher_queries_count == 0 || summary.all_resolved)
                    && !has_new_unreconciled_anchored;
                if can_clear {
                    let cleared_fork =
                        crate::services::l2_anchor_service::clear_fork_lock_for_service(
                            service, pw,
                        )?;
                    let mut all_unlocked = true;
                    if cleared_fork {
                        for local_id in &summary.unspent_safe_proofs {
                            let rec = service
                                .reconcile_voucher_state(
                                    local_id,
                                    human_money_core::models::layer2_api::ObservedSlotState::ConfirmedEmpty,
                                    None,
                                    human_money_core::humoco_proto::crypto::DEFAULT_LOCK_POW_BASE_BITS,
                                    pw,
                                )
                                .map_err(FrontendError::from)?;
                            if matches!(
                                rec,
                                human_money_core::VoucherReconciliationResult::Inconclusive { .. }
                            ) {
                                all_unlocked = false;
                            }
                        }
                    }
                    let any_pending_anchored =
                        crate::services::l2_anchor_service::has_pending_anchored_reconciliation_vouchers(
                            service,
                        );
                    if all_unlocked && !any_pending_anchored {
                        lc.pending_restore_l2_reconciliation = false;
                        if lc.wallet_sync_alert.as_ref().is_some_and(|a| {
                            a.kind == "stale_local_backup" || a.kind == "fork_detected"
                        }) {
                            lc.wallet_sync_alert = None;
                        }
                        state
                            .save_internal_lifecycle(service, lc, pw)
                            .map_err(FrontendError::from)?;
                        Ok((false, None))
                    } else {
                        lc.pending_restore_l2_reconciliation = true;
                        state
                            .save_internal_lifecycle(service, lc, pw)
                            .map_err(FrontendError::from)?;
                        Ok((true, Some("partial".to_string())))
                    }
                } else {
                    Ok((lc.pending_restore_l2_reconciliation, None))
                }
            },
        )?;

    let (pending_restore_l2, status_override) = pending_restore_l2;
    Ok(FrontendRestoreReconcileResultDto {
        active_voucher_queries_count,
        reconciled_spent_count,
        l2_reconciliation_status: status_override.unwrap_or(l2_reconciliation_status),
        pending_restore_l2_reconciliation: pending_restore_l2,
    })
}

pub(crate) fn dismiss_wallet_sync_alert_impl(
    password: Option<String>,
    state: &AppState,
) -> Result<(), FrontendError> {
    let (mut service, resolved_pw) = state
        .authorize_and_lock_secret(crate::state::RequiredAccess::DailyPay, password.as_deref())?;
    let pw = resolved_pw.as_deref().map(String::as_str);
    state
        .mutate_internal_lifecycle(&mut service, pw, |lc| {
            if let Some(ref alert) = lc.wallet_sync_alert {
                if alert.kind == "server_rollback" || alert.kind == "unexpected_data_loss" {
                    lc.wallet_sync_alert = None;
                }
            }
        })
        .map_err(FrontendError::from)?;
    Ok(())
}
