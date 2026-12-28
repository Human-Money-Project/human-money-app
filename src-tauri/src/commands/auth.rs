use crate::AppState;
use crate::models::{FrontendError, MnemonicLanguage, ProfileInfo};
use crate::pin_keystore::{self, MAX_PIN_ATTEMPTS, ProfilePinStatusDto};
use crate::services::fs_helpers::{
    load_profile_metadata, record_profile_metadata, resolve_or_create_local_instance_id,
};
use crate::settings::{InternalLifecycleState, SecurityPolicy, UiPreferences};
use crate::state::{
    PendingProfileLock, RequiredAccess, STORE_INTERNAL_LIFECYCLE, STORE_SECURITY_POLICY,
    STORE_UI_PREFERENCES, save_store,
};
use chrono::{DateTime, Utc};
use log::{debug, error, info};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use tauri::Manager;

#[tauri::command]
pub fn list_profiles(
    state: tauri::State<AppState>,
    app: tauri::AppHandle,
) -> Result<Vec<ProfileInfo>, FrontendError> {
    debug!("Listing available profiles...");
    let service = state.service.lock().unwrap();

    // Load profile metadata for last_used timestamps without mutating disk on read errors
    let metadata = match load_profile_metadata(&app) {
        Ok(m) => m,
        Err(e) => {
            log::warn!("Ignoring unreadable profile metadata for listing: {}", e);
            HashMap::new()
        }
    };

    service
        .list_profiles()
        .map_err(FrontendError::from)
        .map(|profiles| {
            let mut profile_infos: Vec<ProfileInfo> = profiles
                .into_iter()
                .map(|p| {
                    let meta = metadata.get(&p.folder_name);
                    ProfileInfo {
                        profile_name: p.profile_name,
                        folder_name: p.folder_name,
                        last_used: meta.map(|m| m.last_used.clone()),
                        user_id: meta.and_then(|m| m.user_id.clone()),
                    }
                })
                .collect();

            // Sort by last_used timestamp (most recent first)
            profile_infos.sort_by(|a, b| {
                match (&a.last_used, &b.last_used) {
                    (Some(a_time), Some(b_time)) => {
                        // Parse timestamps and compare (reverse order for most recent first)
                        match (
                            a_time.parse::<DateTime<Utc>>(),
                            b_time.parse::<DateTime<Utc>>(),
                        ) {
                            (Ok(a_dt), Ok(b_dt)) => b_dt.cmp(&a_dt),
                            _ => std::cmp::Ordering::Equal,
                        }
                    }
                    (Some(_), None) => std::cmp::Ordering::Less, // Profiles with timestamp come first
                    (None, Some(_)) => std::cmp::Ordering::Greater,
                    (None, None) => std::cmp::Ordering::Equal,
                }
            });

            profile_infos
        })
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn create_profile(
    profile_name: String,
    mnemonic: String,
    passphrase: Option<String>,
    password: String,
    local_instance_id: String,
    language: MnemonicLanguage,
    retain_mnemonic: Option<bool>,
    is_seed_recovery: Option<bool>,
    confirm_takeover: Option<bool>,
    takeover_remote_epoch: Option<u32>,
    initial_reach_preset: Option<String>,
    initial_sync_targets: Option<Vec<crate::models::ResolvedSyncTargetDto>>,
    state: tauri::State<'_, AppState>,
    app: tauri::AppHandle,
) -> Result<String, FrontendError> {
    info!("Creating new profile (language={:?})...", language);
    let takeover_min_epoch = if is_seed_recovery.unwrap_or(false) && confirm_takeover == Some(true)
    {
        let next_epoch = takeover_remote_epoch
            .unwrap_or(0)
            .checked_add(1)
            .ok_or_else(|| {
                FrontendError::from(human_money_core::Error::Storage(
                    human_money_core::StorageError::IntegrityViolation(
                        "WalletSeal epoch overflow during device takeover".to_string(),
                    ),
                ))
            })?;
        Some(next_epoch.max(1))
    } else {
        None
    };
    let (created_folder_name, session) = {
        let mut service = state.service.lock().unwrap();
        let existing_folders: std::collections::HashSet<String> = service
            .list_profiles()
            .map(|list| list.into_iter().map(|p| p.folder_name).collect())
            .unwrap_or_default();
        let core_language = language.into();
        let retain = retain_mnemonic.unwrap_or(true);
        let creation_origin = if let Some(min_epoch) = takeover_min_epoch {
            human_money_core::ProfileCreationOrigin::SeedRecoveryTakeover { min_epoch }
        } else if is_seed_recovery.unwrap_or(false) {
            human_money_core::ProfileCreationOrigin::SeedOnlyRecovery
        } else {
            human_money_core::ProfileCreationOrigin::Fresh
        };
        match service.create_profile(
            &profile_name,
            &mnemonic,
            passphrase.as_deref(),
            &password,
            core_language,
            local_instance_id,
            retain,
            creation_origin,
        ) {
            Ok(()) => {
                info!("Profile created successfully!");
                let created_folder = service.list_profiles().ok().and_then(|profiles| {
                    profiles
                        .iter()
                        .find(|p| !existing_folders.contains(&p.folder_name))
                        .or_else(|| profiles.iter().find(|p| p.profile_name == profile_name))
                        .map(|p| p.folder_name.clone())
                });
                let setup_res =
                    (|| -> Result<(String, crate::session::SessionToken), FrontendError> {
                        let pending_lock = if let Some(ref folder) = created_folder {
                            state.acquire_profile_lock(folder)?
                        } else {
                            PendingProfileLock::None
                        };
                        let new_identity =
                            service.with_wallet_and_identity(|_, id| id.clone()).ok();
                        let user_id = new_identity.as_ref().map(|id| id.user_id.clone());

                        if let Some(ref folder) = created_folder {
                            if let Err(e) = record_profile_metadata(&app, folder, user_id) {
                                error!("Failed to update profile metadata: {}", e);
                            }
                        }

                        let (initial_policy, inherited_book): (
                            SecurityPolicy,
                            Option<crate::models::FrontendAddressBook>,
                        ) = (SecurityPolicy::default(), None);

                        // 1. Initialize and save split default configuration stores for the new profile
                        save_store(
                            &mut service,
                            STORE_UI_PREFERENCES,
                            &UiPreferences::default(),
                            Some(&password),
                        )
                        .map_err(|e| {
                            FrontendError::from(format!(
                                "Failed to save default uiPreferences: {}",
                                e
                            ))
                        })?;
                        save_store(
                            &mut service,
                            STORE_SECURITY_POLICY,
                            &initial_policy,
                            Some(&password),
                        )
                        .map_err(|e| {
                            FrontendError::from(format!(
                                "Failed to save default securityPolicy: {}",
                                e
                            ))
                        })?;
                        if let Some(ref address_book) = inherited_book {
                            save_store(
                                &mut service,
                                crate::state::STORE_ADDRESS_BOOK,
                                address_book,
                                Some(&password),
                            )
                            .map_err(|e| {
                                FrontendError::from(format!(
                                    "Failed to save inherited addressBook: {}",
                                    e
                                ))
                            })?;
                        }
                        save_store(
                            &mut service,
                            STORE_INTERNAL_LIFECYCLE,
                            &InternalLifecycleState {
                                takeover_confirmed_epoch: takeover_min_epoch,
                                ..InternalLifecycleState::default()
                            },
                            Some(&password),
                        )
                        .map_err(|e| {
                            FrontendError::from(format!(
                                "Failed to save default lifecycle state: {}",
                                e
                            ))
                        })?;

                        // 2. Initialize session and cache
                        state
                            .initialize_profile_session(&mut service, &password)
                            .map_err(FrontendError::from)?;
                        let session = state.session_token_for_service(&service)?;
                        state.commit_profile_lock(pending_lock);
                        Ok((created_folder.clone().unwrap_or_default(), session))
                    })();
                match setup_res {
                    Ok(res) => res,
                    Err(err) => {
                        state.rollback_failed_session(&mut service);
                        if let Some(ref folder) = created_folder {
                            if !existing_folders.contains(folder)
                                && !folder.is_empty()
                                && !folder.contains('/')
                                && !folder.contains('\\')
                                && !folder.contains("..")
                            {
                                if let Ok(data_dir) = app.path().app_data_dir() {
                                    let wallet_data_dir = data_dir.join("wallet_data");
                                    let _ = std::fs::remove_dir_all(wallet_data_dir.join(folder));
                                    let _ = crate::services::fs_helpers::remove_profile_metadata_entry_in_dir(
                                        &wallet_data_dir,
                                        folder,
                                    );
                                }
                            }
                        }
                        return Err(err);
                    }
                }
            }
            Err(e) => {
                error!("Profile creation failed: {}", e);
                return Err(FrontendError::from(e));
            }
        }
    };

    if let Some(preset) = initial_reach_preset {
        if state.is_generation_current(session.generation)
            && matches!(preset.as_str(), "near" | "medium" | "far")
        {
            crate::services::settings_service::apply_reach_preset_impl(
                preset,
                Some(password.clone()),
                &state,
            )?;
        }
    }

    let seed_recovery_mode = is_seed_recovery.unwrap_or(false);
    let mut configured_any_sync_target = false;
    if let Some(targets) = initial_sync_targets {
        for target in targets {
            if !state.is_generation_current(session.generation) {
                break;
            }
            if crate::services::sync_engine::save_public_sync_impl(
                target.write_url,
                target.read_url,
                target.drop_pub,
                target.register_url,
                true,
                Some(password.clone()),
                &state,
            )
            .await
            .is_ok()
            {
                configured_any_sync_target = true;
            }
        }
    }

    if configured_any_sync_target && state.is_generation_current(session.generation) {
        if seed_recovery_mode {
            let _ = tokio::time::timeout(
                std::time::Duration::from_secs(6),
                crate::services::seal_sync::poll_and_sync_seal_impl(
                    &state,
                    Some(&app),
                    Some(password.clone()),
                    true,
                ),
            )
            .await;
        }
        if state.is_generation_current(session.generation) {
            state.wake_sync_coordinator(crate::state::SyncWakeRequest {
                seal: true,
                seal_net_immediate: true,
                sync_backup: true,
                ..Default::default()
            });
        }
    }

    Ok(created_folder_name)
}

#[tauri::command]
pub fn login(
    folder_name: String,
    password: String,
    cleanup_on_login: bool,
    local_instance_id: String,
    state: tauri::State<AppState>,
    app: tauri::AppHandle,
) -> Result<(), FrontendError> {
    info!("Attempting to login...");
    let pending_lock = state.acquire_profile_lock(&folder_name)?;
    let mut service = state.service.lock().unwrap();
    match service.login(&folder_name, &password, cleanup_on_login, local_instance_id) {
        Ok(()) => {
            info!("Login successful!");

            let user_id = service
                .with_wallet_and_identity(|_, id| id.user_id.clone())
                .ok();
            if let Ok(config_dir) = app.path().app_config_dir() {
                let backend = crate::biometric::SystemBiometricBackend::new(Some(&app));
                on_master_password_verified(&config_dir, &folder_name, &backend);
            }
            if let Err(e) = record_profile_metadata(&app, &folder_name, user_id) {
                error!("Failed to update profile metadata: {}", e);
            }

            if let Err(err) = state
                .initialize_profile_session(&mut service, &password)
                .map_err(FrontendError::from)
            {
                state.rollback_failed_session(&mut service);
                return Err(err);
            }
            let session = match state.session_token_for_service(&service) {
                Ok(s) => s,
                Err(err) => {
                    state.rollback_failed_session(&mut service);
                    return Err(err);
                }
            };
            let integrity_valid = matches!(
                service.check_integrity(Some(&password)),
                Ok(human_money_core::IntegrityReport::Valid)
            );
            state.commit_profile_lock(pending_lock);
            drop(service);

            state.wake_sync_coordinator(crate::state::SyncWakeRequest {
                seal: true,
                seal_net_immediate: true,
                ..Default::default()
            });

            if integrity_valid {
                crate::services::common::spawn_pending_l2_reconciliation(&app, session, &password);
            }

            Ok(())
        }
        Err(e) => {
            error!("Login failed: {}", e);
            Err(FrontendError::from(e))
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn recover_wallet_and_set_new_password_impl(
    folder_name: &str,
    mnemonic: &str,
    passphrase: Option<&str>,
    new_password: &str,
    local_instance_id: String,
    language: human_money_core::MnemonicLanguage,
    expected_user_id: Option<&str>,
    state: &AppState,
    metadata_wallet_dir: Option<&Path>,
    config_dir: Option<&Path>,
) -> Result<crate::session::SessionToken, FrontendError> {
    info!(
        "Attempting to recover wallet and set new password with language {:?}...",
        language
    );
    let pending_lock = state.acquire_profile_lock(folder_name)?;
    let mut service = state.service.lock().unwrap();
    match service.recover_wallet_and_set_new_password(
        folder_name,
        mnemonic,
        passphrase,
        new_password,
        language,
        local_instance_id,
        expected_user_id,
    ) {
        Ok(()) => {
            info!("Wallet recovered and new password set successfully!");

            let user_id = service
                .with_wallet_and_identity(|_, id| id.user_id.clone())
                .ok();
            if let Some(cfg_dir) = config_dir {
                let backend = crate::biometric::SystemBiometricBackend::new(None);
                pin_keystore::wipe_daily_auth_for_profile(&backend, cfg_dir, folder_name, None);
            }
            if let Some(wallet_dir) = metadata_wallet_dir {
                if let Err(e) = crate::services::fs_helpers::record_profile_metadata_in_dir(
                    wallet_dir,
                    folder_name,
                    user_id,
                ) {
                    error!("Failed to update profile metadata: {}", e);
                }
            }

            if let Err(err) = state
                .initialize_profile_session(&mut service, new_password)
                .map_err(FrontendError::from)
            {
                state.rollback_failed_session(&mut service);
                return Err(err);
            }
            let has_pending_reconcile = service
                .with_wallet(|w| {
                    w.voucher_store.vouchers.values().any(|v| {
                        matches!(
                            v.status,
                            human_money_core::wallet::instance::VoucherStatus::PendingReconciliation { .. }
                        )
                    })
                })
                .unwrap_or(false);
            if has_pending_reconcile {
                if let Err(err) =
                    state.mutate_internal_lifecycle(&mut service, Some(new_password), |lc| {
                        lc.pending_restore_l2_reconciliation = true;
                    })
                {
                    state.rollback_failed_session(&mut service);
                    return Err(FrontendError::from(err));
                }
            }
            let session = match state.session_token_for_service(&service) {
                Ok(s) => s,
                Err(err) => {
                    state.rollback_failed_session(&mut service);
                    return Err(err);
                }
            };
            state.commit_profile_lock(pending_lock);
            drop(service);
            Ok(session)
        }
        Err(e) => {
            error!("Wallet recovery failed: {}", e);
            if matches!(e, human_money_core::Error::UncertainOutcome { .. }) {
                if let Some(cfg_dir) = config_dir {
                    let backend = crate::biometric::SystemBiometricBackend::new(None);
                    pin_keystore::wipe_daily_auth_for_profile(
                        &backend,
                        cfg_dir,
                        folder_name,
                        Some(state),
                    );
                } else {
                    state.clear_one_shot_pin_grant();
                }
            }
            Err(FrontendError::from(e))
        }
    }
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn recover_wallet_and_set_new_password(
    folder_name: String,
    mnemonic: String,
    passphrase: Option<String>,
    new_password: String,
    local_instance_id: String,
    language: MnemonicLanguage,
    expected_user_id: Option<String>,
    state: tauri::State<AppState>,
    app: tauri::AppHandle,
) -> Result<(), FrontendError> {
    let config_dir = app.path().app_config_dir().ok();
    let wallet_dir = app
        .path()
        .app_data_dir()
        .ok()
        .map(|d| d.join("wallet_data"));
    let session = recover_wallet_and_set_new_password_impl(
        &folder_name,
        &mnemonic,
        passphrase.as_deref(),
        &new_password,
        local_instance_id,
        language.into(),
        expected_user_id.as_deref(),
        &state,
        wallet_dir.as_deref(),
        config_dir.as_deref(),
    )?;
    crate::biometric::wipe_key(Some(&app), &pin_keystore::biometric_key_alias(&folder_name));
    crate::services::common::spawn_pending_l2_reconciliation(&app, session, &new_password);
    Ok(())
}

pub(crate) fn handover_to_this_device_impl(
    folder_name: &str,
    password: &str,
    local_instance_id: String,
    state: &AppState,
    app: Option<&tauri::AppHandle>,
) -> Result<(), FrontendError> {
    info!("Attempting device handover...");
    let pending_lock = state.acquire_profile_lock(folder_name)?;
    let mut service = state.service.lock().unwrap();
    match service.handover_to_this_device(folder_name, password, local_instance_id) {
        Ok(()) => {
            info!("Handover successful! Device bound to wallet.");

            if let Some(app_handle) = app {
                let user_id = service
                    .with_wallet_and_identity(|_, id| id.user_id.clone())
                    .ok();
                if let Ok(config_dir) = app_handle.path().app_config_dir() {
                    // Core rotates password_kdf_salt on handover (#7), so purge any stale daily-auth
                    // credential wrapped under the prior salt rather than leaving a broken entry behind.
                    let backend = crate::biometric::SystemBiometricBackend::new(Some(app_handle));
                    pin_keystore::wipe_daily_auth_for_profile(
                        &backend,
                        &config_dir,
                        folder_name,
                        Some(state),
                    );
                } else {
                    state.clear_one_shot_pin_grant();
                }
                if let Err(e) = record_profile_metadata(app_handle, folder_name, user_id) {
                    error!("Failed to update profile metadata: {}", e);
                }
            } else {
                state.clear_one_shot_pin_grant();
            }

            if let Err(err) = state
                .initialize_profile_session(&mut service, password)
                .map_err(FrontendError::from)
            {
                state.rollback_failed_session(&mut service);
                return Err(err);
            }
            let has_pending_reconcile =
                crate::services::l2_anchor_service::has_pending_anchored_reconciliation_vouchers(
                    &service,
                );
            if has_pending_reconcile {
                if let Err(err) = state
                    .mutate_internal_lifecycle(&mut service, Some(password), |lc| {
                        lc.pending_restore_l2_reconciliation = true;
                    })
                    .map_err(FrontendError::from)
                {
                    state.rollback_failed_session(&mut service);
                    return Err(err);
                }
            }
            let session = match state.session_token_for_service(&service) {
                Ok(s) => s,
                Err(err) => {
                    state.rollback_failed_session(&mut service);
                    return Err(err);
                }
            };
            let integrity_valid = matches!(
                service.check_integrity(Some(password)),
                Ok(human_money_core::IntegrityReport::Valid)
            );
            state.commit_profile_lock(pending_lock);
            drop(service);

            state.wake_sync_coordinator(crate::state::SyncWakeRequest {
                seal: true,
                seal_net_immediate: true,
                ..Default::default()
            });

            if integrity_valid {
                if let Some(app_handle) = app {
                    crate::services::common::spawn_pending_l2_reconciliation(
                        app_handle, session, password,
                    );
                }
            }

            Ok(())
        }
        Err(e) => {
            error!("Handover failed: {}", e);
            Err(FrontendError::from(e))
        }
    }
}

pub(crate) async fn takeover_to_this_device_impl(
    folder_name: &str,
    password: &str,
    local_instance_id: String,
    profile_dir: Option<&Path>,
    state: &AppState,
    app: Option<&tauri::AppHandle>,
) -> Result<u32, FrontendError> {
    info!("Attempting explicit device takeover...");
    let max_remote_epoch = if let Some(dir) = profile_dir {
        crate::services::seal_sync::probe_max_remote_seal_epoch_for_locked_profile(
            dir,
            password,
            std::time::Duration::from_secs(3),
        )
        .await
    } else {
        None
    };

    let (committed_epoch, session, integrity_valid) = {
        let pending_lock = state.acquire_profile_lock(folder_name)?;
        let mut service = state.service.lock().unwrap();
        let new_epoch = match service.takeover_to_this_device(
            folder_name,
            password,
            local_instance_id,
            max_remote_epoch,
        ) {
            Ok(ep) => ep,
            Err(e) => {
                error!("Device takeover failed: {}", e);
                return Err(FrontendError::from(e));
            }
        };
        info!(
            "Device takeover successful! Bound to this device at epoch {}.",
            new_epoch
        );

        if let Some(app_handle) = app {
            let user_id = service
                .with_wallet_and_identity(|_, id| id.user_id.clone())
                .ok();
            if let Ok(config_dir) = app_handle.path().app_config_dir() {
                let backend = crate::biometric::SystemBiometricBackend::new(Some(app_handle));
                pin_keystore::wipe_daily_auth_for_profile(
                    &backend,
                    &config_dir,
                    folder_name,
                    Some(state),
                );
            } else {
                state.clear_one_shot_pin_grant();
            }
            if let Err(e) = record_profile_metadata(app_handle, folder_name, user_id) {
                error!("Failed to update profile metadata: {}", e);
            }
        } else {
            state.clear_one_shot_pin_grant();
        }

        if let Err(err) = state
            .initialize_profile_session(&mut service, password)
            .map_err(FrontendError::from)
        {
            state.rollback_failed_session(&mut service);
            return Err(err);
        }
        let has_pending_reconcile =
            crate::services::l2_anchor_service::has_pending_anchored_reconciliation_vouchers(
                &service,
            );
        if let Err(err) = state
            .mutate_internal_lifecycle(&mut service, Some(password), |lc| {
                lc.takeover_confirmed_epoch = Some(new_epoch);
                lc.wallet_sync_alert = None;
                if has_pending_reconcile {
                    lc.pending_restore_l2_reconciliation = true;
                }
            })
            .map_err(FrontendError::from)
        {
            state.rollback_failed_session(&mut service);
            return Err(err);
        }
        let session = match state.session_token_for_service(&service) {
            Ok(s) => s,
            Err(err) => {
                state.rollback_failed_session(&mut service);
                return Err(err);
            }
        };
        let integrity_valid = matches!(
            service.check_integrity(Some(password)),
            Ok(human_money_core::IntegrityReport::Valid)
        );
        state.commit_profile_lock(pending_lock);
        (new_epoch, session, integrity_valid)
    };

    if state.is_generation_current(session.generation) {
        let _ = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            crate::services::seal_sync::poll_and_sync_seal_impl(
                state,
                app,
                Some(password.to_string()),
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

    if integrity_valid {
        if let Some(app_handle) = app {
            crate::services::common::spawn_pending_l2_reconciliation(app_handle, session, password);
        }
    }

    Ok(committed_epoch)
}

#[tauri::command]
pub async fn handover_to_this_device(
    folder_name: String,
    password: String,
    local_instance_id: String,
    allow_from_lock: Option<bool>,
    state: tauri::State<'_, AppState>,
    app: tauri::AppHandle,
) -> Result<(), FrontendError> {
    if allow_from_lock == Some(true) {
        let profile_dir = if folder_name.is_empty()
            || folder_name.contains('/')
            || folder_name.contains('\\')
            || folder_name.contains("..")
        {
            None
        } else {
            app.path()
                .app_data_dir()
                .ok()
                .map(|d| d.join("wallet_data").join(&folder_name))
        };
        takeover_to_this_device_impl(
            &folder_name,
            &password,
            local_instance_id,
            profile_dir.as_deref(),
            &state,
            Some(&app),
        )
        .await?;
        Ok(())
    } else {
        handover_to_this_device_impl(
            &folder_name,
            &password,
            local_instance_id,
            &state,
            Some(&app),
        )
    }
}

pub fn logout_impl(state: &AppState) {
    info!("Logging out...");
    {
        let mut service = state.service.lock().unwrap();
        service.logout();
        // Clear cached profile data while still holding the service lock (`service -> profile_caches`)
        // so no concurrent request can repopulate caches after logout starts.
        state.clear_all_caches();
    }
    state.release_profile_lock();
    state.clear_sync_cooldown();
    state.stop_local_peer_host();
    info!("Logout complete.");
}

#[tauri::command]
pub async fn logout(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<(), FrontendError> {
    crate::services::sync_coordinator::flush_critical_backup_best_effort(
        &app,
        std::time::Duration::from_secs(2),
    )
    .await;
    logout_impl(&state);
    Ok(())
}

// NEUE SESSION COMMANDS

#[derive(serde::Serialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SessionStatusDto {
    pub is_unlocked: bool,
    pub has_cached_session: bool,
    pub access_mode: String,
    pub base_access_mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub one_shot_grant: Option<String>,
    pub clock_drift_detected: bool,
    pub forward_clock_drift_detected: bool,
}

pub fn build_session_status(
    service: &human_money_core::app_service::AppService,
) -> SessionStatusDto {
    if !service.is_wallet_unlocked() {
        return SessionStatusDto {
            is_unlocked: false,
            has_cached_session: false,
            access_mode: "locked".to_string(),
            base_access_mode: "locked".to_string(),
            one_shot_grant: None,
            clock_drift_detected: false,
            forward_clock_drift_detected: false,
        };
    }
    let access_mode = service
        .get_access_mode()
        .map(|m| m.as_str().to_string())
        .unwrap_or_else(|_| "locked".to_string());
    let base_access_mode = service
        .get_base_access_mode()
        .map(|m| m.as_str().to_string())
        .unwrap_or_else(|_| "locked".to_string());
    SessionStatusDto {
        is_unlocked: true,
        has_cached_session: service.is_session_active(),
        access_mode,
        base_access_mode,
        one_shot_grant: None,
        clock_drift_detected: service.is_clock_drift_detected(),
        forward_clock_drift_detected: service.is_forward_clock_drift(),
    }
}

pub fn confirm_forward_clock_advance_impl(
    password: Option<&str>,
    state: &AppState,
) -> Result<SessionStatusDto, FrontendError> {
    let (mut service, resolved_pw) =
        state.authorize_and_lock_secret(RequiredAccess::Full, password)?;
    service
        .confirm_forward_clock_advance(resolved_pw.as_deref().map(String::as_str))
        .map_err(FrontendError::from)?;
    Ok(build_session_status(&service))
}

#[tauri::command]
pub fn confirm_forward_clock_advance(
    password: Option<String>,
    state: tauri::State<AppState>,
) -> Result<SessionStatusDto, FrontendError> {
    confirm_forward_clock_advance_impl(password.as_deref(), &state)
}

pub fn get_session_status_impl(state: &AppState) -> Result<SessionStatusDto, FrontendError> {
    let _ = state.enforce_auto_logout_if_expired();
    let mut service = state.lock_service()?;
    state.sync_if_core_locked(&service);
    if service.is_wallet_unlocked() && !service.is_session_active() {
        let _ = service.refresh_session_activity();
    }
    Ok(build_session_status(&service))
}

#[tauri::command]
pub fn get_session_status(
    state: tauri::State<AppState>,
) -> Result<SessionStatusDto, FrontendError> {
    get_session_status_impl(&state)
}

fn resolve_policy_session_timeout(
    state: &AppState,
    service: &mut human_money_core::app_service::AppService,
    credential: &str,
) -> u64 {
    state
        .get_cached_security_policy()
        .map(|p| p.session_timeout_seconds)
        .or_else(|_| {
            state
                .get_or_load_security_policy(service, Some(credential))
                .map(|p| p.session_timeout_seconds)
        })
        .unwrap_or(0)
}

pub fn unlock_session_impl(
    password: &str,
    state: &AppState,
) -> Result<SessionStatusDto, FrontendError> {
    let mut service = state.authorize_and_lock(RequiredAccess::Unlocked, None)?;
    let timeout_seconds = resolve_policy_session_timeout(state, &mut service, password);
    info!("Unlocking session for {} seconds...", timeout_seconds);
    service
        .unlock_session(password, timeout_seconds)
        .map_err(FrontendError::from)?;
    state.clear_one_shot_pin_grant();
    state.touch_session_activity();
    if timeout_seconds > 0 {
        state.notify_sync_coordinator();
    }
    Ok(build_session_status(&service))
}

fn on_master_password_verified(
    keystore_dir: &Path,
    folder_name: &str,
    backend: &dyn crate::biometric::BiometricBackend,
) {
    if let Ok(Some(alias)) = pin_keystore::record_master_password_verified(keystore_dir, folder_name)
    {
        backend.reset_attempts(&alias);
    }
}

fn on_active_profile_master_password_verified(state: &AppState, app: &tauri::AppHandle) {
    if let Ok(config_dir) = app.path().app_config_dir() {
        let folder = state
            .service
            .lock()
            .ok()
            .and_then(|svc| svc.active_profile_folder_name().ok());
        if let Some(folder_name) = folder {
            let backend = crate::biometric::SystemBiometricBackend::new(Some(app));
            on_master_password_verified(&config_dir, &folder_name, &backend);
        }
    }
}

#[tauri::command]
pub fn unlock_session(
    password: String,
    state: tauri::State<AppState>,
    app: tauri::AppHandle,
) -> Result<SessionStatusDto, FrontendError> {
    let status = unlock_session_impl(&password, &state)?;
    on_active_profile_master_password_verified(&state, &app);
    Ok(status)
}

#[tauri::command]
pub fn lock_session(state: tauri::State<AppState>, app: tauri::AppHandle) {
    info!("Locking session manually.");
    let mut service = state.service.lock().unwrap();
    service.lock_session();
    state.clear_one_shot_pin_grant();
    if let Some(cancelled) = state.cancel_active_sync_connect() {
        crate::services::sync_engine::starter_sync::emit_sync_connect_status_event(
            Some(&app),
            cancelled,
        );
    }
    state.stop_local_peer_host();
}

pub fn refresh_session_activity_impl(state: &AppState) -> bool {
    if state.enforce_auto_logout_if_expired() {
        return false;
    }
    {
        let mut service = state.service.lock().unwrap_or_else(|e| e.into_inner());
        if !service.is_wallet_unlocked() {
            state.sync_if_core_locked(&service);
            return false;
        }
        let _ = service.refresh_session_activity();
    }
    state.touch_session_activity();
    true
}

#[tauri::command]
pub fn refresh_session_activity(state: tauri::State<AppState>) -> bool {
    refresh_session_activity_impl(&state)
}

#[tauri::command]
pub fn verify_profile_password(
    folder_name: String,
    password: String,
    state: tauri::State<AppState>,
) -> Result<String, FrontendError> {
    debug!("Verifying profile password...");
    let service = state.service.lock().unwrap();
    service
        .get_profile_id_with_password(&folder_name, &password)
        .map_err(FrontendError::from)
}

pub(crate) fn delete_profile_impl(
    folder_name: &str,
    password: &str,
    state: &AppState,
    metadata_wallet_dir: Option<&Path>,
    config_dir: Option<&Path>,
    app_data_dir: Option<&Path>,
) -> Result<(), FrontendError> {
    info!("Attempting to delete profile...");

    // Hold the exclusive RAII profile lock across the entire delete + cleanup lifecycle.
    let _delete_lock = state.acquire_profile_lock(folder_name)?;

    let metadata_uid = metadata_wallet_dir
        .and_then(|dir| crate::services::fs_helpers::load_profile_metadata_in_dir(dir).ok())
        .and_then(|map| map.get(folder_name).and_then(|entry| entry.user_id.clone()));

    // 1. Capture user_id and delete in Core (verifies password, holds WalletLockGuard, resets Core if active)
    let (was_active, deleted_user_id) = {
        let mut service = state.lock_service()?;
        let active = service.is_active_profile(folder_name);
        let verified_uid = metadata_uid.or_else(|| {
            service
                .get_profile_id_with_password(folder_name, password)
                .ok()
        });
        service
            .delete_profile(folder_name, password)
            .map_err(FrontendError::from)?;
        if active || !service.is_wallet_unlocked() {
            state.clear_all_caches();
        }
        (active, verified_uid)
    };

    // 2. Remove metadata entry & device-local PIN keystore entry while still holding `_delete_lock`
    if let Some(dir) = metadata_wallet_dir {
        if let Err(e) =
            crate::services::fs_helpers::remove_profile_metadata_entry_in_dir(dir, folder_name)
        {
            log::warn!("Failed to remove deleted profile metadata entry: {}", e);
        }
    }
    if let Some(cfg_dir) = config_dir {
        let backend = crate::biometric::SystemBiometricBackend::new(None);
        pin_keystore::wipe_daily_auth_for_profile(&backend, cfg_dir, folder_name, None);
    }

    // 3. Remove orphaned voucher_archives/<hash> if no other local profile shares that user_id.
    // Fail closed: if profile metadata is unavailable or unreadable, keep the archive rather than
    // risking deletion of an archive shared with another local profile.
    if let (Some(data_dir), Some(uid)) = (app_data_dir, deleted_user_id.as_deref()) {
        let shared_by_other = match metadata_wallet_dir {
            Some(dir) => match crate::services::fs_helpers::load_profile_metadata_in_dir(dir) {
                Ok(map) => map
                    .iter()
                    .any(|(k, v)| k != folder_name && v.user_id.as_deref() == Some(uid)),
                Err(e) => {
                    log::warn!(
                        "Skipping voucher archive cleanup because profile metadata could not be read: {}",
                        e
                    );
                    true
                }
            },
            None => true,
        };
        if !shared_by_other {
            let folder_hash = &blake3::hash(uid.as_bytes()).to_hex()[..32];
            let archive_dir = data_dir.join("voucher_archives").join(folder_hash);
            if archive_dir.exists() {
                if let Err(e) = std::fs::remove_dir_all(&archive_dir) {
                    log::warn!("Failed to remove deleted profile voucher archive: {}", e);
                }
            }
        }
    }

    // 4. Remove paused social recovery session only if it explicitly targets this deleted folder.
    if let Some(data_dir) = app_data_dir {
        let session_path = data_dir
            .join("tmp_restore")
            .join("active_recovery_session.json");
        if let Ok(Some(session)) =
            crate::services::recovery_service::load_active_session_from_path(&session_path)
        {
            if session.target_folder_name.as_deref() == Some(folder_name) {
                crate::services::recovery_service::delete_active_session_from_path(&session_path);
            }
        }
    }

    state.release_profile_lock_if_matching(folder_name);
    if was_active {
        state.clear_sync_cooldown();
    }

    info!("Profile deleted successfully.");
    Ok(())
}

#[tauri::command]
pub fn delete_profile(
    folder_name: String,
    password: String,
    state: tauri::State<AppState>,
    app: tauri::AppHandle,
) -> Result<(), FrontendError> {
    let metadata_dir = crate::services::fs_helpers::get_wallet_data_dir(&app).ok();
    let config_dir = app.path().app_config_dir().ok();
    let app_data_dir = app.path().app_data_dir().ok();
    delete_profile_impl(
        &folder_name,
        &password,
        &state,
        metadata_dir.as_deref(),
        config_dir.as_deref(),
        app_data_dir.as_deref(),
    )?;
    crate::biometric::wipe_key(Some(&app), &pin_keystore::biometric_key_alias(&folder_name));
    Ok(())
}

pub(crate) fn rename_profile_impl(
    folder_name: &str,
    new_name: &str,
    state: &AppState,
) -> Result<human_money_core::app_service::ProfileInfo, FrontendError> {
    let service = state.lock_service()?;
    service
        .rename_profile(folder_name, new_name)
        .map_err(FrontendError::from)
}

#[tauri::command]
pub fn rename_profile(
    folder_name: String,
    new_name: String,
    state: tauri::State<AppState>,
) -> Result<human_money_core::app_service::ProfileInfo, FrontendError> {
    rename_profile_impl(&folder_name, &new_name, &state)
}

// ============================================================================
// Secondary Auth (Device-Bound Quick-PIN / Cashier-PIN) & Session Elevation
// ============================================================================

fn resolve_pin_keystore_dir_and_device_id(
    app: &tauri::AppHandle,
) -> Result<(PathBuf, String), FrontendError> {
    let keystore_dir = app
        .path()
        .app_config_dir()
        .map_err(|e| FrontendError::from(e.to_string()))?;
    let device_id = resolve_or_create_local_instance_id(app).map_err(FrontendError::from)?;
    Ok((keystore_dir, device_id))
}

fn resolve_explicit_or_active_folder(
    service: &human_money_core::app_service::AppService,
    explicit_folder: Option<&str>,
) -> Result<String, FrontendError> {
    if let Some(trimmed) = explicit_folder.map(str::trim).filter(|s| !s.is_empty()) {
        return Ok(trimmed.to_string());
    }
    service
        .active_profile_folder_name()
        .map_err(FrontendError::from)
}

fn handle_pin_verification_failure(
    err: human_money_core::Error,
    attempt: u8,
    service: &mut human_money_core::app_service::AppService,
    folder_name: &str,
    keystore_dir: &Path,
    state: &AppState,
    lock_active_session: bool,
) -> FrontendError {
    let is_auth_failure = matches!(
        err,
        human_money_core::Error::Storage(
            human_money_core::error::StorageError::AuthenticationFailed
                | human_money_core::error::StorageError::EmptyPassword
        )
    );
    if !is_auth_failure {
        let _ = pin_keystore::revert_last_attempt(keystore_dir, folder_name);
        return FrontendError::from(err);
    }

    if attempt >= MAX_PIN_ATTEMPTS {
        return map_pin_attempt_error(
            pin_keystore::PinAttemptError::MaxAttemptsReached,
            service,
            folder_name,
            keystore_dir,
            state,
            lock_active_session,
        );
    }

    let remaining = MAX_PIN_ATTEMPTS.saturating_sub(attempt);
    let mut details = HashMap::new();
    details.insert("remaining".to_string(), remaining.to_string());
    FrontendError {
        code: "error.auth.invalidPin".to_string(),
        message: format!("Invalid PIN ({} attempts remaining).", remaining),
        details,
    }
}

pub fn get_profile_pin_status_impl(
    folder_name: &str,
    keystore_dir: &Path,
    state: &AppState,
) -> Result<ProfilePinStatusDto, FrontendError> {
    let backend = crate::biometric::SystemBiometricBackend::new(None);
    get_profile_pin_status_with_backend(folder_name, keystore_dir, state, &backend)
}

pub fn get_profile_pin_status_with_backend(
    folder_name: &str,
    keystore_dir: &Path,
    state: &AppState,
    backend: &dyn crate::biometric::BiometricBackend,
) -> Result<ProfilePinStatusDto, FrontendError> {
    let service = state
        .service
        .lock()
        .map_err(|_| FrontendError::from("Wallet service unavailable".to_string()))?;

    let biometric_available = backend.is_available();
    let core_has = service
        .has_secondary_auth(folder_name)
        .map_err(FrontendError::from)?;
    let entry = pin_keystore::get_entry(keystore_dir, folder_name).map_err(FrontendError::from)?;

    match (core_has, entry) {
        (true, Some(e)) => {
            let failed = e.failed_attempts();
            let remaining = MAX_PIN_ATTEMPTS.saturating_sub(failed);
            let now = pin_keystore::current_unix_secs();
            Ok(ProfilePinStatusDto {
                enabled: true,
                method: e.method_str().to_string(),
                biometric_available,
                scope: Some(pin_keystore::scope_to_str(e.scope()).to_string()),
                failed_attempts: failed,
                max_attempts: MAX_PIN_ATTEMPTS,
                remaining_attempts: remaining,
                password_check_due: e.is_password_check_due(now),
            })
        }
        (false, Some(_)) => {
            // Self-heal stale keystore entry when core slot was wiped (e.g. password reset/restore)
            pin_keystore::wipe_daily_auth_for_profile(backend, keystore_dir, folder_name, None);
            Ok(ProfilePinStatusDto::disabled(biometric_available))
        }
        _ => Ok(ProfilePinStatusDto::disabled(biometric_available)),
    }
}

#[tauri::command]
pub fn get_profile_pin_status(
    folder_name: Option<String>,
    state: tauri::State<AppState>,
    app: tauri::AppHandle,
) -> Result<ProfilePinStatusDto, FrontendError> {
    let keystore_dir = app
        .path()
        .app_config_dir()
        .map_err(|e| FrontendError::from(e.to_string()))?;
    let resolved_folder = {
        let service = state
            .service
            .lock()
            .map_err(|_| FrontendError::from("Wallet service unavailable".to_string()))?;
        resolve_explicit_or_active_folder(&service, folder_name.as_deref())?
    };
    let backend = crate::biometric::SystemBiometricBackend::new(Some(&app));
    get_profile_pin_status_with_backend(&resolved_folder, &keystore_dir, &state, &backend)
}

fn map_pin_attempt_error(
    err: pin_keystore::PinAttemptError,
    service: &mut human_money_core::app_service::AppService,
    folder_name: &str,
    keystore_dir: &Path,
    state: &AppState,
    lock_active_session: bool,
) -> FrontendError {
    match err {
        pin_keystore::PinAttemptError::InvalidFormat(msg) => {
            FrontendError::with_code("error.auth.invalidPinFormat", msg)
        }
        pin_keystore::PinAttemptError::DeviceMismatch(msg) => {
            FrontendError::with_code("error.auth.deviceMismatch", msg)
        }
        pin_keystore::PinAttemptError::NotEnabled(msg)
        | pin_keystore::PinAttemptError::Storage(msg) => FrontendError::from(msg),
        pin_keystore::PinAttemptError::MaxAttemptsReached => {
            let _ = service.wipe_secondary_auth_slot(folder_name);
            let backend = crate::biometric::SystemBiometricBackend::new(None);
            pin_keystore::wipe_daily_auth_for_profile(
                &backend,
                keystore_dir,
                folder_name,
                lock_active_session.then_some(state),
            );
            if lock_active_session {
                service.lock_session();
            }
            FrontendError {
                code: "error.auth.pinWipedMaxAttempts".to_string(),
                message: "PIN disabled after 5 failed attempts. Please sign in with your master password.".to_string(),
                details: HashMap::new(),
            }
        }
    }
}

fn require_unlocked_active_profile(
    service: &human_money_core::app_service::AppService,
    folder_name: &str,
) -> Result<(), FrontendError> {
    if !service.is_wallet_unlocked() {
        return Err(FrontendError::from(
            human_money_core::app_service::AppFacadeError::WalletLocked,
        ));
    }
    if !service.is_active_profile(folder_name) {
        return Err(FrontendError::from(
            "Target profile does not match currently active session.".to_string(),
        ));
    }
    Ok(())
}

pub fn unlock_session_with_pin_impl(
    folder_name: &str,
    pin: &str,
    keystore_dir: &Path,
    device_binding_id: &str,
    state: &AppState,
) -> Result<SessionStatusDto, FrontendError> {
    let mut service = state.authorize_and_lock(RequiredAccess::Unlocked, None)?;
    require_unlocked_active_profile(&service, folder_name)?;
    if service
        .get_base_access_mode()
        .map_err(FrontendError::from)?
        == human_money_core::AccessMode::Full
    {
        return Err(FrontendError::from(human_money_core::Error::App(
            human_money_core::error::AppError::InsufficientAccessMode {
                required: human_money_core::AccessMode::Full.as_str().to_string(),
                current: human_money_core::AccessMode::DailyPay.as_str().to_string(),
            },
        )));
    }

    let (secret, attempt) =
        pin_keystore::begin_pin_attempt(keystore_dir, device_binding_id, folder_name, pin)
            .map_err(|err| {
                map_pin_attempt_error(err, &mut service, folder_name, keystore_dir, state, true)
            })?;

    let timeout_seconds = resolve_policy_session_timeout(state, &mut service, &secret);
    match service.unlock_secondary_session(&secret, timeout_seconds) {
        Ok(()) => {
            let _ = pin_keystore::reset_failed_attempts(keystore_dir, folder_name);
            state.touch_session_activity();
            let mut status = build_session_status(&service);
            if timeout_seconds == 0 {
                status.one_shot_grant = Some(state.issue_one_shot_pin_grant(&service, secret)?);
            } else {
                state.clear_one_shot_pin_grant();
                state.notify_sync_coordinator();
            }
            Ok(status)
        }
        Err(err) => Err(handle_pin_verification_failure(
            err,
            attempt,
            &mut service,
            folder_name,
            keystore_dir,
            state,
            true,
        )),
    }
}

#[tauri::command]
pub fn unlock_session_with_pin(
    pin: String,
    folder_name: Option<String>,
    state: tauri::State<AppState>,
    app: tauri::AppHandle,
) -> Result<SessionStatusDto, FrontendError> {
    let (keystore_dir, device_id) = resolve_pin_keystore_dir_and_device_id(&app)?;
    let resolved_folder = {
        let service = state.authorize_and_lock(RequiredAccess::Unlocked, None)?;
        resolve_explicit_or_active_folder(&service, folder_name.as_deref())?
    };
    unlock_session_with_pin_impl(&resolved_folder, &pin, &keystore_dir, &device_id, &state)
}

pub fn enable_profile_pin_impl(
    master_password: &str,
    pin: &str,
    scope_str: &str,
    folder_name: &str,
    keystore_dir: &Path,
    device_binding_id: &str,
    state: &AppState,
) -> Result<ProfilePinStatusDto, FrontendError> {
    let scope = pin_keystore::parse_scope(scope_str).map_err(FrontendError::from)?;
    pin_keystore::validate_pin_format(pin).map_err(|msg| FrontendError {
        code: "error.auth.invalidPinFormat".to_string(),
        message: msg,
        details: HashMap::new(),
    })?;

    // Verify active profile, Full access, & master password cleanly BEFORE mutating the device keystore
    let mut service = state.authorize_and_lock(RequiredAccess::Full, Some(master_password))?;
    require_unlocked_active_profile(&service, folder_name)?;
    let _ = service
        .get_profile_id_with_password(folder_name, master_password)
        .map_err(FrontendError::from)?;

    let previous_entry =
        pin_keystore::get_entry(keystore_dir, folder_name).map_err(FrontendError::from)?;
    let secret = pin_keystore::create_and_store_pepper(
        keystore_dir,
        device_binding_id,
        folder_name,
        pin,
        scope,
    )
    .map_err(FrontendError::from)?;

    if let Err(err) = service.enable_secondary_auth(master_password, &secret, scope) {
        let _ = pin_keystore::restore_entry(keystore_dir, folder_name, previous_entry);
        return Err(FrontendError::from(err));
    }
    if let Some(prev_alias) = previous_entry
        .as_ref()
        .and_then(|e| e.biometric_alias().map(str::to_string))
    {
        crate::biometric::wipe_key(None, &prev_alias);
    }
    state.clear_one_shot_pin_grant();

    Ok(ProfilePinStatusDto {
        enabled: true,
        method: "pin".to_string(),
        biometric_available: false,
        scope: Some(pin_keystore::scope_to_str(scope).to_string()),
        failed_attempts: 0,
        max_attempts: MAX_PIN_ATTEMPTS,
        remaining_attempts: MAX_PIN_ATTEMPTS,
        password_check_due: false,
    })
}

#[tauri::command]
pub fn enable_profile_pin(
    master_password: String,
    pin: String,
    scope: String,
    folder_name: Option<String>,
    state: tauri::State<AppState>,
    app: tauri::AppHandle,
) -> Result<ProfilePinStatusDto, FrontendError> {
    let (keystore_dir, device_id) = resolve_pin_keystore_dir_and_device_id(&app)?;
    let resolved_folder = {
        let service = state
            .service
            .lock()
            .map_err(|_| FrontendError::from("Wallet service unavailable".to_string()))?;
        resolve_explicit_or_active_folder(&service, folder_name.as_deref())?
    };
    let res = enable_profile_pin_impl(
        &master_password,
        &pin,
        &scope,
        &resolved_folder,
        &keystore_dir,
        &device_id,
        &state,
    )?;
    crate::biometric::wipe_key(
        Some(&app),
        &pin_keystore::biometric_key_alias(&resolved_folder),
    );
    let biometric_available = crate::biometric::BiometricBackend::is_available(
        &crate::biometric::SystemBiometricBackend::new(Some(&app)),
    );
    Ok(ProfilePinStatusDto {
        biometric_available,
        ..res
    })
}

pub fn disable_profile_pin_impl(
    master_password: &str,
    folder_name: &str,
    keystore_dir: &Path,
    state: &AppState,
) -> Result<SessionStatusDto, FrontendError> {
    let mut service = state
        .service
        .lock()
        .map_err(|_| FrontendError::from("Wallet service unavailable".to_string()))?;
    require_unlocked_active_profile(&service, folder_name)?;
    service
        .disable_secondary_auth(master_password)
        .map_err(FrontendError::from)?;
    let backend = crate::biometric::SystemBiometricBackend::new(None);
    pin_keystore::wipe_daily_auth_for_profile(&backend, keystore_dir, folder_name, Some(state));
    Ok(build_session_status(&service))
}

#[tauri::command]
pub fn disable_profile_pin(
    master_password: String,
    folder_name: Option<String>,
    state: tauri::State<AppState>,
    app: tauri::AppHandle,
) -> Result<SessionStatusDto, FrontendError> {
    let keystore_dir = app
        .path()
        .app_config_dir()
        .map_err(|e| FrontendError::from(e.to_string()))?;
    let resolved_folder = {
        let service = state
            .service
            .lock()
            .map_err(|_| FrontendError::from("Wallet service unavailable".to_string()))?;
        resolve_explicit_or_active_folder(&service, folder_name.as_deref())?
    };
    let res = disable_profile_pin_impl(&master_password, &resolved_folder, &keystore_dir, &state)?;
    crate::biometric::wipe_key(
        Some(&app),
        &pin_keystore::biometric_key_alias(&resolved_folder),
    );
    Ok(res)
}

#[allow(clippy::too_many_arguments)]
pub fn login_with_pin_impl(
    folder_name: &str,
    pin: &str,
    cleanup_on_login: bool,
    local_instance_id: String,
    keystore_dir: &Path,
    device_binding_id: &str,
    state: &AppState,
    app: Option<&tauri::AppHandle>,
) -> Result<String, FrontendError> {
    let pending_lock = state.acquire_profile_lock(folder_name)?;
    let mut service = state.lock_service()?;
    let (secret, attempt) =
        pin_keystore::begin_pin_attempt(keystore_dir, device_binding_id, folder_name, pin)
            .map_err(|err| {
                map_pin_attempt_error(err, &mut service, folder_name, keystore_dir, state, false)
            })?;

    match service.login_with_secondary(folder_name, &secret, cleanup_on_login, local_instance_id) {
        Ok(mode) => {
            let _ = pin_keystore::record_daily_login_success(keystore_dir, folder_name);
            let user_id = service
                .with_wallet_and_identity(|_, id| id.user_id.clone())
                .ok();
            if let Some(app_handle) = app {
                if let Err(e) = record_profile_metadata(app_handle, folder_name, user_id) {
                    error!("Failed to update profile metadata: {}", e);
                }
            }

            if let Err(err) = state
                .initialize_profile_session_with_secondary(&mut service, &secret)
                .map_err(FrontendError::from)
            {
                state.rollback_failed_session(&mut service);
                return Err(err);
            }
            let session = match state.session_token_for_service(&service) {
                Ok(s) => s,
                Err(err) => {
                    state.rollback_failed_session(&mut service);
                    return Err(err);
                }
            };
            state.commit_profile_lock(pending_lock);
            drop(service);

            if let Some(app_handle) = app {
                crate::services::common::spawn_pending_l2_reconciliation(
                    app_handle, session, &secret,
                );
            }

            Ok(mode.as_str().to_string())
        }
        Err(err) => Err(handle_pin_verification_failure(
            err,
            attempt,
            &mut service,
            folder_name,
            keystore_dir,
            state,
            false,
        )),
    }
}

#[tauri::command]
pub fn login_with_pin(
    folder_name: String,
    pin: String,
    cleanup_on_login: bool,
    local_instance_id: String,
    state: tauri::State<AppState>,
    app: tauri::AppHandle,
) -> Result<String, FrontendError> {
    info!("Attempting PIN login...");
    let (keystore_dir, device_id) = resolve_pin_keystore_dir_and_device_id(&app)?;
    login_with_pin_impl(
        &folder_name,
        &pin,
        cleanup_on_login,
        local_instance_id,
        &keystore_dir,
        &device_id,
        &state,
        Some(&app),
    )
}

pub fn elevate_session_with_password_impl(
    master_password: &str,
    state: &AppState,
) -> Result<SessionStatusDto, FrontendError> {
    let mut service = state.authorize_and_lock(RequiredAccess::Unlocked, None)?;
    // Fail-closed: if cached security policy is absent, do not elevate with a non-zero cache timeout.
    let timeout_seconds = state
        .get_cached_security_policy()
        .map(|p| p.session_timeout_seconds)
        .unwrap_or(0);
    service
        .elevate_session(master_password, timeout_seconds)
        .map_err(FrontendError::from)?;
    state.clear_one_shot_pin_grant();
    state.touch_session_activity();
    if timeout_seconds > 0 {
        state.notify_sync_coordinator();
    }
    Ok(build_session_status(&service))
}

#[tauri::command]
pub fn elevate_session_with_password(
    master_password: String,
    state: tauri::State<AppState>,
    app: tauri::AppHandle,
) -> Result<SessionStatusDto, FrontendError> {
    let status = elevate_session_with_password_impl(&master_password, &state)?;
    on_active_profile_master_password_verified(&state, &app);
    Ok(status)
}

#[derive(serde::Serialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ChangePasswordResultDto {
    pub session_status: SessionStatusDto,
    pub pin_was_reset: bool,
}

pub fn change_profile_password_impl(
    old_password: &str,
    new_password: &str,
    folder_name: &str,
    keystore_dir: &Path,
    state: &AppState,
) -> Result<ChangePasswordResultDto, FrontendError> {
    let mut service = state
        .service
        .lock()
        .map_err(|_| FrontendError::from("Wallet service unavailable".to_string()))?;
    require_unlocked_active_profile(&service, folder_name)?;

    let had_pin = service
        .has_secondary_auth(folder_name)
        .map_err(FrontendError::from)?
        || pin_keystore::get_entry(keystore_dir, folder_name)
            .map_err(FrontendError::from)?
            .is_some();

    match service.change_password(old_password, new_password) {
        Ok(()) => {
            let backend = crate::biometric::SystemBiometricBackend::new(None);
            pin_keystore::wipe_daily_auth_for_profile(
                &backend,
                keystore_dir,
                folder_name,
                Some(state),
            );
            if service.is_session_active() {
                state.notify_sync_coordinator();
            }
            Ok(ChangePasswordResultDto {
                session_status: build_session_status(&service),
                pin_was_reset: had_pin,
            })
        }
        Err(err) => {
            if matches!(err, human_money_core::Error::UncertainOutcome { .. }) {
                let backend = crate::biometric::SystemBiometricBackend::new(None);
                pin_keystore::wipe_daily_auth_for_profile(
                    &backend,
                    keystore_dir,
                    folder_name,
                    Some(state),
                );
            }
            Err(FrontendError::from(err))
        }
    }
}

#[tauri::command]
pub fn change_profile_password(
    old_password: String,
    new_password: String,
    folder_name: Option<String>,
    state: tauri::State<AppState>,
    app: tauri::AppHandle,
) -> Result<ChangePasswordResultDto, FrontendError> {
    let keystore_dir = app
        .path()
        .app_config_dir()
        .map_err(|e| FrontendError::from(e.to_string()))?;
    let resolved_folder = {
        let service = state
            .service
            .lock()
            .map_err(|_| FrontendError::from("Wallet service unavailable".to_string()))?;
        resolve_explicit_or_active_folder(&service, folder_name.as_deref())?
    };
    let res = change_profile_password_impl(
        &old_password,
        &new_password,
        &resolved_folder,
        &keystore_dir,
        &state,
    );
    if res.is_ok()
        || matches!(
            res.as_ref().err(),
            Some(e) if e.code.contains("uncertain") || e.message.contains("Uncertain")
        )
    {
        crate::biometric::wipe_key(
            Some(&app),
            &pin_keystore::biometric_key_alias(&resolved_folder),
        );
    }
    res
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfirmedMnemonicWord {
    pub index: usize,
    pub word: String,
}

fn verify_confirmed_mnemonic_words(
    phrase: &str,
    confirmed: &[ConfirmedMnemonicWord],
) -> Result<(), FrontendError> {
    let words: Vec<String> = phrase
        .split_whitespace()
        .map(|w| w.trim().to_lowercase())
        .collect();
    if confirmed.len() != 3 || words.len() < 12 {
        return Err(FrontendError::with_code(
            "error.auth.mnemonicConfirmationMismatch",
            "Confirmed recovery words do not match.".to_string(),
        ));
    }
    let mut seen = std::collections::HashSet::new();
    for item in confirmed {
        if item.index == 0 || item.index > words.len() || !seen.insert(item.index) {
            return Err(FrontendError::with_code(
                "error.auth.mnemonicConfirmationMismatch",
                "Confirmed recovery words do not match.".to_string(),
            ));
        }
        let candidate = item.word.trim().to_lowercase();
        if candidate.is_empty() || candidate != words[item.index - 1] {
            return Err(FrontendError::with_code(
                "error.auth.mnemonicConfirmationMismatch",
                "Confirmed recovery words do not match.".to_string(),
            ));
        }
    }
    Ok(())
}

pub fn purge_retained_mnemonic_impl(
    master_password: &str,
    confirmed_words: &[ConfirmedMnemonicWord],
    state: &AppState,
) -> Result<bool, FrontendError> {
    let mut service = state.authorize_and_lock(RequiredAccess::Full, Some(master_password))?;
    let exported = service
        .export_mnemonic(master_password)
        .map_err(FrontendError::from)?;
    let Some((phrase, _, _)) = exported else {
        return Ok(false);
    };
    let phrase = zeroize::Zeroizing::new(phrase);
    verify_confirmed_mnemonic_words(&phrase, confirmed_words)?;
    service
        .purge_retained_mnemonic(master_password)
        .map_err(FrontendError::from)
}

#[tauri::command]
pub fn purge_retained_mnemonic(
    master_password: String,
    confirmed_words: Vec<ConfirmedMnemonicWord>,
    state: tauri::State<AppState>,
) -> Result<bool, FrontendError> {
    purge_retained_mnemonic_impl(&master_password, &confirmed_words, &state)
}

fn map_biometric_error(
    err: crate::biometric::BiometricError,
    backend: &dyn crate::biometric::BiometricBackend,
    service: &mut human_money_core::app_service::AppService,
    folder_name: &str,
    keystore_dir: &Path,
    state: &AppState,
    lock_active_session: bool,
) -> FrontendError {
    match err {
        crate::biometric::BiometricError::Unavailable => FrontendError::with_code(
            "error.auth.biometricUnavailable",
            "Biometric authentication is not available on this device.".to_string(),
        ),
        crate::biometric::BiometricError::Cancelled { .. } => FrontendError::with_code(
            "error.auth.biometricCancelled",
            "Biometric authentication was cancelled.".to_string(),
        ),
        crate::biometric::BiometricError::Invalidated => {
            let _ = service.wipe_secondary_auth_slot(folder_name);
            pin_keystore::wipe_daily_auth_for_profile(
                backend,
                keystore_dir,
                folder_name,
                lock_active_session.then_some(state),
            );
            if lock_active_session {
                service.lock_session();
            }
            FrontendError::with_code(
                "error.auth.biometricInvalidated",
                "System biometrics changed. Please sign in with your master password.".to_string(),
            )
        }
        crate::biometric::BiometricError::Lockout => {
            let _ = service.wipe_secondary_auth_slot(folder_name);
            pin_keystore::wipe_daily_auth_for_profile(
                backend,
                keystore_dir,
                folder_name,
                lock_active_session.then_some(state),
            );
            if lock_active_session {
                service.lock_session();
            }
            FrontendError::with_code(
                "error.auth.biometricWipedLockout",
                "Biometric unlock disabled after too many failed attempts. Please sign in with your master password.".to_string(),
            )
        }
        crate::biometric::BiometricError::Failed(msg) => {
            FrontendError::with_code("error.auth.biometricFailed", msg)
        }
    }
}

fn build_prompt_text(
    title: Option<String>,
    subtitle: Option<String>,
    negative_text: Option<String>,
) -> crate::biometric::BiometricPromptText {
    let defaults = crate::biometric::BiometricPromptText::default();
    crate::biometric::BiometricPromptText {
        title: title
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(defaults.title),
        subtitle: subtitle
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(defaults.subtitle),
        negative_text: negative_text
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(defaults.negative_text),
    }
}

pub fn enable_profile_biometric_impl(
    master_password: &str,
    folder_name: &str,
    keystore_dir: &Path,
    prompt: &crate::biometric::BiometricPromptText,
    backend: &dyn crate::biometric::BiometricBackend,
    state: &AppState,
) -> Result<ProfilePinStatusDto, FrontendError> {
    if !backend.is_available() {
        return Err(FrontendError::with_code(
            "error.auth.biometricUnavailable",
            "Biometric authentication is not available on this device.".to_string(),
        ));
    }

    // Freshly verify master password & active profile BEFORE showing the biometric prompt.
    {
        let service = state.authorize_and_lock(RequiredAccess::Full, Some(master_password))?;
        require_unlocked_active_profile(&service, folder_name)?;
        let _ = service
            .get_profile_id_with_password(folder_name, master_password)
            .map_err(FrontendError::from)?;
    }

    let mut secret_bytes = zeroize::Zeroizing::new([0u8; 32]);
    rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, secret_bytes.as_mut());
    let secret_hex = crate::biometric::secret_bytes_to_hex(secret_bytes.as_ref());
    let alias = pin_keystore::biometric_key_alias(folder_name);

    let enrolled = backend
        .enroll_secret(&alias, secret_bytes.as_ref(), prompt)
        .map_err(|err| match err {
            crate::biometric::BiometricError::Cancelled { .. } => FrontendError::with_code(
                "error.auth.biometricCancelled",
                "Biometric enrollment was cancelled.".to_string(),
            ),
            crate::biometric::BiometricError::Unavailable => FrontendError::with_code(
                "error.auth.biometricUnavailable",
                "Biometric authentication is not available on this device.".to_string(),
            ),
            other => FrontendError::with_code("error.auth.biometricFailed", other.to_string()),
        })?;

    let mut service = match state.authorize_and_lock(RequiredAccess::Full, Some(master_password)) {
        Ok(s) => s,
        Err(err) => {
            backend.wipe_key(&alias);
            return Err(err);
        }
    };
    if let Err(err) = require_unlocked_active_profile(&service, folder_name) {
        backend.wipe_key(&alias);
        return Err(err);
    }

    let previous_entry = pin_keystore::get_entry(keystore_dir, folder_name).map_err(|err| {
        backend.wipe_key(&alias);
        FrontendError::from(err)
    })?;
    if let Err(err) = service.enable_secondary_auth(
        master_password,
        &secret_hex,
        human_money_core::SecondaryScope::DailyPay,
    ) {
        backend.wipe_key(&alias);
        return Err(FrontendError::from(err));
    }
    if let Err(err) = pin_keystore::store_biometric_entry(
        keystore_dir,
        folder_name,
        alias.clone(),
        enrolled.iv_b64,
        enrolled.ciphertext_b64,
        human_money_core::SecondaryScope::DailyPay,
    ) {
        let _ = pin_keystore::restore_entry(keystore_dir, folder_name, previous_entry);
        let _ = service.disable_secondary_auth(master_password);
        backend.wipe_key(&alias);
        return Err(FrontendError::from(err));
    }
    state.clear_one_shot_pin_grant();

    Ok(ProfilePinStatusDto {
        enabled: true,
        method: "biometric".to_string(),
        biometric_available: true,
        scope: Some("dailyPay".to_string()),
        failed_attempts: 0,
        max_attempts: MAX_PIN_ATTEMPTS,
        remaining_attempts: MAX_PIN_ATTEMPTS,
        password_check_due: false,
    })
}

#[tauri::command]
pub async fn enable_profile_biometric(
    master_password: String,
    folder_name: Option<String>,
    prompt_title: Option<String>,
    prompt_subtitle: Option<String>,
    prompt_negative: Option<String>,
    app: tauri::AppHandle,
) -> Result<ProfilePinStatusDto, FrontendError> {
    let keystore_dir = app
        .path()
        .app_config_dir()
        .map_err(|e| FrontendError::from(e.to_string()))?;
    let prompt = build_prompt_text(prompt_title, prompt_subtitle, prompt_negative);
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let resolved_folder = {
            let service = state
                .service
                .lock()
                .map_err(|_| FrontendError::from("Wallet service unavailable".to_string()))?;
            resolve_explicit_or_active_folder(&service, folder_name.as_deref())?
        };
        let backend = crate::biometric::SystemBiometricBackend::new(Some(&app));
        enable_profile_biometric_impl(
            &master_password,
            &resolved_folder,
            &keystore_dir,
            &prompt,
            &backend,
            &state,
        )
    })
    .await
    .map_err(|e| FrontendError::from(format!("Biometric task failed: {e}")))?
}

pub fn disable_profile_biometric_impl(
    master_password: &str,
    folder_name: &str,
    keystore_dir: &Path,
    backend: &dyn crate::biometric::BiometricBackend,
    state: &AppState,
) -> Result<SessionStatusDto, FrontendError> {
    let mut service = state
        .service
        .lock()
        .map_err(|_| FrontendError::from("Wallet service unavailable".to_string()))?;
    require_unlocked_active_profile(&service, folder_name)?;
    service
        .disable_secondary_auth(master_password)
        .map_err(FrontendError::from)?;
    pin_keystore::wipe_daily_auth_for_profile(backend, keystore_dir, folder_name, Some(state));
    Ok(build_session_status(&service))
}

#[tauri::command]
pub fn disable_profile_biometric(
    master_password: String,
    folder_name: Option<String>,
    state: tauri::State<AppState>,
    app: tauri::AppHandle,
) -> Result<SessionStatusDto, FrontendError> {
    let keystore_dir = app
        .path()
        .app_config_dir()
        .map_err(|e| FrontendError::from(e.to_string()))?;
    let resolved_folder = {
        let service = state
            .service
            .lock()
            .map_err(|_| FrontendError::from("Wallet service unavailable".to_string()))?;
        resolve_explicit_or_active_folder(&service, folder_name.as_deref())?
    };
    let backend = crate::biometric::SystemBiometricBackend::new(Some(&app));
    disable_profile_biometric_impl(
        &master_password,
        &resolved_folder,
        &keystore_dir,
        &backend,
        &state,
    )
}

fn handle_biometric_verification_failure(
    err: human_money_core::Error,
    backend: &dyn crate::biometric::BiometricBackend,
    service: &mut human_money_core::app_service::AppService,
    folder_name: &str,
    keystore_dir: &Path,
    state: &AppState,
    lock_active_session: bool,
) -> FrontendError {
    let is_auth_failure = matches!(
        err,
        human_money_core::Error::Storage(
            human_money_core::error::StorageError::AuthenticationFailed
                | human_money_core::error::StorageError::EmptyPassword
        )
    );
    if !is_auth_failure {
        return FrontendError::from(err);
    }
    map_biometric_error(
        crate::biometric::BiometricError::Invalidated,
        backend,
        service,
        folder_name,
        keystore_dir,
        state,
        lock_active_session,
    )
}

/// Single biometric unwrap pipeline shared by login and session unlock:
/// checks stored strike count before launching the native prompt, persists
/// genuine strikes reported on cancel without touching the counter on pure
/// cancel (0), wipes everything symmetrically at `MAX_PIN_ATTEMPTS`, and avoids
/// any synthetic post-success +1/-1 adjustment.
fn unwrap_biometric_secret_with_strikes(
    folder_name: &str,
    keystore_dir: &Path,
    prompt: &crate::biometric::BiometricPromptText,
    backend: &dyn crate::biometric::BiometricBackend,
    state: &AppState,
    lock_active_session: bool,
) -> Result<zeroize::Zeroizing<String>, FrontendError> {
    let entry = pin_keystore::get_entry(keystore_dir, folder_name).map_err(FrontendError::from)?;
    let Some(pin_keystore::PinKeystoreEntry::Biometric {
        key_alias,
        iv_b64,
        ciphertext_b64,
        failed_attempts,
        ..
    }) = entry
    else {
        return Err(FrontendError::with_code(
            "error.auth.biometricUnavailable",
            "Biometric unlock is not enabled for this profile on this device.".to_string(),
        ));
    };

    let map_with_lock = |err: crate::biometric::BiometricError| -> Result<FrontendError, FrontendError> {
        let mut service = if lock_active_session {
            state.authorize_and_lock(RequiredAccess::Unlocked, None)?
        } else {
            state.lock_service()?
        };
        Ok(map_biometric_error(
            err,
            backend,
            &mut service,
            folder_name,
            keystore_dir,
            state,
            lock_active_session,
        ))
    };

    if failed_attempts >= MAX_PIN_ATTEMPTS {
        return Err(map_with_lock(crate::biometric::BiometricError::Lockout)?);
    }

    let secret_bytes = match backend.unwrap_secret(
        &key_alias,
        &iv_b64,
        &ciphertext_b64,
        prompt,
        failed_attempts,
        MAX_PIN_ATTEMPTS,
    ) {
        Ok(b) => b,
        Err(crate::biometric::BiometricError::Cancelled {
            failed_attempts: reported,
        }) => {
            if reported > 0 {
                let synced = pin_keystore::sync_biometric_failed_attempts(
                    keystore_dir,
                    folder_name,
                    reported,
                )
                .map_err(FrontendError::from)?;
                if synced >= MAX_PIN_ATTEMPTS {
                    return Err(map_with_lock(crate::biometric::BiometricError::Lockout)?);
                }
            }
            return Err(FrontendError::with_code(
                "error.auth.biometricCancelled",
                "Biometric authentication was cancelled.".to_string(),
            ));
        }
        Err(err) => {
            return Err(map_with_lock(err)?);
        }
    };

    Ok(crate::biometric::secret_bytes_to_hex(
        secret_bytes.as_slice(),
    ))
}

#[allow(clippy::too_many_arguments)]
pub fn login_with_biometric_impl(
    folder_name: &str,
    cleanup_on_login: bool,
    local_instance_id: String,
    keystore_dir: &Path,
    prompt: &crate::biometric::BiometricPromptText,
    backend: &dyn crate::biometric::BiometricBackend,
    state: &AppState,
    app: Option<&tauri::AppHandle>,
) -> Result<String, FrontendError> {
    let secret_hex = unwrap_biometric_secret_with_strikes(
        folder_name,
        keystore_dir,
        prompt,
        backend,
        state,
        false,
    )?;

    let pending_lock = state.acquire_profile_lock(folder_name)?;
    let mut service = state.lock_service()?;

    match service.login_with_secondary(
        folder_name,
        &secret_hex,
        cleanup_on_login,
        local_instance_id,
    ) {
        Ok(mode) => {
            let _ = pin_keystore::record_daily_login_success(keystore_dir, folder_name);
            let user_id = service
                .with_wallet_and_identity(|_, id| id.user_id.clone())
                .ok();
            if let Some(app_handle) = app {
                if let Err(e) = record_profile_metadata(app_handle, folder_name, user_id) {
                    error!("Failed to update profile metadata: {}", e);
                }
            }
            if let Err(err) = state
                .initialize_profile_session_with_secondary(&mut service, &secret_hex)
                .map_err(FrontendError::from)
            {
                state.rollback_failed_session(&mut service);
                return Err(err);
            }
            let session = match state.session_token_for_service(&service) {
                Ok(s) => s,
                Err(err) => {
                    state.rollback_failed_session(&mut service);
                    return Err(err);
                }
            };
            state.commit_profile_lock(pending_lock);
            drop(service);
            if let Some(app_handle) = app {
                crate::services::common::spawn_pending_l2_reconciliation(
                    app_handle,
                    session,
                    &secret_hex,
                );
            }
            Ok(mode.as_str().to_string())
        }
        Err(err) => Err(handle_biometric_verification_failure(
            err,
            backend,
            &mut service,
            folder_name,
            keystore_dir,
            state,
            false,
        )),
    }
}

#[tauri::command]
pub async fn login_with_biometric(
    folder_name: String,
    cleanup_on_login: bool,
    local_instance_id: String,
    prompt_title: Option<String>,
    prompt_subtitle: Option<String>,
    prompt_negative: Option<String>,
    app: tauri::AppHandle,
) -> Result<String, FrontendError> {
    let keystore_dir = app
        .path()
        .app_config_dir()
        .map_err(|e| FrontendError::from(e.to_string()))?;
    let prompt = build_prompt_text(prompt_title, prompt_subtitle, prompt_negative);
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let backend = crate::biometric::SystemBiometricBackend::new(Some(&app));
        login_with_biometric_impl(
            &folder_name,
            cleanup_on_login,
            local_instance_id,
            &keystore_dir,
            &prompt,
            &backend,
            &state,
            Some(&app),
        )
    })
    .await
    .map_err(|e| FrontendError::from(format!("Biometric login task failed: {e}")))?
}

pub fn unlock_session_with_biometric_impl(
    folder_name: &str,
    keystore_dir: &Path,
    prompt: &crate::biometric::BiometricPromptText,
    backend: &dyn crate::biometric::BiometricBackend,
    state: &AppState,
) -> Result<SessionStatusDto, FrontendError> {
    {
        let service = state.authorize_and_lock(RequiredAccess::Unlocked, None)?;
        require_unlocked_active_profile(&service, folder_name)?;
        if service
            .get_base_access_mode()
            .map_err(FrontendError::from)?
            == human_money_core::AccessMode::Full
        {
            return Err(FrontendError::from(human_money_core::Error::App(
                human_money_core::error::AppError::InsufficientAccessMode {
                    required: human_money_core::AccessMode::Full.as_str().to_string(),
                    current: human_money_core::AccessMode::DailyPay.as_str().to_string(),
                },
            )));
        }
    }

    let secret_hex = unwrap_biometric_secret_with_strikes(
        folder_name,
        keystore_dir,
        prompt,
        backend,
        state,
        true,
    )?;

    let mut service = state.authorize_and_lock(RequiredAccess::Unlocked, None)?;
    require_unlocked_active_profile(&service, folder_name)?;

    let timeout_seconds = resolve_policy_session_timeout(state, &mut service, &secret_hex);
    match service.unlock_secondary_session(&secret_hex, timeout_seconds) {
        Ok(()) => {
            let _ = pin_keystore::reset_failed_attempts(keystore_dir, folder_name);
            state.touch_session_activity();
            let mut status = build_session_status(&service);
            if timeout_seconds == 0 {
                status.one_shot_grant = Some(state.issue_one_shot_pin_grant(&service, secret_hex)?);
            } else {
                state.clear_one_shot_pin_grant();
                state.notify_sync_coordinator();
            }
            Ok(status)
        }
        Err(err) => Err(handle_biometric_verification_failure(
            err,
            backend,
            &mut service,
            folder_name,
            keystore_dir,
            state,
            true,
        )),
    }
}

#[tauri::command]
pub async fn unlock_session_with_biometric(
    folder_name: Option<String>,
    prompt_title: Option<String>,
    prompt_subtitle: Option<String>,
    prompt_negative: Option<String>,
    app: tauri::AppHandle,
) -> Result<SessionStatusDto, FrontendError> {
    let keystore_dir = app
        .path()
        .app_config_dir()
        .map_err(|e| FrontendError::from(e.to_string()))?;
    let prompt = build_prompt_text(prompt_title, prompt_subtitle, prompt_negative);
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let resolved_folder = {
            let service = state.authorize_and_lock(RequiredAccess::Unlocked, None)?;
            resolve_explicit_or_active_folder(&service, folder_name.as_deref())?
        };
        let backend = crate::biometric::SystemBiometricBackend::new(Some(&app));
        unlock_session_with_biometric_impl(
            &resolved_folder,
            &keystore_dir,
            &prompt,
            &backend,
            &state,
        )
    })
    .await
    .map_err(|e| FrontendError::from(format!("Biometric unlock task failed: {e}")))?
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::fs_helpers::ProfileMetadata;

    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn new(test_name: &str) -> Self {
            Self(crate::test_support::temp_test_dir(test_name))
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            if let Err(err) = std::fs::remove_dir_all(&self.0) {
                eprintln!(
                    "TempDirGuard cleanup failed for {}: {}",
                    self.0.display(),
                    err
                );
            }
        }
    }

    struct PinTestEnv {
        _guard: TempDirGuard,
        dir: PathBuf,
        keystore_dir: PathBuf,
        app_state: AppState,
        folder: String,
        master_pw: &'static str,
    }

    fn setup_pin_test_profile(
        test_name: &str,
        retain_mnemonic: bool,
        device_id: &str,
    ) -> PinTestEnv {
        use human_money_core::app_service::AppService;
        use human_money_core::services::mnemonic::MnemonicLanguage;

        let dir = crate::test_support::temp_test_dir(test_name);
        let wallet_dir = dir.join("wallet_data");
        let keystore_dir = dir.join("keystore");
        std::fs::create_dir_all(&wallet_dir).unwrap();

        let master_pw = "MasterPass-Strong-2026!";
        let mut service = AppService::new(&wallet_dir).unwrap();
        let mnemonic = AppService::generate_mnemonic(12, MnemonicLanguage::English).unwrap();
        service
            .create_profile(
                "Pin Tester",
                &mnemonic,
                None,
                master_pw,
                MnemonicLanguage::English,
                device_id.to_string(),
                retain_mnemonic,
                human_money_core::ProfileCreationOrigin::Fresh,
            )
            .unwrap();
        let folder = service.list_profiles().unwrap()[0].folder_name.clone();
        PinTestEnv {
            _guard: TempDirGuard(dir.clone()),
            dir,
            keystore_dir,
            app_state: AppState::new(service),
            folder,
            master_pw,
        }
    }

    #[test]
    fn test_login_ipc_parsing() {
        // Invariant: malformed JSON triggers a syntax error while valid login JSON parses all camelCase fields.
        let invalid_json = "{ invalid json }";
        let err = serde_json::from_str::<serde_json::Value>(invalid_json)
            .expect_err("Malformed JSON should fail to parse");
        assert!(err.is_syntax(), "expected JSON syntax error, got: {}", err);

        let valid_json = r#"{
            "folderName": "test_profile",
            "password": "test_password",
            "cleanupOnLogin": true,
            "localInstanceId": "test-instance-123"
        }"#;
        let parsed: serde_json::Value =
            serde_json::from_str(valid_json).expect("Valid JSON should parse successfully");
        assert_eq!(parsed["folderName"], "test_profile");
        assert_eq!(parsed["cleanupOnLogin"], true);
    }

    #[test]
    fn test_profile_metadata_serialization() {
        // Invariant: ProfileMetadata JSON roundtrips cleanly without losing timestamps.
        let metadata = ProfileMetadata {
            last_used: Utc::now().to_rfc3339(),
            user_id: None,
        };

        let serialized =
            serde_json::to_string(&metadata).expect("ProfileMetadata should serialize");
        let deserialized: ProfileMetadata =
            serde_json::from_str(&serialized).expect("ProfileMetadata should deserialize");
        assert_eq!(deserialized.last_used, metadata.last_used);
        assert_eq!(deserialized.user_id, metadata.user_id);
    }

    #[test]
    fn test_profile_info_serialization() {
        // Invariant: ProfileInfo preserves profile metadata fields across JSON roundtrips.
        let profile_info = ProfileInfo {
            profile_name: "Test Profile".to_string(),
            folder_name: "test_folder".to_string(),
            last_used: Some(Utc::now().to_rfc3339()),
            user_id: Some("did:key:z6MkTest".to_string()),
        };

        let serialized =
            serde_json::to_string(&profile_info).expect("ProfileInfo should serialize");
        let deserialized: ProfileInfo =
            serde_json::from_str(&serialized).expect("ProfileInfo should deserialize");
        assert_eq!(deserialized.profile_name, "Test Profile");
        assert_eq!(deserialized.folder_name, "test_folder");
        assert_eq!(deserialized.user_id.as_deref(), Some("did:key:z6MkTest"));
    }

    #[test]
    fn test_logout_clears_all_caches() {
        // Invariant: clear_all_caches resets active profile cache container and all typed cache slots.
        use human_money_core::app_service::AppService;

        let service = AppService::new(&PathBuf::from("/tmp")).unwrap();
        let state = AppState::new(service);
        state.set_cached_history(Some(vec![]));
        state.set_cached_events(Some(vec![]));
        state.set_cached_contacts(Some(Default::default()));
        state.set_cached_ui_preferences(Some(UiPreferences::default()));
        state.set_cached_security_policy(Some(SecurityPolicy::default()));
        state.set_cached_internal_lifecycle(Some(InternalLifecycleState::default()));

        state.clear_all_caches();

        assert!(state.profile_caches.lock().unwrap().is_none());
        assert!(state.cache_history().is_none());
        assert!(state.cache_events().is_none());
        assert!(state.cache_contacts().is_none());
        assert!(state.cache_ui_preferences().is_none());
        assert!(state.cache_security_policy().is_none());
        assert!(state.cache_internal_lifecycle().is_none());
    }

    #[test]
    fn test_sysinfo_processes() {
        // Invariant: sysinfo discovers the live current PID after process refresh.
        use sysinfo::{Pid, System};
        let mut s = System::new();
        s.refresh_processes();
        let current_pid = std::process::id();
        let proc = s
            .process(Pid::from_u32(current_pid))
            .expect("Current process should be found in refreshed processes");
        assert_eq!(proc.pid().as_u32(), current_pid);
    }

    #[test]
    fn test_pin_enable_validation_rejects_short_pin_and_unknown_scope() {
        // Invariant: PIN enable enforces 6-8 digit format and DailyPay-only scope, and Full sessions block PIN unlock.
        let env = setup_pin_test_profile("pin_enable_validation", true, "dev-pin-1");

        let short_err = enable_profile_pin_impl(
            env.master_pw,
            "1234",
            "dailyPay",
            &env.folder,
            &env.keystore_dir,
            "dev-pin-1",
            &env.app_state,
        )
        .unwrap_err();
        assert_eq!(short_err.code, "error.auth.invalidPinFormat");
        assert!(
            short_err.message.contains("6 to 8 digits"),
            "unexpected PIN format error: {:?}",
            short_err
        );

        let scope_err = enable_profile_pin_impl(
            env.master_pw,
            "246810",
            "receiveOnly",
            &env.folder,
            &env.keystore_dir,
            "dev-pin-1",
            &env.app_state,
        )
        .unwrap_err();
        assert!(
            scope_err
                .message
                .contains("Unsupported PIN scope: receiveOnly"),
            "unexpected scope error: {:?}",
            scope_err
        );

        let status = enable_profile_pin_impl(
            env.master_pw,
            "246810",
            "dailyPay",
            &env.folder,
            &env.keystore_dir,
            "dev-pin-1",
            &env.app_state,
        )
        .unwrap();
        assert!(status.enabled);
        assert_eq!(status.scope.as_deref(), Some("dailyPay"));
        assert_eq!(status.remaining_attempts, 5);

        let full_pin_err = unlock_session_with_pin_impl(
            &env.folder,
            "000000",
            &env.keystore_dir,
            "dev-pin-1",
            &env.app_state,
        )
        .unwrap_err();
        assert_eq!(full_pin_err.code, "error.auth.insufficientAccessMode");
        let after_err =
            get_profile_pin_status_impl(&env.folder, &env.keystore_dir, &env.app_state).unwrap();
        assert!(after_err.enabled);
        assert_eq!(after_err.failed_attempts, 0);
        assert_eq!(after_err.remaining_attempts, 5);
    }

    #[test]
    fn test_pin_login_daily_pay_session_elevation_and_timeout_modes() {
        // Invariant: PIN login starts in DailyPay, elevates fail-closed on timeout=0 or timed Full on timeout>0, and re-unlocks appropriately.
        let env = setup_pin_test_profile("pin_session_elevation", true, "dev-pin-1");
        enable_profile_pin_impl(
            env.master_pw,
            "246810",
            "dailyPay",
            &env.folder,
            &env.keystore_dir,
            "dev-pin-1",
            &env.app_state,
        )
        .unwrap();

        env.app_state.service.lock().unwrap().logout();
        let mode = login_with_pin_impl(
            &env.folder,
            "246810",
            false,
            "dev-pin-1".into(),
            &env.keystore_dir,
            "dev-pin-1",
            &env.app_state,
            None,
        )
        .unwrap();
        assert_eq!(mode, "dailyPay");
        let st = get_session_status_impl(&env.app_state).unwrap();
        assert!(st.is_unlocked);
        assert_eq!(st.access_mode, "dailyPay");
        assert_eq!(st.base_access_mode, "dailyPay");

        env.app_state.set_cached_security_policy(None);
        let fail_closed =
            elevate_session_with_password_impl(env.master_pw, &env.app_state).unwrap();
        assert!(fail_closed.is_unlocked);
        assert!(!fail_closed.has_cached_session);
        assert_eq!(fail_closed.access_mode, "dailyPay");
        assert_eq!(fail_closed.base_access_mode, "dailyPay");

        env.app_state
            .set_cached_security_policy(Some(SecurityPolicy {
                session_timeout_seconds: 300,
                ..Default::default()
            }));
        let elevated = elevate_session_with_password_impl(env.master_pw, &env.app_state).unwrap();
        assert_eq!(
            elevated,
            SessionStatusDto {
                is_unlocked: true,
                has_cached_session: true,
                access_mode: "full".to_string(),
                base_access_mode: "dailyPay".to_string(),
                one_shot_grant: None,
                clock_drift_detected: false,
                forward_clock_drift_detected: false,
            }
        );
        env.app_state.service.lock().unwrap().lock_session();
        assert_eq!(
            get_session_status_impl(&env.app_state).unwrap(),
            SessionStatusDto {
                is_unlocked: true,
                has_cached_session: false,
                access_mode: "dailyPay".to_string(),
                base_access_mode: "dailyPay".to_string(),
                one_shot_grant: None,
                clock_drift_detected: false,
                forward_clock_drift_detected: false,
            }
        );

        env.app_state
            .set_cached_security_policy(Some(SecurityPolicy {
                session_timeout_seconds: 0,
                ..Default::default()
            }));
        let ephemeral = unlock_session_with_pin_impl(
            &env.folder,
            "246810",
            &env.keystore_dir,
            "dev-pin-1",
            &env.app_state,
        )
        .unwrap();
        assert!(!ephemeral.has_cached_session);
        assert!(
            ephemeral
                .one_shot_grant
                .as_deref()
                .is_some_and(|g| g.starts_with(crate::state::ONE_SHOT_PIN_GRANT_PREFIX))
        );

        env.app_state
            .set_cached_security_policy(Some(SecurityPolicy {
                session_timeout_seconds: 300,
                ..Default::default()
            }));
        let wrong_once = unlock_session_with_pin_impl(
            &env.folder,
            "000000",
            &env.keystore_dir,
            "dev-pin-1",
            &env.app_state,
        )
        .unwrap_err();
        assert_eq!(wrong_once.code, "error.auth.invalidPin");
        assert_eq!(
            wrong_once.details.get("remaining").map(String::as_str),
            Some("4")
        );

        let cached_pin = unlock_session_with_pin_impl(
            &env.folder,
            "246810",
            &env.keystore_dir,
            "dev-pin-1",
            &env.app_state,
        )
        .unwrap();
        assert!(cached_pin.has_cached_session);
        assert!(cached_pin.one_shot_grant.is_none());
        assert_eq!(
            get_profile_pin_status_impl(&env.folder, &env.keystore_dir, &env.app_state)
                .unwrap()
                .remaining_attempts,
            5
        );
    }

    #[tokio::test]
    async fn test_pin_daily_pay_blocks_full_access_modules_until_password_override() {
        // Invariant: DailyPay sessions reject Full-access recovery, L2 trust, sync admin, and standard mutations without master password.
        let env = setup_pin_test_profile("pin_full_boundary", true, "dev-pin-1");
        enable_profile_pin_impl(
            env.master_pw,
            "246810",
            "dailyPay",
            &env.folder,
            &env.keystore_dir,
            "dev-pin-1",
            &env.app_state,
        )
        .unwrap();
        env.app_state.service.lock().unwrap().logout();
        login_with_pin_impl(
            &env.folder,
            "246810",
            false,
            "dev-pin-1".into(),
            &env.keystore_dir,
            "dev-pin-1",
            &env.app_state,
            None,
        )
        .unwrap();

        let req_uri = humoco_market::build_recovery_request_uri(&[7u8; 32], 1_760_000_000, None);
        let release_err =
            crate::services::recovery_service::approve_guardian_recovery_request_impl(
                req_uri,
                "did:key:zOwnerDummy".to_string(),
                Some("246810"),
                &env.app_state,
            )
            .unwrap_err();
        assert_eq!(release_err.code, "error.auth.insufficientAccessMode");

        let access_err = env
            .app_state
            .authorize(RequiredAccess::Full, Some("246810"))
            .unwrap_err();
        assert_eq!(access_err.code, "error.auth.insufficientAccessMode");

        let l2_err = crate::services::l2_anchor_service::set_lock_server_trust_impl(
            "11".repeat(32),
            true,
            None,
            &env.app_state,
        )
        .unwrap_err();
        assert_eq!(l2_err.code, "error.auth.insufficientAccessMode");
        assert!(
            crate::services::l2_anchor_service::set_lock_server_trust_impl(
                "11".repeat(32),
                true,
                Some(env.master_pw.to_string()),
                &env.app_state,
            )
            .is_ok()
        );

        let sync_err =
            crate::services::sync_engine::admin::delete_sync_admin_impl(None, &env.app_state)
                .await
                .unwrap_err();
        assert_eq!(sync_err.code, "error.auth.insufficientAccessMode");
        assert!(
            crate::services::sync_engine::admin::delete_sync_admin_impl(
                Some(env.master_pw.to_string()),
                &env.app_state,
            )
            .await
            .is_ok()
        );

        let standards_dir = env.dir.join("standards");
        std::fs::create_dir_all(&standards_dir).unwrap();
        let svc = env.app_state.service.lock().unwrap();
        let std_del_err = svc
            .delete_voucher_standard("minuto", None, &standards_dir)
            .unwrap_err();
        assert_eq!(
            FrontendError::from(std_del_err).code,
            "error.auth.insufficientAccessMode"
        );
        let std_imp_err = svc
            .import_voucher_standard(b"invalid", None, None, &standards_dir)
            .unwrap_err();
        assert_eq!(
            FrontendError::from(std_imp_err).code,
            "error.auth.insufficientAccessMode"
        );
        assert!(
            svc.delete_voucher_standard("missing_standard", Some(env.master_pw), &standards_dir)
                .is_ok()
        );
    }

    #[test]
    fn test_pin_five_strike_wipe_locks_out_reauth_and_login() {
        // Invariant: 5 consecutive invalid PIN attempts wipe the secondary auth slot in both unlocked re-auth and offline login.
        let env = setup_pin_test_profile("pin_five_strike", true, "dev-pin-1");
        enable_profile_pin_impl(
            env.master_pw,
            "246810",
            "dailyPay",
            &env.folder,
            &env.keystore_dir,
            "dev-pin-1",
            &env.app_state,
        )
        .unwrap();
        env.app_state.service.lock().unwrap().logout();
        login_with_pin_impl(
            &env.folder,
            "246810",
            false,
            "dev-pin-1".into(),
            &env.keystore_dir,
            "dev-pin-1",
            &env.app_state,
            None,
        )
        .unwrap();

        for expected_rem in [4, 3, 2, 1] {
            let err = unlock_session_with_pin_impl(
                &env.folder,
                "000000",
                &env.keystore_dir,
                "dev-pin-1",
                &env.app_state,
            )
            .unwrap_err();
            assert_eq!(err.code, "error.auth.invalidPin");
            assert_eq!(
                err.details.get("remaining").map(String::as_str),
                Some(expected_rem.to_string().as_str())
            );
        }
        let wipe_reauth_err = unlock_session_with_pin_impl(
            &env.folder,
            "000000",
            &env.keystore_dir,
            "dev-pin-1",
            &env.app_state,
        )
        .unwrap_err();
        assert_eq!(wipe_reauth_err.code, "error.auth.pinWipedMaxAttempts");
        let after_reauth_wipe = get_session_status_impl(&env.app_state).unwrap();
        assert!(!after_reauth_wipe.has_cached_session);
        assert!(!after_reauth_wipe.is_unlocked);
        assert!(
            !get_profile_pin_status_impl(&env.folder, &env.keystore_dir, &env.app_state)
                .unwrap()
                .enabled
        );

        env.app_state
            .service
            .lock()
            .unwrap()
            .login(&env.folder, env.master_pw, false, "dev-pin-1".into())
            .unwrap();
        enable_profile_pin_impl(
            env.master_pw,
            "246810",
            "dailyPay",
            &env.folder,
            &env.keystore_dir,
            "dev-pin-1",
            &env.app_state,
        )
        .unwrap();
        env.app_state.service.lock().unwrap().logout();

        for expected_rem in [4, 3, 2, 1] {
            let err = login_with_pin_impl(
                &env.folder,
                "000000",
                false,
                "dev-pin-1".into(),
                &env.keystore_dir,
                "dev-pin-1",
                &env.app_state,
                None,
            )
            .unwrap_err();
            assert_eq!(err.code, "error.auth.invalidPin");
            assert_eq!(
                err.details.get("remaining").map(String::as_str),
                Some(expected_rem.to_string().as_str())
            );
        }
        let wipe_err = login_with_pin_impl(
            &env.folder,
            "000000",
            false,
            "dev-pin-1".into(),
            &env.keystore_dir,
            "dev-pin-1",
            &env.app_state,
            None,
        )
        .unwrap_err();
        assert_eq!(wipe_err.code, "error.auth.pinWipedMaxAttempts");
        assert!(
            !get_profile_pin_status_impl(&env.folder, &env.keystore_dir, &env.app_state)
                .unwrap()
                .enabled
        );

        env.app_state
            .service
            .lock()
            .unwrap()
            .login(&env.folder, env.master_pw, false, "dev-pin-1".into())
            .unwrap();
    }

    #[test]
    fn h1_h2_one_shot_pin_grant_single_use_rejects_full_and_clear_invalidates() {
        // Invariant: timeout=0 PIN grants are strictly single-use for DailyPay, denied for Full, and invalidated on cache clear.
        let env = setup_pin_test_profile("h1_h2_grant_matrix", true, "dev-pin-1");

        enable_profile_pin_impl(
            env.master_pw,
            "246810",
            "dailyPay",
            &env.folder,
            &env.keystore_dir,
            "dev-pin-1",
            &env.app_state,
        )
        .unwrap();

        env.app_state.service.lock().unwrap().logout();
        login_with_pin_impl(
            &env.folder,
            "246810",
            false,
            "dev-pin-1".into(),
            &env.keystore_dir,
            "dev-pin-1",
            &env.app_state,
            None,
        )
        .unwrap();
        env.app_state.service.lock().unwrap().lock_session();
        env.app_state
            .set_cached_security_policy(Some(SecurityPolicy {
                session_timeout_seconds: 0,
                ..Default::default()
            }));

        let denied_daily = env
            .app_state
            .authorize(RequiredAccess::DailyPay, None)
            .unwrap_err();
        assert_eq!(
            denied_daily.code, "error.auth.sessionNotActive",
            "expected sessionNotActive when timeout=0 DailyPay session is locked"
        );

        let unlocked = unlock_session_with_pin_impl(
            &env.folder,
            "246810",
            &env.keystore_dir,
            "dev-pin-1",
            &env.app_state,
        )
        .unwrap();
        let grant = unlocked
            .one_shot_grant
            .expect("timeout=0 PIN unlock must issue a single-use grant");
        assert!(grant.starts_with(crate::state::ONE_SHOT_PIN_GRANT_PREFIX));

        let full_err = env
            .app_state
            .authorize_and_lock_secret(RequiredAccess::Full, Some(&grant))
            .err()
            .unwrap();
        assert_eq!(full_err.code, "error.auth.insufficientAccessMode");

        assert!(
            env.app_state
                .authorize_and_lock_secret(RequiredAccess::DailyPay, Some(&grant))
                .is_ok()
        );
        let reuse_err = env
            .app_state
            .authorize_and_lock_secret(RequiredAccess::DailyPay, Some(&grant))
            .err()
            .unwrap();
        assert_eq!(reuse_err.code, "error.auth.sessionTimeout");

        let grant2 = unlock_session_with_pin_impl(
            &env.folder,
            "246810",
            &env.keystore_dir,
            "dev-pin-1",
            &env.app_state,
        )
        .unwrap()
        .one_shot_grant
        .unwrap();
        env.app_state.clear_all_caches();
        let clear_err = env
            .app_state
            .authorize_and_lock_secret(RequiredAccess::DailyPay, Some(&grant2))
            .err()
            .expect("clear_all_caches must invalidate one-shot grant");
        assert_eq!(clear_err.code, "error.auth.sessionTimeout");
        assert!(
            clear_err
                .message
                .contains("One-shot PIN grant missing or already used"),
            "unexpected invalidated grant error: {:?}",
            clear_err
        );

        env.app_state
            .set_cached_security_policy(Some(SecurityPolicy {
                session_timeout_seconds: 300,
                ..Default::default()
            }));
        unlock_session_with_pin_impl(
            &env.folder,
            "246810",
            &env.keystore_dir,
            "dev-pin-1",
            &env.app_state,
        )
        .unwrap();
        assert!(
            env.app_state
                .authorize(RequiredAccess::DailyPay, None)
                .is_ok()
        );
        let daily_full_err = env
            .app_state
            .authorize(RequiredAccess::Full, None)
            .unwrap_err();
        assert_eq!(daily_full_err.code, "error.auth.insufficientAccessMode");
        assert!(
            env.app_state
                .authorize(RequiredAccess::Full, Some(env.master_pw))
                .is_ok()
        );
    }

    #[test]
    fn k2_h2_delete_profile_enforces_lock_contention_and_tears_down_active_session() {
        // Invariant: profile deletion fails closed on foreign lock contention and tears down active state without unlinking flock inode.
        use human_money_core::MnemonicLanguage;
        use human_money_core::app_service::AppService;

        let dir_guard = TempDirGuard::new("k2_h2_delete_profile");
        let dir = dir_guard.path();
        let wallet_dir = dir.join("wallet_data");
        let lock_dir = dir.join("session_locks");
        let config_dir = dir.join("config");
        std::fs::create_dir_all(&wallet_dir).unwrap();
        std::fs::create_dir_all(&config_dir).unwrap();

        let pw = "DeleteProfileStrongPw-2026!";
        let mut svc_a = AppService::new(&wallet_dir).unwrap();
        let mnemonic = AppService::generate_mnemonic(12, MnemonicLanguage::English).unwrap();
        svc_a
            .create_profile(
                "VictimProfile",
                &mnemonic,
                None,
                pw,
                MnemonicLanguage::English,
                "dev-a".into(),
                true,
                human_money_core::ProfileCreationOrigin::Fresh,
            )
            .unwrap();
        let folder = svc_a.list_profiles().unwrap()[0].folder_name.clone();
        crate::services::fs_helpers::record_profile_metadata_in_dir(
            &wallet_dir,
            &folder,
            Some("did:key:zExample".to_string()),
        )
        .unwrap();

        let state_a = AppState::new(svc_a).with_session_lock_dir(lock_dir.clone());
        let svc_b = AppService::new(&wallet_dir).unwrap();
        let state_b = AppState::new(svc_b).with_session_lock_dir(lock_dir.clone());

        let lock_b = state_b.acquire_profile_lock(&folder).unwrap();
        state_b.commit_profile_lock(lock_b);
        let contention_err = delete_profile_impl(
            &folder,
            pw,
            &state_a,
            Some(&wallet_dir),
            Some(&config_dir),
            None,
        )
        .unwrap_err();
        assert_eq!(contention_err.code, "error.auth.profileAlreadyOpen");
        assert!(wallet_dir.join(&folder).exists());

        state_b.release_profile_lock();
        let lock_a = state_a.acquire_profile_lock(&folder).unwrap();
        state_a.commit_profile_lock(lock_a);
        let gen_before = state_a.current_session_generation();

        delete_profile_impl(
            &folder,
            pw,
            &state_a,
            Some(&wallet_dir),
            Some(&config_dir),
            None,
        )
        .expect("Active profile delete after lock release must succeed");

        assert!(!wallet_dir.join(&folder).exists());
        assert!(state_a.current_session_generation() > gen_before);
        assert!(!state_a.service.lock().unwrap().is_wallet_unlocked());
        assert!(lock_dir.join(format!("{}.lock", folder)).exists());
        assert!(state_b.acquire_profile_lock(&folder).is_ok());
    }

    #[test]
    fn test_h2_initialize_profile_session_rolls_back_core_on_companion_failure() {
        // Invariant: corrupt companion JSON aborts initialize_profile_session with AppFacadeError::Json and rolls Core back to locked.
        let dir_guard = TempDirGuard::new("h2_init_rollback");
        let dir = dir_guard.path().to_path_buf();
        let pw = "StrongPassword123!";
        let mut svc = crate::test_support::setup_test_app(
            &dir,
            "Alice",
            crate::test_support::ALICE_PHRASE,
            pw,
        );
        svc.save_blob(
            crate::state::StorageTier::Sealed,
            crate::state::STORE_SECURITY_POLICY.key,
            b"{corrupt-json",
            Some(pw),
        )
        .unwrap();
        assert!(svc.is_wallet_unlocked());
        let state = crate::test_support::create_test_state(svc);

        let err = {
            let mut s = state.service.lock().unwrap();
            state.initialize_profile_session(&mut s, pw)
        }
        .unwrap_err();
        assert!(
            matches!(
                err,
                human_money_core::app_service::AppFacadeError::Json(ref msg)
                    if msg.contains("Failed to parse security_policy")
            ),
            "expected Json parse failure on corrupt security_policy, got: {:?}",
            err
        );
        assert!(!state.service.lock().unwrap().is_wallet_unlocked());
    }

    #[test]
    fn s03_pin_wrong_password_device_mismatch_and_0600_keystore_permissions() {
        // Invariant: PIN enrollment fails closed when locked or wrong-password, writes 0o600 keystore, and binds device ID.
        let env = setup_pin_test_profile("s03_pin_device_perms", false, "dev-s03");

        env.app_state.service.lock().unwrap().logout();
        let locked_enable = enable_profile_pin_impl(
            env.master_pw,
            "111222",
            "dailyPay",
            &env.folder,
            &env.keystore_dir,
            "dev-s03",
            &env.app_state,
        )
        .unwrap_err();
        assert_eq!(locked_enable.code, "error.wallet.locked");

        env.app_state
            .service
            .lock()
            .unwrap()
            .login(&env.folder, env.master_pw, false, "dev-s03".into())
            .unwrap();
        let wrong_pw_err = enable_profile_pin_impl(
            "wrong-password",
            "123456",
            "dailyPay",
            &env.folder,
            &env.keystore_dir,
            "dev-s03",
            &env.app_state,
        )
        .unwrap_err();
        assert!(
            wrong_pw_err
                .message
                .contains("Authentication failed: Invalid password"),
            "unexpected wrong password error: {:?}",
            wrong_pw_err
        );
        assert!(
            pin_keystore::get_entry(&env.keystore_dir, &env.folder)
                .unwrap()
                .is_none()
        );

        enable_profile_pin_impl(
            env.master_pw,
            "123456",
            "dailyPay",
            &env.folder,
            &env.keystore_dir,
            "dev-s03",
            &env.app_state,
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(env.keystore_dir.join("pin_keystore.json"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }

        env.app_state.service.lock().unwrap().logout();
        login_with_pin_impl(
            &env.folder,
            "123456",
            false,
            "dev-s03".into(),
            &env.keystore_dir,
            "dev-s03",
            &env.app_state,
            None,
        )
        .unwrap();

        let mismatch_err = unlock_session_with_pin_impl(
            &env.folder,
            "123456",
            &env.keystore_dir,
            "other-dev",
            &env.app_state,
        )
        .unwrap_err();
        assert_eq!(mismatch_err.code, "error.auth.deviceMismatch");
    }

    #[test]
    fn s03_pin_crash_recovery_cross_profile_isolation_and_status_safety() {
        // Invariant: PIN auth enforces cross-profile isolation, post-crash 5-strike wipes, and safe invalid-folder status queries.
        use human_money_core::services::mnemonic::MnemonicLanguage;

        let env = setup_pin_test_profile("s03_pin_isolation", false, "dev-s03");
        let pw_b = "MasterPass-Bob-2026!";
        let folder_b = {
            let mut svc = env.app_state.service.lock().unwrap();
            svc.logout();
            let m_b = human_money_core::app_service::AppService::generate_mnemonic(
                12,
                MnemonicLanguage::English,
            )
            .unwrap();
            svc.create_profile(
                "BobProfile",
                &m_b,
                None,
                pw_b,
                MnemonicLanguage::English,
                "dev-s03".into(),
                true,
                human_money_core::ProfileCreationOrigin::Fresh,
            )
            .unwrap();
            svc.list_profiles()
                .unwrap()
                .into_iter()
                .find(|p| p.profile_name == "BobProfile")
                .unwrap()
                .folder_name
        };

        enable_profile_pin_impl(
            pw_b,
            "654321",
            "dailyPay",
            &folder_b,
            &env.keystore_dir,
            "dev-s03",
            &env.app_state,
        )
        .unwrap();
        env.app_state.service.lock().unwrap().logout();
        env.app_state
            .service
            .lock()
            .unwrap()
            .login(&env.folder, env.master_pw, false, "dev-s03".into())
            .unwrap();
        enable_profile_pin_impl(
            env.master_pw,
            "123456",
            "dailyPay",
            &env.folder,
            &env.keystore_dir,
            "dev-s03",
            &env.app_state,
        )
        .unwrap();
        env.app_state.service.lock().unwrap().logout();
        login_with_pin_impl(
            &env.folder,
            "123456",
            false,
            "dev-s03".into(),
            &env.keystore_dir,
            "dev-s03",
            &env.app_state,
            None,
        )
        .unwrap();

        let cross_err = unlock_session_with_pin_impl(
            &folder_b,
            "000000",
            &env.keystore_dir,
            "dev-s03",
            &env.app_state,
        )
        .unwrap_err();
        assert!(cross_err.message.contains("does not match"));
        assert_eq!(
            pin_keystore::get_entry(&env.keystore_dir, &folder_b)
                .unwrap()
                .unwrap()
                .failed_attempts(),
            0
        );

        let mut entry_a = pin_keystore::get_entry(&env.keystore_dir, &env.folder)
            .unwrap()
            .unwrap();
        entry_a.set_failed_attempts(MAX_PIN_ATTEMPTS);
        pin_keystore::restore_entry(&env.keystore_dir, &env.folder, Some(entry_a)).unwrap();
        let post_crash_unlock = unlock_session_with_pin_impl(
            &env.folder,
            "123456",
            &env.keystore_dir,
            "dev-s03",
            &env.app_state,
        )
        .unwrap_err();
        assert_eq!(post_crash_unlock.code, "error.auth.pinWipedMaxAttempts");
        assert!(
            pin_keystore::get_entry(&env.keystore_dir, &env.folder)
                .unwrap()
                .is_none()
        );

        let mut entry_b = pin_keystore::get_entry(&env.keystore_dir, &folder_b)
            .unwrap()
            .unwrap();
        entry_b.set_failed_attempts(MAX_PIN_ATTEMPTS);
        pin_keystore::restore_entry(&env.keystore_dir, &folder_b, Some(entry_b)).unwrap();
        env.app_state.service.lock().unwrap().logout();
        let post_crash_login = login_with_pin_impl(
            &folder_b,
            "654321",
            false,
            "dev-s03".into(),
            &env.keystore_dir,
            "dev-s03",
            &env.app_state,
            None,
        )
        .unwrap_err();
        assert_eq!(post_crash_login.code, "error.auth.pinWipedMaxAttempts");
        assert!(
            pin_keystore::get_entry(&env.keystore_dir, &folder_b)
                .unwrap()
                .is_none()
        );

        let bogus = "../missing_folder";
        let dummy_entry = pin_keystore::PinKeystoreEntry::Pin {
            encrypted_pepper_b64: "ZHVtbXk=".to_string(),
            failed_attempts: 2,
            scope: human_money_core::SecondaryScope::DailyPay,
            password_check_stage: 0,
            next_password_check_at: None,
        };
        pin_keystore::restore_entry(&env.keystore_dir, bogus, Some(dummy_entry)).unwrap();
        let status_err =
            get_profile_pin_status_impl(bogus, &env.keystore_dir, &env.app_state).unwrap_err();
        assert!(
            status_err.message.contains("Invalid profile folder name"),
            "expected invalid folder name error, got: {:?}",
            status_err
        );
        let preserved = pin_keystore::get_entry(&env.keystore_dir, bogus)
            .unwrap()
            .expect("status failure must preserve keystore entry");
        assert_eq!(preserved.failed_attempts(), 2);
    }

    #[test]
    fn test_rename_profile_and_delete_archive_cleanup() {
        let dir_guard = TempDirGuard::new("rename_and_archive_cleanup");
        let app_data_dir = dir_guard.path().to_path_buf();
        let wallet_dir = app_data_dir.join("wallet_data");
        let config_dir = app_data_dir.join("config");
        let lock_dir = app_data_dir.join("session_locks");
        let pw = "StrongPassword123!";

        let mut svc = human_money_core::app_service::AppService::new(&wallet_dir).unwrap();
        svc.create_profile(
            "Alice",
            crate::test_support::ALICE_PHRASE,
            None,
            pw,
            human_money_core::MnemonicLanguage::English,
            "dev-rename-1".to_string(),
            true,
            human_money_core::ProfileCreationOrigin::Fresh,
        )
        .unwrap();
        let alice_uid = svc.with_wallet(|w| w.get_user_id().to_string()).unwrap();
        let folder = svc.list_profiles().unwrap()[0].folder_name.clone();
        svc.logout();

        // Create matching voucher_archives/<hash> directory
        let folder_hash = &blake3::hash(alice_uid.as_bytes()).to_hex()[..32];
        let archive_dir = app_data_dir.join("voucher_archives").join(folder_hash);
        std::fs::create_dir_all(&archive_dir).unwrap();
        std::fs::write(archive_dir.join("archive.bin"), b"dummy").unwrap();
        assert!(archive_dir.exists());

        let state = AppState::new(svc).with_session_lock_dir(lock_dir);

        // Rename happy path & invalid rejection
        let renamed = rename_profile_impl(&folder, "  Alice Work  ", &state)
            .expect("rename_profile_impl must succeed");
        assert_eq!(renamed.profile_name, "Alice Work");
        let empty_err = rename_profile_impl(&folder, "   ", &state).unwrap_err();
        assert!(
            empty_err.message.to_lowercase().contains("empty"),
            "expected empty profile name rejection, got: {:?}",
            empty_err
        );

        // Delete cleans up voucher_archives/<hash>
        delete_profile_impl(
            &folder,
            pw,
            &state,
            Some(&wallet_dir),
            Some(&config_dir),
            Some(&app_data_dir),
        )
        .expect("delete_profile_impl must succeed");
        assert!(
            !archive_dir.exists(),
            "voucher_archives/<hash> must be removed on delete"
        );
    }

    #[test]
    fn test_delete_profile_preserves_voucher_archive_when_metadata_unreadable() {
        let dir_guard = TempDirGuard::new("delete_archive_unreadable_metadata");
        let app_data_dir = dir_guard.path().to_path_buf();
        let wallet_dir = app_data_dir.join("wallet_data");
        let config_dir = app_data_dir.join("config");
        let lock_dir = app_data_dir.join("session_locks");
        let pw = "StrongPassword123!";

        let mut svc = human_money_core::app_service::AppService::new(&wallet_dir).unwrap();
        svc.create_profile(
            "Alice",
            crate::test_support::ALICE_PHRASE,
            None,
            pw,
            human_money_core::MnemonicLanguage::English,
            "dev-archive-corrupt".to_string(),
            true,
            human_money_core::ProfileCreationOrigin::Fresh,
        )
        .unwrap();
        let alice_uid = svc.with_wallet(|w| w.get_user_id().to_string()).unwrap();
        let folder = svc.list_profiles().unwrap()[0].folder_name.clone();
        svc.logout();

        let folder_hash = &blake3::hash(alice_uid.as_bytes()).to_hex()[..32];
        let archive_dir = app_data_dir.join("voucher_archives").join(folder_hash);
        std::fs::create_dir_all(&archive_dir).unwrap();
        std::fs::write(archive_dir.join("archive.bin"), b"dummy").unwrap();
        std::fs::write(wallet_dir.join("profile_metadata.json"), b"{corrupt").unwrap();

        let state = AppState::new(svc).with_session_lock_dir(lock_dir);
        delete_profile_impl(
            &folder,
            pw,
            &state,
            Some(&wallet_dir),
            Some(&config_dir),
            Some(&app_data_dir),
        )
        .expect("delete_profile_impl must succeed");
        assert!(
            archive_dir.exists(),
            "voucher_archives/<hash> must be preserved when profile_metadata.json is unreadable"
        );
        assert!(archive_dir.join("archive.bin").exists());
    }

    #[test]
    fn test_delete_profile_preserves_voucher_archive_when_metadata_dir_absent() {
        let dir_guard = TempDirGuard::new("delete_archive_absent_metadata_dir");
        let app_data_dir = dir_guard.path().to_path_buf();
        let wallet_dir = app_data_dir.join("wallet_data");
        let config_dir = app_data_dir.join("config");
        let lock_dir = app_data_dir.join("session_locks");
        let pw = "StrongPassword123!";

        let mut svc = human_money_core::app_service::AppService::new(&wallet_dir).unwrap();
        svc.create_profile(
            "Alice",
            crate::test_support::ALICE_PHRASE,
            None,
            pw,
            human_money_core::MnemonicLanguage::English,
            "dev-archive-nodir".to_string(),
            true,
            human_money_core::ProfileCreationOrigin::Fresh,
        )
        .unwrap();
        let alice_uid = svc.with_wallet(|w| w.get_user_id().to_string()).unwrap();
        let folder = svc.list_profiles().unwrap()[0].folder_name.clone();
        svc.logout();

        let folder_hash = &blake3::hash(alice_uid.as_bytes()).to_hex()[..32];
        let archive_dir = app_data_dir.join("voucher_archives").join(folder_hash);
        std::fs::create_dir_all(&archive_dir).unwrap();
        std::fs::write(archive_dir.join("archive.bin"), b"dummy").unwrap();

        let state = AppState::new(svc).with_session_lock_dir(lock_dir);
        delete_profile_impl(
            &folder,
            pw,
            &state,
            None,
            Some(&config_dir),
            Some(&app_data_dir),
        )
        .expect("delete_profile_impl must succeed");
        assert!(
            archive_dir.join("archive.bin").exists(),
            "voucher_archives/<hash> must be preserved when metadata_wallet_dir is None"
        );
    }

    #[test]
    fn test_delete_profile_cleans_matching_recovery_session_and_preserves_others() {
        use crate::models::ActiveRecoverySessionFile;
        use crate::services::recovery_service::save_active_session_to_path;

        let dir_guard = TempDirGuard::new("delete_profile_recovery_cleanup");
        let app_data_dir = dir_guard.path().to_path_buf();
        let wallet_dir = app_data_dir.join("wallet_data");
        let config_dir = app_data_dir.join("config");
        let lock_dir = app_data_dir.join("session_locks");
        let tmp_restore_dir = app_data_dir.join("tmp_restore");
        let session_path = tmp_restore_dir.join("active_recovery_session.json");
        std::fs::create_dir_all(&tmp_restore_dir).unwrap();
        let pw = "StrongPassword123!";

        let create_svc = |phrase: &str, name: &str| {
            let mut svc = human_money_core::app_service::AppService::new(&wallet_dir).unwrap();
            svc.create_profile(
                name,
                phrase,
                None,
                pw,
                human_money_core::MnemonicLanguage::English,
                format!("dev-rec-{name}"),
                true,
                human_money_core::ProfileCreationOrigin::Fresh,
            )
            .unwrap();
            let folder = svc
                .list_profiles()
                .unwrap()
                .into_iter()
                .find(|p| p.profile_name == name)
                .unwrap()
                .folder_name;
            svc.logout();
            (svc, folder)
        };

        let make_session = |target: Option<String>| ActiveRecoverySessionFile {
            sk_temp: [1u8; 32],
            pk_temp: [2u8; 32],
            sas_code: "123456".to_string(),
            created_at: 1_700_000_000,
            name_hint: Some("Alice".to_string()),
            request_uri: "humoco://recovery-req?x=1".to_string(),
            session_mode: "reset_local_password".to_string(),
            target_folder_name: target,
            replies: Vec::new(),
        };

        // 1. Foreign target_folder_name MUST be preserved.
        let (svc1, folder_a) = create_svc(crate::test_support::ALICE_PHRASE, "AliceRec");
        save_active_session_to_path(&session_path, &make_session(Some("other_folder".into())))
            .unwrap();
        let state1 = AppState::new(svc1).with_session_lock_dir(lock_dir.clone());
        delete_profile_impl(
            &folder_a,
            pw,
            &state1,
            Some(&wallet_dir),
            Some(&config_dir),
            Some(&app_data_dir),
        )
        .unwrap();
        assert!(
            session_path.exists(),
            "recovery session targeting another folder must be preserved"
        );

        // 2. target_folder_name == None MUST be preserved.
        let (svc2, folder_b) = create_svc(crate::test_support::BOB_PHRASE, "BobRec");
        save_active_session_to_path(&session_path, &make_session(None)).unwrap();
        let state2 = AppState::new(svc2).with_session_lock_dir(lock_dir.clone());
        delete_profile_impl(
            &folder_b,
            pw,
            &state2,
            Some(&wallet_dir),
            Some(&config_dir),
            Some(&app_data_dir),
        )
        .unwrap();
        assert!(
            session_path.exists(),
            "recovery session without target_folder_name must be preserved"
        );

        // 3. Matching target_folder_name MUST be deleted along with PIN keystore entry.
        let (svc3, folder_c) = create_svc(crate::test_support::ALICE_PHRASE, "AliceMatch");
        let pin_secret = crate::pin_keystore::create_and_store_pepper(
            &config_dir,
            "dev-rec-match",
            &folder_c,
            "246810",
            human_money_core::SecondaryScope::DailyPay,
        )
        .unwrap();
        assert!(!pin_secret.is_empty());
        assert!(
            crate::pin_keystore::get_entry(&config_dir, &folder_c)
                .unwrap()
                .is_some(),
            "PIN keystore entry must exist before profile deletion"
        );
        save_active_session_to_path(&session_path, &make_session(Some(folder_c.clone()))).unwrap();
        let state3 = AppState::new(svc3).with_session_lock_dir(lock_dir);
        delete_profile_impl(
            &folder_c,
            pw,
            &state3,
            Some(&wallet_dir),
            Some(&config_dir),
            Some(&app_data_dir),
        )
        .unwrap();
        assert!(
            !session_path.exists(),
            "recovery session targeting the deleted folder must be removed"
        );
        assert!(
            crate::pin_keystore::get_entry(&config_dir, &folder_c)
                .unwrap()
                .is_none(),
            "PIN keystore entry for deleted profile must be removed"
        );
    }

    #[test]
    fn test_e2_recovery_maps_superseded_and_clone_locks_to_frontend_error_codes() {
        use human_money_core::models::seal::SealLockReason;

        let dir = TempDirGuard::new("e2_recovery_maps");
        let pw = "OldStrongPassword123!";
        let new_pw = "NewStrongPassword456!";
        let setup_and_try_recover = |subdir: &str, reason: SealLockReason| {
            let mut svc =
                human_money_core::app_service::AppService::new(&dir.path().join(subdir)).unwrap();
            svc.create_profile(
                "AliceE2",
                crate::test_support::ALICE_PHRASE,
                None,
                pw,
                human_money_core::MnemonicLanguage::English,
                format!("dev-e2-app-{subdir}"),
                true,
                human_money_core::ProfileCreationOrigin::Fresh,
            )
            .unwrap();
            let folder = svc.list_profiles().unwrap()[0].folder_name.clone();
            svc.unlock_session(pw, 60).unwrap();
            svc.persist_seal_lock_reason(reason, Some(pw)).unwrap();
            svc.logout();
            let res = svc
                .recover_wallet_and_set_new_password(
                    &folder,
                    crate::test_support::ALICE_PHRASE,
                    None,
                    new_pw,
                    human_money_core::MnemonicLanguage::English,
                    format!("dev-e2-app-{subdir}"),
                    None,
                )
                .map_err(FrontendError::from);
            (svc, res)
        };

        // Lock with SupersededByHandover -> mapped to error.security.supersededByHandover
        let (_, sup_res) = setup_and_try_recover(
            "superseded",
            SealLockReason::SupersededByHandover {
                target_epoch: 5,
                is_seed_recovery: true,
                detected_at: chrono::Utc::now().to_rfc3339(),
            },
        );
        let sup_err = sup_res.expect_err("SupersededByHandover must block recovery");
        assert_eq!(sup_err.code, "error.security.supersededByHandover");
        assert_eq!(
            sup_err.details.get("targetEpoch").map(String::as_str),
            Some("5")
        );
        assert_eq!(
            sup_err.details.get("isSeedRecovery").map(String::as_str),
            Some("true")
        );

        // Lock with ConcurrentCloneDetected -> mapped to error.security.concurrentCloneDetected
        let (_, clone_res) = setup_and_try_recover(
            "clone",
            SealLockReason::ConcurrentCloneDetected {
                detected_at: chrono::Utc::now().to_rfc3339(),
            },
        );
        let clone_err = clone_res.expect_err("ConcurrentCloneDetected must block recovery");
        assert_eq!(clone_err.code, "error.security.concurrentCloneDetected");

        // Positive baseline: ForkDetected recovery succeeds and unlocks with new password.
        let (svc_ok, ok_res) = setup_and_try_recover("fork_ok", SealLockReason::ForkDetected);
        ok_res.expect("ForkDetected recovery baseline must succeed");
        assert!(svc_ok.is_wallet_unlocked());
    }

    #[test]
    fn k3_fork_recovery_sets_pending_restore_l2_reconciliation_only_when_vouchers_exist() {
        use human_money_core::models::profile::PublicProfile;
        use human_money_core::models::seal::SealLockReason;
        use human_money_core::wallet::instance::VoucherStatus;
        use human_money_core::{NewVoucherData, ValueDefinition};

        let dir = TempDirGuard::new("k3_fork_rec_flag");
        let pw = "OldRecPassword123!";
        let new_pw = "NewRecPassword456!";

        // 1. Wallet with a recoverable voucher: ForkDetected recovery must transition voucher to
        // PendingReconciliation AND persist `pending_restore_l2_reconciliation = true`.
        let w_dir = dir.path().join("with_voucher");
        let mut svc_v = human_money_core::app_service::AppService::new(&w_dir).unwrap();
        svc_v
            .create_profile(
                "AliceVoucher",
                crate::test_support::ALICE_PHRASE,
                None,
                pw,
                human_money_core::MnemonicLanguage::English,
                "dev-rec-v".to_string(),
                true,
                human_money_core::ProfileCreationOrigin::Fresh,
            )
            .unwrap();
        let folder_v = svc_v.list_profiles().unwrap()[0].folder_name.clone();
        svc_v.unlock_session(pw, 60).unwrap();
        let uid = svc_v.with_wallet(|w| w.get_user_id().to_string()).unwrap();
        let std_toml = human_money_core::test_utils::REGULAR_TEST_STANDARD_TOML.clone();
        svc_v
            .create_new_voucher(
                &std_toml,
                NewVoucherData {
                    creator_profile: PublicProfile {
                        id: Some(uid),
                        ..Default::default()
                    },
                    nominal_value: ValueDefinition {
                        amount: "10.00".into(),
                        ..Default::default()
                    },
                    ..Default::default()
                },
                Some(pw),
            )
            .unwrap();
        svc_v
            .persist_seal_lock_reason(SealLockReason::ForkDetected, Some(pw))
            .unwrap();
        svc_v.logout();

        let state_v = AppState::new(svc_v).with_session_lock_dir(dir.path().join("locks_v"));
        recover_wallet_and_set_new_password_impl(
            &folder_v,
            crate::test_support::ALICE_PHRASE,
            None,
            new_pw,
            "dev-rec-v".to_string(),
            human_money_core::MnemonicLanguage::English,
            None,
            &state_v,
            None,
            None,
        )
        .unwrap();
        let all_pending = state_v
            .lock_service()
            .unwrap()
            .with_wallet(|w| {
                !w.voucher_store.vouchers.is_empty()
                    && w.voucher_store
                        .vouchers
                        .values()
                        .all(|v| matches!(v.status, VoucherStatus::PendingReconciliation { .. }))
            })
            .unwrap();
        assert!(all_pending);
        let lc_v = state_v
            .get_or_load_internal_lifecycle_locked(Some(new_pw))
            .unwrap();
        assert!(
            lc_v.pending_restore_l2_reconciliation,
            "K3: fork recovery with PendingReconciliation voucher must persist pending_restore_l2_reconciliation=true"
        );

        // 2. Empty wallet baseline: ForkDetected recovery keeps `pending_restore_l2_reconciliation = false`.
        let e_dir = dir.path().join("empty");
        let mut svc_e = human_money_core::app_service::AppService::new(&e_dir).unwrap();
        svc_e
            .create_profile(
                "AliceEmpty",
                crate::test_support::ALICE_PHRASE,
                None,
                pw,
                human_money_core::MnemonicLanguage::English,
                "dev-rec-e".to_string(),
                true,
                human_money_core::ProfileCreationOrigin::Fresh,
            )
            .unwrap();
        let folder_e = svc_e.list_profiles().unwrap()[0].folder_name.clone();
        svc_e.unlock_session(pw, 60).unwrap();
        svc_e
            .persist_seal_lock_reason(SealLockReason::ForkDetected, Some(pw))
            .unwrap();
        svc_e.logout();

        let state_e = AppState::new(svc_e).with_session_lock_dir(dir.path().join("locks_e"));
        recover_wallet_and_set_new_password_impl(
            &folder_e,
            crate::test_support::ALICE_PHRASE,
            None,
            new_pw,
            "dev-rec-e".to_string(),
            human_money_core::MnemonicLanguage::English,
            None,
            &state_e,
            None,
            None,
        )
        .unwrap();
        let lc_e = state_e
            .get_or_load_internal_lifecycle_locked(Some(new_pw))
            .unwrap();
        assert!(!lc_e.pending_restore_l2_reconciliation);
    }

    #[test]
    fn test_change_profile_password_resets_pin_and_rejects_wrong_or_same_passwords() {
        let env = setup_pin_test_profile("change_pw_pin_reset", true, "dev-chg-1");
        let new_pw = "  NewMaster-Pass-ü99!  ";
        let final_pw = "FinalMaster-Pass-00!";

        // 1. Wrong old password fails before mutating anything
        let wrong_err = change_profile_password_impl(
            "WrongMasterPw",
            new_pw,
            &env.folder,
            &env.keystore_dir,
            &env.app_state,
        )
        .unwrap_err();
        assert_eq!(wrong_err.code, "error.auth.invalidPassword");

        // 2. Identical old/new password maps to distinct validation error code
        let same_err = change_profile_password_impl(
            env.master_pw,
            env.master_pw,
            &env.folder,
            &env.keystore_dir,
            &env.app_state,
        )
        .unwrap_err();
        assert_eq!(same_err.code, "error.auth.newPasswordSameAsCurrent");

        // 3. Password change without active PIN returns pin_was_reset = false and preserves whitespace
        let no_pin_res = change_profile_password_impl(
            env.master_pw,
            new_pw,
            &env.folder,
            &env.keystore_dir,
            &env.app_state,
        )
        .unwrap();
        assert!(!no_pin_res.pin_was_reset);
        assert_eq!(no_pin_res.session_status.access_mode, "full");

        // 4. Enable PIN under new_pw, log in via PIN (DailyPay), verify PIN forgery fails & old PIN intact
        enable_profile_pin_impl(
            new_pw,
            "654321",
            "dailyPay",
            &env.folder,
            &env.keystore_dir,
            "dev-chg-1",
            &env.app_state,
        )
        .unwrap();
        {
            let mut svc = env.app_state.service.lock().unwrap();
            svc.logout();
        }
        login_with_pin_impl(
            &env.folder,
            "654321",
            false,
            "dev-chg-1".to_string(),
            &env.keystore_dir,
            "dev-chg-1",
            &env.app_state,
            None,
        )
        .unwrap();

        let pin_as_old_err = change_profile_password_impl(
            "654321",
            final_pw,
            &env.folder,
            &env.keystore_dir,
            &env.app_state,
        )
        .unwrap_err();
        assert_eq!(pin_as_old_err.code, "error.auth.invalidPassword");
        assert!(
            pin_keystore::get_entry(&env.keystore_dir, &env.folder)
                .unwrap()
                .is_some(),
            "failed password change must preserve PIN keystore entry"
        );

        // 5. Real master password succeeds even from DailyPay session, wipes PIN & keystore, and promotes to Full
        let pin_reset_res = change_profile_password_impl(
            new_pw,
            final_pw,
            &env.folder,
            &env.keystore_dir,
            &env.app_state,
        )
        .unwrap();
        assert!(pin_reset_res.pin_was_reset);
        assert_eq!(pin_reset_res.session_status.access_mode, "full");
        assert_eq!(pin_reset_res.session_status.base_access_mode, "full");
        assert!(
            pin_keystore::get_entry(&env.keystore_dir, &env.folder)
                .unwrap()
                .is_none(),
            "PIN keystore entry must be removed after password change"
        );
        let pin_status =
            get_profile_pin_status_impl(&env.folder, &env.keystore_dir, &env.app_state).unwrap();
        assert!(!pin_status.enabled);
    }

    #[test]
    fn law4_11_session_status_dto_exposes_clock_drift_detected_flag() {
        struct MockTimeReset;
        impl Drop for MockTimeReset {
            fn drop(&mut self) {
                human_money_core::services::utils::set_mock_time(None);
            }
        }
        let _guard = MockTimeReset;
        let t0 = chrono::Utc::now();
        human_money_core::services::utils::set_mock_time(Some(t0.to_rfc3339()));

        let env = setup_pin_test_profile("law4_11_clock_drift", false, "dev-drift-1");
        let baseline = get_session_status_impl(&env.app_state).unwrap();
        assert!(baseline.is_unlocked);
        assert!(
            !baseline.clock_drift_detected,
            "positive baseline: healthy clock must report clock_drift_detected == false"
        );

        // Simulate backward system clock jump behind the sealed wallet timestamp.
        human_money_core::services::utils::set_mock_time(Some(
            (t0 - chrono::Duration::minutes(15)).to_rfc3339(),
        ));
        let drifted = get_session_status_impl(&env.app_state).unwrap();
        assert!(drifted.is_unlocked);
        assert!(
            drifted.clock_drift_detected,
            "backward clock jump must surface clock_drift_detected == true on SessionStatusDto"
        );
    }

    #[test]
    fn w4_04_handover_sets_pending_restore_l2_reconciliation_for_anchored_vouchers() {
        use human_money_core::models::profile::PublicProfile;
        use human_money_core::wallet::instance::VoucherStatus;
        use human_money_core::{NewVoucherData, ValueDefinition};

        let dir = TempDirGuard::new("w4_04_handover_reconcile");
        let pw = "HandoverPassword123!";
        let std_toml = human_money_core::test_utils::REGULAR_TEST_STANDARD_TOML.clone();

        // 1. Anchored voucher on device A -> handover to device B moves it to PendingReconciliation
        //    and sets `pending_restore_l2_reconciliation = true`.
        let w_dir = dir.path().join("anchored");
        let mut svc_a = human_money_core::app_service::AppService::new(&w_dir).unwrap();
        svc_a
            .create_profile(
                "AliceAnchored",
                crate::test_support::ALICE_PHRASE,
                None,
                pw,
                human_money_core::MnemonicLanguage::English,
                "dev-ho-1".to_string(),
                true,
                human_money_core::ProfileCreationOrigin::Fresh,
            )
            .unwrap();
        let folder_a = svc_a.list_profiles().unwrap()[0].folder_name.clone();
        svc_a.unlock_session(pw, 60).unwrap();
        let uid_a = svc_a.with_wallet(|w| w.get_user_id().to_string()).unwrap();
        svc_a
            .create_new_voucher(
                &std_toml,
                NewVoucherData {
                    creator_profile: PublicProfile {
                        id: Some(uid_a),
                        ..Default::default()
                    },
                    nominal_value: ValueDefinition {
                        amount: "10.00".into(),
                        ..Default::default()
                    },
                    layer2_anchor: Some([0x55u8; 32]),
                    ..Default::default()
                },
                Some(pw),
            )
            .unwrap();
        svc_a.logout();

        let state_a = AppState::new(svc_a).with_session_lock_dir(dir.path().join("locks_a"));
        handover_to_this_device_impl(&folder_a, pw, "dev-ho-2".to_string(), &state_a, None)
            .unwrap();
        let all_pending_anchored = state_a
            .lock_service()
            .unwrap()
            .with_wallet(|w| {
                !w.voucher_store.vouchers.is_empty()
                    && w.voucher_store.vouchers.values().all(|v| {
                        matches!(
                            v.status,
                            VoucherStatus::PendingReconciliation {
                                has_l2_anchor: true,
                                ..
                            }
                        )
                    })
            })
            .unwrap();
        assert!(all_pending_anchored);
        let lc_a = state_a
            .get_or_load_internal_lifecycle_locked(Some(pw))
            .unwrap();
        assert!(
            lc_a.pending_restore_l2_reconciliation,
            "#4-App: handover with anchored PendingReconciliation voucher must set pending_restore_l2_reconciliation"
        );

        // 2. Unanchored offline-only voucher control -> handover leaves flag false.
        let u_dir = dir.path().join("unanchored");
        let mut svc_u = human_money_core::app_service::AppService::new(&u_dir).unwrap();
        svc_u
            .create_profile(
                "AliceOfflineOnly",
                crate::test_support::ALICE_PHRASE,
                None,
                pw,
                human_money_core::MnemonicLanguage::English,
                "dev-ho-u1".to_string(),
                true,
                human_money_core::ProfileCreationOrigin::Fresh,
            )
            .unwrap();
        let folder_u = svc_u.list_profiles().unwrap()[0].folder_name.clone();
        svc_u.unlock_session(pw, 60).unwrap();
        let uid_u = svc_u.with_wallet(|w| w.get_user_id().to_string()).unwrap();
        svc_u
            .create_new_voucher(
                &std_toml,
                NewVoucherData {
                    creator_profile: PublicProfile {
                        id: Some(uid_u),
                        ..Default::default()
                    },
                    nominal_value: ValueDefinition {
                        amount: "10.00".into(),
                        ..Default::default()
                    },
                    layer2_anchor: None,
                    ..Default::default()
                },
                Some(pw),
            )
            .unwrap();
        svc_u.logout();

        let state_u = AppState::new(svc_u).with_session_lock_dir(dir.path().join("locks_u"));
        handover_to_this_device_impl(&folder_u, pw, "dev-ho-u2".to_string(), &state_u, None)
            .unwrap();
        let lc_u = state_u
            .get_or_load_internal_lifecycle_locked(Some(pw))
            .unwrap();
        assert!(
            !lc_u.pending_restore_l2_reconciliation,
            "control: handover with only unanchored vouchers must keep pending_restore_l2_reconciliation=false"
        );
    }

    #[test]
    fn f20_resolve_explicit_or_active_folder_never_guesses_without_active_profile() {
        let env = setup_pin_test_profile("f20_active_folder", false, "dev-f20");
        {
            let mut svc = env.app_state.service.lock().unwrap();
            svc.logout();
            let err = resolve_explicit_or_active_folder(&svc, None).expect_err(
                "F20: locked service with 1 profile on disk must NOT guess profiles[0]",
            );
            assert_eq!(err.code, "error.wallet.locked");
            assert_eq!(
                resolve_explicit_or_active_folder(&svc, Some(" explicit_dir ")).unwrap(),
                "explicit_dir"
            );
            svc.login(&env.folder, env.master_pw, false, "dev-f20".to_string())
                .unwrap();
        }
        let svc = env.app_state.service.lock().unwrap();
        assert_eq!(
            resolve_explicit_or_active_folder(&svc, None).unwrap(),
            env.folder
        );
    }

    #[test]
    fn f23_pin_login_reverts_last_attempt_on_non_auth_error_without_resetting_to_zero() {
        let env = setup_pin_test_profile("f23_pin_non_auth", true, "dev-pin-1");
        enable_profile_pin_impl(
            env.master_pw,
            "246810",
            "dailyPay",
            &env.folder,
            &env.keystore_dir,
            "dev-pin-1",
            &env.app_state,
        )
        .unwrap();
        logout_impl(&env.app_state);

        // Two wrong PIN attempts -> failed_attempts == 2.
        for _ in 0..2 {
            let err = login_with_pin_impl(
                &env.folder,
                "000000",
                false,
                "dev-pin-1".to_string(),
                &env.keystore_dir,
                "dev-pin-1",
                &env.app_state,
                None,
            )
            .unwrap_err();
            assert_eq!(err.code, "error.auth.invalidPin");
        }
        assert_eq!(
            get_profile_pin_status_impl(&env.folder, &env.keystore_dir, &env.app_state)
                .unwrap()
                .failed_attempts,
            2
        );

        // Correct PIN from a mismatched local_instance_id triggers non-auth DeviceMismatch.
        // Counter must revert 3 -> 2 (neither resetting to 0 nor burning a strike).
        let non_auth_err = login_with_pin_impl(
            &env.folder,
            "246810",
            false,
            "different-device-id".to_string(),
            &env.keystore_dir,
            "dev-pin-1",
            &env.app_state,
            None,
        )
        .expect_err("mismatched device must fail with non-auth error");
        assert_ne!(non_auth_err.code, "error.auth.invalidPin");
        let after =
            get_profile_pin_status_impl(&env.folder, &env.keystore_dir, &env.app_state).unwrap();
        assert_eq!(
            after.failed_attempts, 2,
            "F23: non-auth error must revert the attempted increment (3 -> 2), never reset to 0"
        );
        assert_eq!(after.remaining_attempts, 3);
    }

    #[test]
    fn f24_confirm_forward_clock_advance_clears_drift_and_rejects_behind_seal() {
        struct MockTimeReset;
        impl Drop for MockTimeReset {
            fn drop(&mut self) {
                human_money_core::services::utils::set_mock_time(None);
            }
        }
        let _guard = MockTimeReset;
        let t0 = chrono::Utc::now();
        human_money_core::services::utils::set_mock_time(Some(t0.to_rfc3339()));

        let env = setup_pin_test_profile("f24_forward_clock", false, "dev-f24");
        let baseline = get_session_status_impl(&env.app_state).unwrap();
        assert!(!baseline.clock_drift_detected);
        assert!(!baseline.forward_clock_drift_detected);

        // Simulate +6y forward clock jump -> triggers forward drift flag on SessionStatusDto.
        let t_future = t0 + chrono::Duration::days(6 * 366);
        human_money_core::services::utils::set_mock_time(Some(t_future.to_rfc3339()));
        let forward_status = get_session_status_impl(&env.app_state).unwrap();
        assert!(forward_status.clock_drift_detected);
        assert!(
            forward_status.forward_clock_drift_detected,
            "F24: >5y forward clock jump must surface forward_clock_drift_detected == true"
        );

        // Moving behind seal timestamp must be rejected by confirm_forward_clock_advance_impl.
        human_money_core::services::utils::set_mock_time(Some(
            (t0 - chrono::Duration::minutes(10)).to_rfc3339(),
        ));
        let behind_err = confirm_forward_clock_advance_impl(Some(env.master_pw), &env.app_state)
            .expect_err("F24: must reject forward confirmation when clock is behind seal");
        assert!(
            !behind_err.message.is_empty(),
            "unexpected empty error on behind-seal confirmation"
        );

        // Confirming at t_future clears both drift flags and advances seal.
        human_money_core::services::utils::set_mock_time(Some(t_future.to_rfc3339()));
        let cleared =
            confirm_forward_clock_advance_impl(Some(env.master_pw), &env.app_state).unwrap();
        assert!(
            !cleared.clock_drift_detected && !cleared.forward_clock_drift_detected,
            "F24: confirm_forward_clock_advance must clear drift flags (got {cleared:?})"
        );
    }

    #[test]
    fn test_auto_logout_dual_clock_and_wake_bypass_prevention() {
        use crate::session::{SessionActivity, current_wall_ms};
        use std::time::{Duration, Instant};

        // 1. Unit invariant on SessionActivity::is_expired_at
        let t_mono = Instant::now();
        let t_wall = 1_700_000_000_000u64;
        let act = SessionActivity {
            last_activity_mono: t_mono,
            last_activity_wall_ms: t_wall,
        };
        assert!(!act.is_expired_at(900, t_mono + Duration::from_secs(899), t_wall + 899_000));
        assert!(!act.is_expired_at(0, t_mono + Duration::from_secs(99_999), t_wall + 99_999_000));
        // Wall-clock elapsed (simulating phone/laptop sleep where Instant froze) -> expired
        assert!(act.is_expired_at(900, t_mono, t_wall + 900_000));
        // Monotonic elapsed (simulating system clock rolled backwards) -> expired
        assert!(act.is_expired_at(
            900,
            t_mono + Duration::from_secs(900),
            t_wall.saturating_sub(500_000)
        ));

        // 2. Integration invariant: get_session_status_impl does NOT reset activity, and triggers full
        //    logout without deadlock when expired.
        let env = setup_pin_test_profile("auto_logout_status", false, "dev-auto-logout");
        {
            let mut svc = env.app_state.service.lock().unwrap();
            env.app_state
                .initialize_profile_session(&mut svc, env.master_pw)
                .unwrap();
        }
        let st_ok = get_session_status_impl(&env.app_state).unwrap();
        assert!(st_ok.is_unlocked);

        // Simulate sleep past default 900s (wall-clock jumped forward, monotonic stayed fresh)
        let now_m = Instant::now();
        let expired_wall = current_wall_ms().saturating_sub(901_000);
        env.app_state
            .set_session_activity_for_test(SessionActivity {
                last_activity_mono: now_m,
                last_activity_wall_ms: expired_wall,
            });

        let st_expired = get_session_status_impl(&env.app_state).unwrap();
        assert!(!st_expired.is_unlocked);
        assert!(!st_expired.has_cached_session);
        assert_eq!(st_expired.access_mode, "locked");
        assert!(
            !env.app_state.service.lock().unwrap().is_wallet_unlocked(),
            "auto-logout must lock Core AppService and wipe in-memory keys"
        );
        assert!(
            env.app_state.cache_security_policy().is_none(),
            "auto-logout must wipe profile caches"
        );

        // 3. Wake-from-sleep mouse-move bypass prevention:
        //    refresh_session_activity_impl after expiry must return false and logout instead of extending!
        let env2 = setup_pin_test_profile("auto_logout_refresh", false, "dev-auto-logout-2");
        {
            let mut svc = env2.app_state.service.lock().unwrap();
            env2.app_state
                .initialize_profile_session(&mut svc, env2.master_pw)
                .unwrap();
        }
        assert!(refresh_session_activity_impl(&env2.app_state));

        env2.app_state
            .set_session_activity_for_test(SessionActivity {
                last_activity_mono: Instant::now(),
                last_activity_wall_ms: current_wall_ms().saturating_sub(901_000),
            });
        assert!(
            !refresh_session_activity_impl(&env2.app_state),
            "refresh_session_activity_impl must reject expired sessions and trigger logout"
        );
        assert!(!env2.app_state.service.lock().unwrap().is_wallet_unlocked());

        // 4. Access-control invariant: DailyPay PIN session cannot disable or modify auto_logout settings
        let env_pin = setup_pin_test_profile("auto_logout_pin_acl", true, "dev-auto-logout-3");
        enable_profile_pin_impl(
            env_pin.master_pw,
            "246810",
            "dailyPay",
            &env_pin.folder,
            &env_pin.keystore_dir,
            "dev-auto-logout-3",
            &env_pin.app_state,
        )
        .unwrap();
        logout_impl(&env_pin.app_state);
        login_with_pin_impl(
            &env_pin.folder,
            "246810",
            false,
            "dev-auto-logout-3".to_string(),
            &env_pin.keystore_dir,
            "dev-auto-logout-3",
            &env_pin.app_state,
            None,
        )
        .unwrap();
        let pin_err = crate::services::settings_service::patch_security_policy_impl(
            crate::settings::SecurityPolicyPatch {
                auto_logout_seconds: Some(0),
                auto_logout_on_hide: Some(false),
                ..Default::default()
            },
            None,
            &env_pin.app_state,
        )
        .expect_err("DailyPay PIN session must not weaken auto_logout_seconds");
        assert_eq!(pin_err.code, "error.auth.insufficientAccessMode");
    }

    #[test]
    fn test_auto_logout_blocks_authorize_gates_and_prevents_resurrection() {
        use crate::session::{SessionActivity, current_wall_ms};
        use std::time::Instant;

        let env = setup_pin_test_profile("auto_logout_gates", true, "dev-auto-gates");
        {
            let mut svc = env.app_state.service.lock().unwrap();
            env.app_state
                .initialize_profile_session(&mut svc, env.master_pw)
                .unwrap();
        }

        // Positive baseline before expiry: authorize_and_lock & begin_session_op succeed
        assert!(env.app_state.begin_session_op().is_ok());
        assert!(
            env.app_state
                .authorize_and_lock(RequiredAccess::Unlocked, None)
                .is_ok()
        );

        // Expire session via wall-clock jump (no prior get_session_status or refresh call)
        env.app_state
            .set_session_activity_for_test(SessionActivity {
                last_activity_mono: Instant::now(),
                last_activity_wall_ms: current_wall_ms().saturating_sub(901_000),
            });

        let gate_err = env
            .app_state
            .authorize_and_lock(RequiredAccess::Unlocked, None)
            .err()
            .expect("expected WalletLocked after auto-logout");
        assert_eq!(gate_err.code, "error.wallet.locked");
        assert!(
            !env.app_state.service.lock().unwrap().is_wallet_unlocked(),
            "authorize_and_lock must enforce auto-logout and lock Core immediately"
        );

        // Re-login and expire again: verify unlock_session_impl and patch_security_policy_impl
        // cannot resurrect an expired session either.
        let env2 = setup_pin_test_profile("auto_logout_resurrect", true, "dev-auto-resurrect");
        {
            let mut svc = env2.app_state.service.lock().unwrap();
            env2.app_state
                .initialize_profile_session(&mut svc, env2.master_pw)
                .unwrap();
        }
        env2.app_state
            .set_session_activity_for_test(SessionActivity {
                last_activity_mono: Instant::now(),
                last_activity_wall_ms: current_wall_ms().saturating_sub(901_000),
            });

        let unlock_err = unlock_session_impl(env2.master_pw, &env2.app_state).unwrap_err();
        assert_eq!(unlock_err.code, "error.wallet.locked");

        let env3 = setup_pin_test_profile("auto_logout_patch_res", true, "dev-auto-patch-res");
        {
            let mut svc = env3.app_state.service.lock().unwrap();
            env3.app_state
                .initialize_profile_session(&mut svc, env3.master_pw)
                .unwrap();
        }
        env3.app_state
            .set_session_activity_for_test(SessionActivity {
                last_activity_mono: Instant::now(),
                last_activity_wall_ms: current_wall_ms().saturating_sub(901_000),
            });
        let patch_err = crate::services::settings_service::patch_security_policy_impl(
            crate::settings::SecurityPolicyPatch {
                auto_logout_seconds: Some(3600),
                ..Default::default()
            },
            Some(env3.master_pw.to_string()),
            &env3.app_state,
        )
        .unwrap_err();
        assert_eq!(patch_err.code, "error.wallet.locked");
    }

    struct MockBiometricBackend {
        available: bool,
        enroll_err: std::sync::Mutex<Option<crate::biometric::BiometricError>>,
        unwrap_err: std::sync::Mutex<Option<crate::biometric::BiometricError>>,
        secrets: std::sync::Mutex<HashMap<String, Vec<u8>>>,
        wiped_aliases: std::sync::Mutex<Vec<String>>,
        reset_aliases: std::sync::Mutex<Vec<String>>,
        last_unwrap_params: std::sync::Mutex<Option<(u8, u8)>>,
    }

    impl MockBiometricBackend {
        fn new(available: bool) -> Self {
            Self {
                available,
                enroll_err: std::sync::Mutex::new(None),
                unwrap_err: std::sync::Mutex::new(None),
                secrets: std::sync::Mutex::new(HashMap::new()),
                wiped_aliases: std::sync::Mutex::new(Vec::new()),
                reset_aliases: std::sync::Mutex::new(Vec::new()),
                last_unwrap_params: std::sync::Mutex::new(None),
            }
        }
    }

    impl crate::biometric::BiometricBackend for MockBiometricBackend {
        fn is_available(&self) -> bool {
            self.available
        }

        fn enroll_secret(
            &self,
            alias: &str,
            secret_bytes: &[u8],
            _prompt: &crate::biometric::BiometricPromptText,
        ) -> Result<crate::biometric::BiometricEnrollOutput, crate::biometric::BiometricError>
        {
            if let Some(err) = self.enroll_err.lock().unwrap().take() {
                return Err(err);
            }
            self.secrets
                .lock()
                .unwrap()
                .insert(alias.to_string(), secret_bytes.to_vec());
            Ok(crate::biometric::BiometricEnrollOutput {
                iv_b64: "bW9ja19pdg==".to_string(),
                ciphertext_b64: "bW9ja19jdA==".to_string(),
            })
        }

        fn unwrap_secret(
            &self,
            alias: &str,
            _iv_b64: &str,
            _ciphertext_b64: &str,
            _prompt: &crate::biometric::BiometricPromptText,
            prior_attempts: u8,
            max_attempts: u8,
        ) -> Result<zeroize::Zeroizing<Vec<u8>>, crate::biometric::BiometricError> {
            *self.last_unwrap_params.lock().unwrap() = Some((prior_attempts, max_attempts));
            if let Some(err) = self.unwrap_err.lock().unwrap().take() {
                return Err(err);
            }
            self.secrets
                .lock()
                .unwrap()
                .get(alias)
                .cloned()
                .map(zeroize::Zeroizing::new)
                .ok_or(crate::biometric::BiometricError::Invalidated)
        }

        fn reset_attempts(&self, alias: &str) {
            self.reset_aliases.lock().unwrap().push(alias.to_string());
        }

        fn wipe_key(&self, alias: &str) {
            self.secrets.lock().unwrap().remove(alias);
            self.wiped_aliases.lock().unwrap().push(alias.to_string());
        }
    }

    #[test]
    fn purge_retained_mnemonic_impl_validates_three_distinct_words_without_leaking() {
        let env = setup_pin_test_profile("purge_words", true, "dev-purge");
        let phrase = {
            let svc = env.app_state.service.lock().unwrap();
            svc.export_mnemonic(env.master_pw).unwrap().unwrap().0
        };
        let words: Vec<&str> = phrase.split_whitespace().collect();
        assert_eq!(words.len(), 12);

        // Wrong count (2 words) rejected without purging
        let two_words = vec![
            ConfirmedMnemonicWord {
                index: 1,
                word: words[0].to_string(),
            },
            ConfirmedMnemonicWord {
                index: 2,
                word: words[1].to_string(),
            },
        ];
        let err_count =
            purge_retained_mnemonic_impl(env.master_pw, &two_words, &env.app_state).unwrap_err();
        assert_eq!(err_count.code, "error.auth.mnemonicConfirmationMismatch");

        // Duplicate index rejected without purging
        let dup_words = vec![
            ConfirmedMnemonicWord {
                index: 1,
                word: words[0].to_string(),
            },
            ConfirmedMnemonicWord {
                index: 1,
                word: words[0].to_string(),
            },
            ConfirmedMnemonicWord {
                index: 3,
                word: words[2].to_string(),
            },
        ];
        let err_dup =
            purge_retained_mnemonic_impl(env.master_pw, &dup_words, &env.app_state).unwrap_err();
        assert_eq!(err_dup.code, "error.auth.mnemonicConfirmationMismatch");

        // Wrong word rejected and error message never leaks real word
        let wrong_words = vec![
            ConfirmedMnemonicWord {
                index: 1,
                word: words[0].to_string(),
            },
            ConfirmedMnemonicWord {
                index: 5,
                word: "wrongwordxyz".to_string(),
            },
            ConfirmedMnemonicWord {
                index: 12,
                word: words[11].to_string(),
            },
        ];
        let err_wrong =
            purge_retained_mnemonic_impl(env.master_pw, &wrong_words, &env.app_state).unwrap_err();
        assert_eq!(err_wrong.code, "error.auth.mnemonicConfirmationMismatch");
        assert!(
            !err_wrong.message.contains(words[4]),
            "error message must never leak actual recovery words"
        );
        {
            let svc = env.app_state.service.lock().unwrap();
            assert!(svc.has_retained_mnemonic().unwrap());
        }

        // Exact 3 valid words (case/whitespace normalized) succeed and flip retained flag to false
        let ok_words = vec![
            ConfirmedMnemonicWord {
                index: 1,
                word: format!(" {} ", words[0].to_uppercase()),
            },
            ConfirmedMnemonicWord {
                index: 5,
                word: words[4].to_string(),
            },
            ConfirmedMnemonicWord {
                index: 12,
                word: words[11].to_string(),
            },
        ];
        assert!(purge_retained_mnemonic_impl(env.master_pw, &ok_words, &env.app_state).unwrap());
        {
            let svc = env.app_state.service.lock().unwrap();
            assert!(!svc.has_retained_mnemonic().unwrap());
            assert_eq!(svc.export_mnemonic(env.master_pw).unwrap(), None);
        }
        // Idempotent once already removed
        assert!(!purge_retained_mnemonic_impl(env.master_pw, &ok_words, &env.app_state).unwrap());
    }

    #[test]
    fn biometric_daily_auth_lifecycle_cancel_invalidation_lockout_and_pin_switch() {
        let env = setup_pin_test_profile("bio_lifecycle", true, "dev-bio-1");
        let mock = MockBiometricBackend::new(true);
        let prompt = crate::biometric::BiometricPromptText::default();
        let alias = pin_keystore::biometric_key_alias(&env.folder);

        // 1. Cancel during enroll leaves profile untouched with no daily auth entry
        *mock.enroll_err.lock().unwrap() = Some(crate::biometric::BiometricError::Cancelled {
            failed_attempts: 0,
        });
        let cancel_enroll = enable_profile_biometric_impl(
            env.master_pw,
            &env.folder,
            &env.keystore_dir,
            &prompt,
            &mock,
            &env.app_state,
        )
        .unwrap_err();
        assert_eq!(cancel_enroll.code, "error.auth.biometricCancelled");
        assert!(
            pin_keystore::get_entry(&env.keystore_dir, &env.folder)
                .unwrap()
                .is_none()
        );

        // 2. Enable biometric succeeds and reports method == "biometric"
        let status = enable_profile_biometric_impl(
            env.master_pw,
            &env.folder,
            &env.keystore_dir,
            &prompt,
            &mock,
            &env.app_state,
        )
        .unwrap();
        assert!(status.enabled);
        assert_eq!(status.method, "biometric");
        assert!(status.biometric_available);
        let fetched = get_profile_pin_status_with_backend(
            &env.folder,
            &env.keystore_dir,
            &env.app_state,
            &mock,
        )
        .unwrap();
        assert_eq!(fetched.method, "biometric");

        // 3. Logout + cancel login keeps biometric entry intact
        logout_impl(&env.app_state);
        *mock.unwrap_err.lock().unwrap() = Some(crate::biometric::BiometricError::Cancelled {
            failed_attempts: 0,
        });
        let cancel_login = login_with_biometric_impl(
            &env.folder,
            false,
            "dev-bio-1".to_string(),
            &env.keystore_dir,
            &prompt,
            &mock,
            &env.app_state,
            None,
        )
        .unwrap_err();
        assert_eq!(cancel_login.code, "error.auth.biometricCancelled");
        assert!(
            pin_keystore::get_entry(&env.keystore_dir, &env.folder)
                .unwrap()
                .is_some()
        );

        // 4. Successful biometric login grants DailyPay and unlock supports timeout=0 one-shot grant
        let mode = login_with_biometric_impl(
            &env.folder,
            false,
            "dev-bio-1".to_string(),
            &env.keystore_dir,
            &prompt,
            &mock,
            &env.app_state,
            None,
        )
        .unwrap();
        assert_eq!(mode, "dailyPay");
        {
            let mut svc = env.app_state.service.lock().unwrap();
            svc.lock_session();
        }
        let unlocked = unlock_session_with_biometric_impl(
            &env.folder,
            &env.keystore_dir,
            &prompt,
            &mock,
            &env.app_state,
        )
        .unwrap();
        assert_eq!(unlocked.access_mode, "dailyPay");

        // 5. System biometric change (Invalidated) wipes keystore, Android alias, and Core slot
        *mock.unwrap_err.lock().unwrap() = Some(crate::biometric::BiometricError::Invalidated);
        let inv_err = unlock_session_with_biometric_impl(
            &env.folder,
            &env.keystore_dir,
            &prompt,
            &mock,
            &env.app_state,
        )
        .unwrap_err();
        assert_eq!(inv_err.code, "error.auth.biometricInvalidated");
        assert!(
            pin_keystore::get_entry(&env.keystore_dir, &env.folder)
                .unwrap()
                .is_none()
        );
        assert!(mock.wiped_aliases.lock().unwrap().contains(&alias));
        {
            let svc = env.app_state.service.lock().unwrap();
            assert!(!svc.has_secondary_auth(&env.folder).unwrap());
        }

        // 6. Re-login with master password after Core locked the wiped DailyPay session,
        // re-enable biometric, then verify Lockout wipes everything symmetrically.
        {
            let mut svc = env.app_state.service.lock().unwrap();
            assert!(
                !svc.is_wallet_unlocked(),
                "Core must lock active DailyPay session when secondary slot is wiped"
            );
            svc.login(&env.folder, env.master_pw, false, "dev-bio-1".to_string())
                .unwrap();
            env.app_state
                .initialize_profile_session(&mut svc, env.master_pw)
                .unwrap();
        }
        enable_profile_biometric_impl(
            env.master_pw,
            &env.folder,
            &env.keystore_dir,
            &prompt,
            &mock,
            &env.app_state,
        )
        .unwrap();
        logout_impl(&env.app_state);
        *mock.unwrap_err.lock().unwrap() = Some(crate::biometric::BiometricError::Lockout);
        let lock_err = login_with_biometric_impl(
            &env.folder,
            false,
            "dev-bio-1".to_string(),
            &env.keystore_dir,
            &prompt,
            &mock,
            &env.app_state,
            None,
        )
        .unwrap_err();
        assert_eq!(lock_err.code, "error.auth.biometricWipedLockout");
        assert!(
            pin_keystore::get_entry(&env.keystore_dir, &env.folder)
                .unwrap()
                .is_none()
        );
        {
            let svc = env.app_state.service.lock().unwrap();
            assert!(!svc.has_secondary_auth(&env.folder).unwrap());
        }
    }

    #[test]
    fn biometric_desynced_secret_immediately_wipes_alias_and_slot() {
        let env = setup_pin_test_profile("bio_desync", true, "dev-bio-desync");
        let mock = MockBiometricBackend::new(true);
        let prompt = crate::biometric::BiometricPromptText::default();
        let alias = pin_keystore::biometric_key_alias(&env.folder);

        enable_profile_biometric_impl(
            env.master_pw,
            &env.folder,
            &env.keystore_dir,
            &prompt,
            &mock,
            &env.app_state,
        )
        .unwrap();
        logout_impl(&env.app_state);
        mock.wiped_aliases.lock().unwrap().clear();
        mock.secrets
            .lock()
            .unwrap()
            .insert(alias.clone(), vec![0xAA; 32]);

        let desync_err = login_with_biometric_impl(
            &env.folder,
            false,
            "dev-bio-desync".to_string(),
            &env.keystore_dir,
            &prompt,
            &mock,
            &env.app_state,
            None,
        )
        .unwrap_err();
        assert_eq!(desync_err.code, "error.auth.biometricInvalidated");
        assert!(
            mock.wiped_aliases.lock().unwrap().contains(&alias),
            "desynced biometric secret must immediately wipe Android Keystore alias"
        );
        assert!(
            pin_keystore::get_entry(&env.keystore_dir, &env.folder)
                .unwrap()
                .is_none()
        );
        {
            let svc = env.app_state.service.lock().unwrap();
            assert!(!svc.has_secondary_auth(&env.folder).unwrap());
        }
    }

    #[test]
    fn biometric_login_persists_strikes_and_resets_on_master_password() {
        let env = setup_pin_test_profile("bio_strikes_login", true, "dev-bio-strikes-l");
        let mock = MockBiometricBackend::new(true);
        let prompt = crate::biometric::BiometricPromptText::default();
        let alias = pin_keystore::biometric_key_alias(&env.folder);

        enable_profile_biometric_impl(
            env.master_pw,
            &env.folder,
            &env.keystore_dir,
            &prompt,
            &mock,
            &env.app_state,
        )
        .unwrap();
        logout_impl(&env.app_state);

        // Pure cancel (0 failed attempts) leaves counter at 0
        *mock.unwrap_err.lock().unwrap() = Some(crate::biometric::BiometricError::Cancelled {
            failed_attempts: 0,
        });
        let pure_cancel = login_with_biometric_impl(
            &env.folder,
            false,
            "dev-bio-strikes-l".to_string(),
            &env.keystore_dir,
            &prompt,
            &mock,
            &env.app_state,
            None,
        )
        .unwrap_err();
        assert_eq!(pure_cancel.code, "error.auth.biometricCancelled");
        assert_eq!(
            pin_keystore::get_entry(&env.keystore_dir, &env.folder)
                .unwrap()
                .unwrap()
                .failed_attempts(),
            0
        );

        // Cancel after 3 strikes persists 3 and forwards prior_attempts=3 on next prompt
        *mock.unwrap_err.lock().unwrap() = Some(crate::biometric::BiometricError::Cancelled {
            failed_attempts: 3,
        });
        let cancel_3 = login_with_biometric_impl(
            &env.folder,
            false,
            "dev-bio-strikes-l".to_string(),
            &env.keystore_dir,
            &prompt,
            &mock,
            &env.app_state,
            None,
        )
        .unwrap_err();
        assert_eq!(cancel_3.code, "error.auth.biometricCancelled");
        assert_eq!(
            pin_keystore::get_entry(&env.keystore_dir, &env.folder)
                .unwrap()
                .unwrap()
                .failed_attempts(),
            3
        );

        *mock.unwrap_err.lock().unwrap() = Some(crate::biometric::BiometricError::Cancelled {
            failed_attempts: 4,
        });
        let cancel_4 = login_with_biometric_impl(
            &env.folder,
            false,
            "dev-bio-strikes-l".to_string(),
            &env.keystore_dir,
            &prompt,
            &mock,
            &env.app_state,
            None,
        )
        .unwrap_err();
        assert_eq!(cancel_4.code, "error.auth.biometricCancelled");
        assert_eq!(
            *mock.last_unwrap_params.lock().unwrap(),
            Some((3, MAX_PIN_ATTEMPTS))
        );
        assert_eq!(
            pin_keystore::get_entry(&env.keystore_dir, &env.folder)
                .unwrap()
                .unwrap()
                .failed_attempts(),
            4
        );

        // Master password verification resets both pin_keystore counter AND Android backend strikes
        on_master_password_verified(&env.keystore_dir, &env.folder, &mock);
        assert_eq!(
            pin_keystore::get_entry(&env.keystore_dir, &env.folder)
                .unwrap()
                .unwrap()
                .failed_attempts(),
            0
        );
        assert!(mock.reset_aliases.lock().unwrap().contains(&alias));
    }

    #[test]
    fn biometric_unlock_persists_strikes_keeps_them_on_non_auth_error_and_wipes_at_max() {
        let env = setup_pin_test_profile("bio_strikes_unlock", true, "dev-bio-strikes-u");
        let mock = MockBiometricBackend::new(true);
        let prompt = crate::biometric::BiometricPromptText::default();
        let alias = pin_keystore::biometric_key_alias(&env.folder);

        enable_profile_biometric_impl(
            env.master_pw,
            &env.folder,
            &env.keystore_dir,
            &prompt,
            &mock,
            &env.app_state,
        )
        .unwrap();
        logout_impl(&env.app_state);
        login_with_biometric_impl(
            &env.folder,
            false,
            "dev-bio-strikes-u".to_string(),
            &env.keystore_dir,
            &prompt,
            &mock,
            &env.app_state,
            None,
        )
        .unwrap();
        {
            let mut svc = env.app_state.service.lock().unwrap();
            svc.lock_session();
        }

        *mock.unwrap_err.lock().unwrap() = Some(crate::biometric::BiometricError::Cancelled {
            failed_attempts: 4,
        });
        let unlock_cancel_4 = unlock_session_with_biometric_impl(
            &env.folder,
            &env.keystore_dir,
            &prompt,
            &mock,
            &env.app_state,
        )
        .unwrap_err();
        assert_eq!(unlock_cancel_4.code, "error.auth.biometricCancelled");
        assert_eq!(
            pin_keystore::get_entry(&env.keystore_dir, &env.folder)
                .unwrap()
                .unwrap()
                .failed_attempts(),
            4
        );

        // A non-auth error (e.g. fork lock) must NOT decrement the genuine strike count of 4
        {
            let mut svc = env.app_state.service.lock().unwrap();
            let err = handle_biometric_verification_failure(
                human_money_core::Error::App(
                    human_money_core::error::AppError::DeviceMismatch {
                        message: "fork".to_string(),
                    },
                ),
                &mock,
                &mut svc,
                &env.folder,
                &env.keystore_dir,
                &env.app_state,
                true,
            );
            assert_eq!(err.code, "error.internal.unknown");
            assert!(err.message.contains("fork"));
        }
        assert_eq!(
            pin_keystore::get_entry(&env.keystore_dir, &env.folder)
                .unwrap()
                .unwrap()
                .failed_attempts(),
            4,
            "non-auth error after biometric unlock must never decrement genuine prior strikes"
        );

        // 5th strike reported via Cancelled triggers full symmetric wipe + Lockout error
        *mock.unwrap_err.lock().unwrap() = Some(crate::biometric::BiometricError::Cancelled {
            failed_attempts: MAX_PIN_ATTEMPTS,
        });
        let wipe_err = unlock_session_with_biometric_impl(
            &env.folder,
            &env.keystore_dir,
            &prompt,
            &mock,
            &env.app_state,
        )
        .unwrap_err();
        assert_eq!(wipe_err.code, "error.auth.biometricWipedLockout");
        assert!(
            pin_keystore::get_entry(&env.keystore_dir, &env.folder)
                .unwrap()
                .is_none()
        );
        assert!(mock.wiped_aliases.lock().unwrap().contains(&alias));
    }
}
