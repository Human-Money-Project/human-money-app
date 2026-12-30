use super::*;
use crate::models::{BackupDeltaContainer, MnemonicLanguage};
use crate::services::{common::normalize_sync_url, fs_helpers::record_profile_metadata_in_dir};
use chrono::Utc;
use human_money_core::{
    app_service::AppService,
    models::backup::{BackupProtection, BackupRestoreCredentials},
    AuthMethod, FileStorage,
};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
};

const PHRASE: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

struct TempDirGuard(PathBuf);

impl std::ops::Deref for TempDirGuard {
    type Target = Path;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl AsRef<Path> for TempDirGuard {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn temp_test_dir(name: &str) -> TempDirGuard {
    let p = std::env::temp_dir().join(format!(
        "humoco_backup_test_{}_{}",
        name,
        uuid::Uuid::new_v4()
    ));
    fs::create_dir_all(&p).unwrap();
    TempDirGuard(p)
}

fn setup_test_app(dir: &Path, profile_name: &str, password: &str) -> AppService {
    let mut service = AppService::new(dir).unwrap();
    service
        .create_profile(
            profile_name,
            PHRASE,
            None,
            password,
            human_money_core::MnemonicLanguage::English,
            "device-test-1".into(),
            true,
            human_money_core::ProfileCreationOrigin::Fresh,
        )
        .unwrap();
    service
}

fn export_backup_file_for_test(
    destination_path: &Path,
    protection: BackupProtection<'_>,
    password: Option<&str>,
    service: &mut AppService,
    custom_standards: HashMap<String, String>,
) -> Result<crate::models::FrontendBackupSummaryDto, FrontendError> {
    let mut exported =
        build_portable_backup_container_impl(protection, password, service, custom_standards)?;
    crate::services::fs_helpers::write_file_atomic(
        destination_path,
        exported.container_json.as_bytes(),
    )?;
    exported.summary.destination_path = destination_path.to_string_lossy().to_string();
    Ok(exported.summary)
}

#[test]
fn test_file_backup_roundtrip_mnemonic_and_password() {
    let base_dir = temp_test_dir("file_roundtrip");
    let wallet_dir = base_dir.join("wallet");
    let password = "TestPassword123!";
    let mut service = setup_test_app(&wallet_dir, "Alice Test", password);

    // 1. MnemonicOnly file export
    let mnemonic_export_file = base_dir.join("mnemonic_backup.hmcbackup");
    let mut custom_stds = HashMap::new();
    custom_stds.insert("test_std".to_string(), "name = 'Test Standard'".to_string());
    let summary1 = export_backup_file_for_test(
        &mnemonic_export_file,
        BackupProtection::MnemonicOnly,
        Some(password),
        &mut service,
        custom_stds.clone(),
    )
    .unwrap();
    assert!(summary1.total_blobs > 0);
    assert_eq!(summary1.custom_standard_count, 1);

    // Probe mnemonic backup
    let probe1 = probe_wallet_backup_impl(&mnemonic_export_file.to_string_lossy()).unwrap();
    assert_eq!(probe1.source_kind, "file");
    assert_eq!(probe1.protection_mode, "mnemonic");
    assert!(!probe1.supports_password_restore);
    assert!(probe1.supports_mnemonic_restore);
    assert_eq!(probe1.custom_standard_count, 1);

    // Inspect mnemonic backup
    let creds_mn = BackupRestoreCredentials::Mnemonic {
        phrase: PHRASE,
        passphrase: None,
        language: human_money_core::MnemonicLanguage::English,
    };
    let inspect1 = inspect_backup_with_collision_impl(
        &mnemonic_export_file,
        &creds_mn,
        &service,
        None,
        None,
        &HashMap::new(),
    )
    .unwrap();
    assert_eq!(inspect1.profile_name, "Alice Test");

    // Restore mnemonic backup into a new service
    let restore_dir1 = base_dir.join("restore_mnemonic");
    let mut restore_service1 = AppService::new(&restore_dir1).unwrap();
    let (outcome1, restored_name1, _) = restore_backup_impl(
        &mnemonic_export_file,
        creds_mn,
        "NewPassword456!",
        "inst_1".to_string(),
        &mut restore_service1,
    )
    .unwrap();
    assert_eq!(restored_name1, "Alice Test");
    assert!(outcome1.folder_name.starts_with("restore_"));

    // 2. CustomBackupPassword file export
    let pwd_export_file = base_dir.join("pwd_backup.hmcbackup");
    let backup_pwd = "MySecretBackupPassword!";
    let summary2 = export_backup_file_for_test(
        &pwd_export_file,
        BackupProtection::CustomBackupPassword(backup_pwd),
        Some(password),
        &mut service,
        custom_stds,
    )
    .unwrap();
    assert!(summary2.total_blobs > 0);

    // Probe password backup
    let probe2 = probe_wallet_backup_impl(&pwd_export_file.to_string_lossy()).unwrap();
    assert_eq!(probe2.protection_mode, "backup_password");
    assert!(probe2.supports_password_restore);
    assert!(probe2.supports_mnemonic_restore);

    // Inspect with password
    let creds_pwd = BackupRestoreCredentials::BackupPassword(backup_pwd);
    let inspect2 = inspect_backup_with_collision_impl(
        &pwd_export_file,
        &creds_pwd,
        &service,
        None,
        None,
        &HashMap::new(),
    )
    .unwrap();
    assert_eq!(inspect2.profile_name, "Alice Test");

    // Inspect with mnemonic (dual recovery slot!)
    let inspect2_mn = inspect_backup_with_collision_impl(
        &pwd_export_file,
        &BackupRestoreCredentials::Mnemonic {
            phrase: PHRASE,
            passphrase: None,
            language: human_money_core::MnemonicLanguage::English,
        },
        &service,
        None,
        None,
        &HashMap::new(),
    )
    .unwrap();
    assert_eq!(inspect2_mn.profile_name, "Alice Test");

    // Restore password backup
    let restore_dir2 = base_dir.join("restore_pwd");
    let mut restore_service2 = AppService::new(&restore_dir2).unwrap();
    let (_outcome2, restored_name2, _) = restore_backup_impl(
        &pwd_export_file,
        creds_pwd,
        "NewPassword789!",
        "inst_2".to_string(),
        &mut restore_service2,
    )
    .unwrap();
    assert_eq!(restored_name2, "Alice Test");
}

#[test]
fn test_differential_folder_sync_and_restore() {
    let base_dir = temp_test_dir("folder_diff");
    let wallet_dir = base_dir.join("wallet");
    let sync_dir = base_dir.join("sync_folder");
    let password = "TestPassword123!";
    let mut service = setup_test_app(&wallet_dir, "Bob Diff", password);

    // 1. Initial sync
    let summary1 = sync_backup_folder_impl(
        &sync_dir,
        "mnemonic",
        BackupProtection::MnemonicOnly,
        Some(password),
        false,
        &mut service,
        HashMap::new(),
    )
    .unwrap();
    assert!(summary1.changed_blobs > 0);
    assert!(sync_dir.join("manifest.enc").exists());
    assert!(sync_dir.join("blobs").exists());

    // Probe folder
    let probe = probe_wallet_backup_impl(&sync_dir.to_string_lossy()).unwrap();
    assert_eq!(probe.source_kind, "folder");
    assert_eq!(probe.protection_mode, "mnemonic");
    assert_eq!(probe.blob_count, summary1.total_blobs);

    // 2. Second sync with unchanged state -> 0 changed blobs!
    let summary2 = sync_backup_folder_impl(
        &sync_dir,
        "mnemonic",
        BackupProtection::MnemonicOnly,
        Some(password),
        false,
        &mut service,
        HashMap::new(),
    )
    .unwrap();
    assert_eq!(summary2.changed_blobs, 0);
    assert_eq!(summary2.deleted_blobs, 0);
    assert_eq!(summary2.total_blobs, summary1.total_blobs);

    // 3. Restore from folder
    let restore_dir = base_dir.join("restore_folder");
    let mut restore_service = AppService::new(&restore_dir).unwrap();
    let creds = BackupRestoreCredentials::Mnemonic {
        phrase: PHRASE,
        passphrase: None,
        language: human_money_core::MnemonicLanguage::English,
    };
    let (outcome, name, _) = restore_backup_impl(
        &sync_dir,
        creds,
        "NewPasswordFolder!",
        "inst_f".to_string(),
        &mut restore_service,
    )
    .unwrap();
    assert_eq!(name, "Bob Diff");
    assert!(outcome.folder_name.starts_with("restore_"));
}

#[test]
fn test_tampered_blob_hash_rejected_on_restore() {
    // Invariant: Restoring an untampered backup succeeds, whereas flipping any byte in a stored
    // blob must fail integrity verification with a Backup blob hash mismatch error.
    let base_dir = temp_test_dir("tamper_test");
    let wallet_dir = base_dir.join("wallet");
    let sync_dir = base_dir.join("sync_folder");
    let password = "TestPassword123!";
    let mut service = setup_test_app(&wallet_dir, "Tamper User", password);

    sync_backup_folder_impl(
        &sync_dir,
        "mnemonic",
        BackupProtection::MnemonicOnly,
        Some(password),
        false,
        &mut service,
        HashMap::new(),
    )
    .unwrap();

    // Positive baseline before tampering
    let make_creds = || BackupRestoreCredentials::Mnemonic {
        phrase: PHRASE,
        passphrase: None,
        language: human_money_core::MnemonicLanguage::English,
    };
    let mut ok_service = AppService::new(&base_dir.join("restore_ok")).unwrap();
    let (_, ok_name, _) = restore_backup_impl(
        &sync_dir,
        make_creds(),
        "NewPasswordOk!",
        "inst_ok".to_string(),
        &mut ok_service,
    )
    .expect("untampered backup folder baseline must restore");
    assert_eq!(ok_name, "Tamper User");

    // Tamper a concrete non-empty blob inside blobs/ without conditional skipping
    let blob_path = fs::read_dir(sync_dir.join("blobs"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|p| p.is_file() && fs::metadata(p).map(|m| m.len() > 0).unwrap_or(false))
        .expect("Expected at least one non-empty blob to tamper");
    let mut data = fs::read(&blob_path).unwrap();
    data[0] ^= 0xFF;
    fs::write(&blob_path, data).unwrap();

    // Attempt restore -> must fail with hash mismatch error
    let mut restore_service = AppService::new(&base_dir.join("restore_tampered")).unwrap();
    let err = restore_backup_impl(
        &sync_dir,
        make_creds(),
        "NewPasswordTamper!",
        "inst_t".to_string(),
        &mut restore_service,
    )
    .expect_err("tampered blob must be rejected on restore");
    assert!(
        err.message.contains("Backup blob hash mismatch"),
        "expected Backup blob hash mismatch, got: {}",
        err.message
    );
}

#[test]
fn test_auto_backup_usb_protection_folder_disconnected() {
    // Invariant: When auto_backup_enabled is true and backup_sync_folder points to a missing
    // drive/directory, run_auto_backup_sync_with_standards_impl MUST NOT create it, MUST mark
    // backup_dirty=true and return status="disconnected"; once present, it syncs and returns "ok".
    let base_dir = temp_test_dir("usb_protection");
    let non_existent_usb = base_dir.join("media").join("usb_token_offline");
    let password = "TestPassword123!";
    let mut service = setup_test_app(&base_dir.join("wallet"), "Alice USB", password);
    service.unlock_session(password, 3600).unwrap();
    let state = crate::test_support::create_test_state(service);
    {
        let mut s = state.lock_service().unwrap();
        state
            .mutate_security_policy(&mut s, Some(password), |p| {
                p.auto_backup_enabled = true;
                p.backup_protection_mode = Some("mnemonic".to_string());
                p.backup_sync_folder = Some(non_existent_usb.to_string_lossy().to_string());
            })
            .unwrap();
        state
            .mutate_internal_lifecycle(&mut s, Some(password), |lc| {
                lc.backup_dirty = false;
            })
            .unwrap();
    }

    let disconnected_dto = run_auto_backup_sync_with_standards_impl(&state, HashMap::new).unwrap();
    assert_eq!(disconnected_dto.status, "disconnected");
    assert!(disconnected_dto.backup_dirty);
    assert!(
        !non_existent_usb.exists(),
        "USB path must NOT be created by auto-backup when disconnected"
    );
    let lc_disconnected = state
        .get_or_load_internal_lifecycle_locked(Some(password))
        .unwrap();
    assert!(lc_disconnected.backup_dirty);

    // Positive baseline: mount the USB directory -> auto-backup syncs cleanly and clears dirty flag
    fs::create_dir_all(&non_existent_usb).unwrap();
    let connected_dto = run_auto_backup_sync_with_standards_impl(&state, HashMap::new).unwrap();
    assert_eq!(connected_dto.status, "ok");
    assert!(!connected_dto.backup_dirty);
    let profile_folder = state
        .lock_service()
        .unwrap()
        .active_profile_folder_name()
        .unwrap();
    assert!(non_existent_usb
        .join(&profile_folder)
        .join("manifest.enc")
        .exists());
    assert!(connected_dto.changed_blobs.is_some_and(|c| c > 0));
}

#[test]
fn test_is_older_than_14_days() {
    assert!(is_older_than_14_days(&None));
    assert!(is_older_than_14_days(&Some(
        "invalid-timestamp".to_string()
    )));

    let recent = (Utc::now() - chrono::Duration::days(2)).to_rfc3339();
    assert!(!is_older_than_14_days(&Some(recent)));

    let old = (Utc::now() - chrono::Duration::days(16)).to_rfc3339();
    assert!(is_older_than_14_days(&Some(old)));
}

async fn export_and_finalize_restore_for_test(
    base_dir: &Path,
    tag: &str,
    src_svc: &mut AppService,
    password: &str,
) -> (crate::models::FrontendRestoreOutcomeDto, crate::AppState) {
    let bkp_file = base_dir.join(format!("{tag}.hmcbackup"));
    export_backup_file_for_test(
        &bkp_file,
        BackupProtection::MnemonicOnly,
        Some(password),
        src_svc,
        HashMap::new(),
    )
    .unwrap();
    let restore_dir = base_dir.join(format!("{tag}_restore"));
    let state = crate::test_support::create_test_state(AppService::new(&restore_dir).unwrap());
    let (outcome, _) = super::finalize_restored_wallet_and_reconcile_l2(
        &bkp_file,
        BackupRestoreCredentials::Mnemonic {
            phrase: PHRASE,
            passphrase: None,
            language: human_money_core::MnemonicLanguage::English,
        },
        password,
        format!("inst-{tag}"),
        None,
        &restore_dir,
        &base_dir.join(format!("{tag}_stds")),
        &base_dir.join(format!("{tag}_tmp")),
        &state,
        None,
        None,
    )
    .await
    .unwrap();
    (outcome, state)
}

#[tokio::test]
async fn test_restore_anchored_voucher_offline_sets_pending_l2_reconciliation_and_blocks_spend() {
    use ed25519_dalek::{Signer, SigningKey};
    use human_money_core::humoco_proto::{
        encode_quarter,
        manifest::{AnchorManifest, GenesisTicket},
    };
    use human_money_core::models::profile::PublicProfile;
    use human_money_core::models::voucher::{NewVoucherData, ValueDefinition};
    use human_money_core::services::l2_gateway;

    // Invariant: Restoring a wallet containing an active L2-anchored voucher when its lock server
    // is unreachable MUST keep pending_restore_l2_reconciliation=true and fail spend gating,
    // whereas restoring an unanchored wallet clears pending_restore_l2_reconciliation=false.
    let base_dir = temp_test_dir("restore_pending_l2_reconcile");
    let password = "TestPassword123!";
    let std_toml = human_money_core::test_utils::REGULAR_TEST_STANDARD_TOML.clone();

    // 1. Positive baseline: wallet with only unanchored (N=0) voucher clears reconciliation gate
    let mut svc_clean = setup_test_app(&base_dir.join("clean_src"), "Alice Clean", password);
    let clean_uid = svc_clean
        .with_wallet(|w| w.get_user_id().to_string())
        .unwrap();
    svc_clean
        .create_new_voucher(
            &std_toml,
            NewVoucherData {
                creator_profile: PublicProfile {
                    id: Some(clean_uid),
                    ..Default::default()
                },
                nominal_value: ValueDefinition {
                    amount: "20".into(),
                    ..Default::default()
                },
                layer2_anchor: None,
                ..Default::default()
            },
            Some(password),
        )
        .unwrap();
    let (clean_outcome, clean_state) =
        export_and_finalize_restore_for_test(&base_dir, "clean", &mut svc_clean, password).await;
    assert_eq!(clean_outcome.active_voucher_queries_count, 0);
    assert_eq!(clean_outcome.restored_active_vouchers_count, 0);
    assert_eq!(clean_outcome.restored_pending_confirmation_count, 1);
    assert_eq!(
        clean_outcome.l2_reconciliation_status,
        "no_anchored_vouchers"
    );
    let clean_lc = clean_state
        .get_or_load_internal_lifecycle_locked(Some(password))
        .unwrap();
    assert!(!clean_lc.pending_restore_l2_reconciliation);
    {
        let mut s = clean_state.lock_service().unwrap();
        crate::services::common::ensure_restore_l2_reconciled(&clean_state, &mut s, Some(password))
            .expect("unanchored restore must pass spend reconciliation gate");
    }

    // 2. Wallet with active L2-anchored voucher whose lock server refuses connection (offline)
    let dead_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let dead_port = dead_listener.local_addr().unwrap().port();
    drop(dead_listener);

    let mut svc_l2 = setup_test_app(&base_dir.join("l2_src"), "Alice L2", password);
    let l2_uid = svc_l2.with_wallet(|w| w.get_user_id().to_string()).unwrap();
    let anchor_nonce = [44u8; 32];
    let creator_mig_pub = svc_l2
        .with_wallet_and_identity(|_, id| {
            l2_gateway::derive_anchor_root_signing_key(id, &anchor_nonce)
                .map(|k| k.verifying_key().to_bytes())
        })
        .unwrap()
        .unwrap();
    let sk = SigningKey::from_bytes(&[77u8; 32]);
    let retain_q = encode_quarter(2035, 4).unwrap();
    let manifest = AnchorManifest {
        server: crate::sync_client::signed_server_entry_for_test(
            format!("http://127.0.0.1:{}/sync.php", dead_port),
            format!("http://127.0.0.1:{}/d", dead_port),
            &sk,
            sk.verifying_key().to_bytes(),
        ),
        creator_root_pub: creator_mig_pub,
        issued_at_ms: 1_760_000_000_000,
        retain_until_quarter: retain_q,
    };
    let anchor_id = manifest.anchor_id().unwrap();
    let mut ticket = GenesisTicket {
        anchor_id,
        retain_until_quarter: retain_q,
        issued_at: 1_760_000_000,
        lock_pub: sk.verifying_key().to_bytes(),
        sig: [0u8; 64],
        bound_root_slot: None,
    };
    ticket.sig = sk.sign(&ticket.digest()).to_bytes();
    svc_l2
        .register_l2_anchor_template_with_nonce(
            manifest,
            vec![ticket],
            Some(&anchor_nonce),
            Some(password),
        )
        .unwrap();
    svc_l2
        .create_new_voucher(
            &std_toml,
            NewVoucherData {
                creator_profile: PublicProfile {
                    id: Some(l2_uid),
                    ..Default::default()
                },
                nominal_value: ValueDefinition {
                    amount: "20".into(),
                    ..Default::default()
                },
                layer2_anchor: Some(anchor_id),
                ..Default::default()
            },
            Some(password),
        )
        .unwrap();

    let (l2_outcome, l2_state) =
        export_and_finalize_restore_for_test(&base_dir, "l2", &mut svc_l2, password).await;
    assert_eq!(l2_outcome.active_voucher_queries_count, 1);
    let l2_lc = l2_state
        .get_or_load_internal_lifecycle_locked(Some(password))
        .unwrap();
    assert!(
        l2_lc.pending_restore_l2_reconciliation,
        "unreachable L2 server after restore must keep pending_restore_l2_reconciliation=true"
    );
    let mut s = l2_state.lock_service().unwrap();
    let gate_err =
        crate::services::common::ensure_restore_l2_reconciled(&l2_state, &mut s, Some(password))
            .expect_err("offline restored anchored wallet must fail spend reconciliation gate");
    assert!(
        gate_err
            .message
            .contains("Online-Sicherheitsabgleich erforderlich"),
        "unexpected gate error: {}",
        gate_err.message
    );
}

#[test]
fn test_compute_backup_status_dto_combined() {
    let mut policy = crate::settings::SecurityPolicy {
        backup_sync_folder: None,
        sync_backup_enabled: false,
        ..Default::default()
    };
    let mut lifecycle = crate::settings::InternalLifecycleState::default();

    // 1. Not configured
    let dto = super::compute_backup_status_dto(
        &policy,
        &lifecycle,
        false,
        false,
        false,
        Some("h1"),
        None,
    );
    assert_eq!(dto.status, "notConfigured");
    assert_eq!(dto.backup_mode, "none");
    assert!(!dto.has_unsaved_changes);
    assert!(!dto.has_authorized_sync_backup_target);

    // 2. Sync backup only, up to date (< 14 days) — requires an actual active target (no ghost postbox!)
    policy.sync_backup_enabled = true;
    lifecycle.last_sync_backup_at = Some(chrono::Utc::now().to_rfc3339());
    lifecycle.backup_dirty = false;
    let dto_ghost = super::compute_backup_status_dto(
        &policy,
        &lifecycle,
        false,
        false,
        false,
        Some("h1"),
        None,
    );
    assert!(!dto_ghost.has_authorized_sync_backup_target);
    assert_eq!(dto_ghost.backup_mode, "none");
    assert_eq!(dto_ghost.status, "notConfigured");

    let dto =
        super::compute_backup_status_dto(&policy, &lifecycle, true, false, false, Some("h1"), None);
    assert_eq!(dto.status, "ok");
    assert_eq!(dto.backup_mode, "onlinePostbox");
    assert!(!dto.has_unsaved_changes);
    assert!(dto.sync_backup_enabled);
    assert!(dto.has_authorized_sync_backup_target);

    // 2b. Sync backup pending seal upload overrides clean backup_dirty
    let dto_pending_seal =
        super::compute_backup_status_dto(&policy, &lifecycle, true, true, false, Some("h1"), None);
    assert_eq!(dto_pending_seal.status, "pending");
    assert!(dto_pending_seal.has_unsaved_changes);

    // 3. Pending dirty changes
    lifecycle.backup_dirty = true;
    let dto =
        super::compute_backup_status_dto(&policy, &lifecycle, true, false, false, Some("h1"), None);
    assert_eq!(dto.status, "pending");
    assert!(dto.has_unsaved_changes);

    // 3b. Cloud backup error overrides pending dirty changes
    let dto_err = super::compute_backup_status_dto(
        &policy,
        &lifecycle,
        true,
        false,
        false,
        Some("h1"),
        Some("error.backup.payloadTooLarge"),
    );
    assert_eq!(dto_err.status, "error");
    assert_eq!(
        dto_err.last_sync_error_code.as_deref(),
        Some("error.backup.payloadTooLarge")
    );

    // 3c. Outdated (> 14 days) overrides pending dirty changes when no explicit error code is set
    lifecycle.last_sync_backup_at =
        Some((chrono::Utc::now() - chrono::Duration::days(15)).to_rfc3339());
    let dto_outdated_dirty =
        super::compute_backup_status_dto(&policy, &lifecycle, true, false, false, Some("h1"), None);
    assert_eq!(dto_outdated_dirty.status, "outdated");
    assert!(dto_outdated_dirty.has_unsaved_changes);

    // 4. Outdated (> 14 days)
    lifecycle.backup_dirty = false;
    lifecycle.last_sync_backup_at = Some("2020-01-01T00:00:00Z".to_string());
    let dto =
        super::compute_backup_status_dto(&policy, &lifecycle, true, false, false, Some("h1"), None);
    assert_eq!(dto.status, "outdated");
    assert!(!dto.has_unsaved_changes);

    // 5. Local folder disconnected
    policy.backup_sync_folder = Some("/non/existent/path/for/humoco/test".to_string());
    policy.sync_backup_enabled = false;
    let dto = super::compute_backup_status_dto(
        &policy,
        &lifecycle,
        false,
        false,
        false,
        Some("h1"),
        None,
    );
    assert_eq!(dto.status, "disconnected");
    assert_eq!(dto.backup_mode, "localFolder");

    // 6. Local folder healthy stays "ok" even when seal_pending_upload == true, when seal hash matches
    let temp_dir = temp_test_dir("backup_status_local_ok");
    policy.backup_sync_folder = Some(temp_dir.0.to_string_lossy().into_owned());
    lifecycle.last_backup_at = Some(chrono::Utc::now().to_rfc3339());
    lifecycle.last_local_backup_seal_hash = Some("h1".to_string());
    let dto_local =
        super::compute_backup_status_dto(&policy, &lifecycle, false, true, false, Some("h1"), None);
    assert_eq!(dto_local.status, "ok");
    assert_eq!(dto_local.backup_mode, "localFolder");
    assert!(!dto_local.has_unsaved_changes);

    // 6b. Local folder becomes pending immediately after seal hash advances
    let dto_local_dirty =
        super::compute_backup_status_dto(&policy, &lifecycle, false, true, false, Some("h2"), None);
    assert_eq!(dto_local_dirty.status, "pending");
    assert!(dto_local_dirty.has_unsaved_changes);
}

#[test]
fn test_s07_2_compute_backup_status_dto_excludes_revoked_sync_targets() {
    let mut policy = crate::settings::SecurityPolicy {
        backup_sync_folder: None,
        sync_backup_enabled: true,
        market_selected_syncs: vec![crate::models::FrontendSyncDescriptor {
            write_url: "https://revoked-friend.example.org/sync.php".to_string(),
            read_url: "https://revoked-friend.example.org/d".to_string(),
            drop_pub: crate::test_support::test_ed25519_pub_hex(0x11),
            status: "revoked".to_string(),
            ..Default::default()
        }],
        public_syncs: vec![crate::settings::StoredPublicSync {
            write_url: "https://revoked-pub.example.org/sync.php".to_string(),
            read_url: "https://revoked-pub.example.org/d".to_string(),
            drop_pub: crate::test_support::test_ed25519_pub_hex(0x22),
            access_pubkey: crate::test_support::test_ed25519_pub_hex(0x33),
            enabled: true,
            status: "revoked".to_string(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let lifecycle = crate::settings::InternalLifecycleState {
        last_sync_backup_at: None,
        ..Default::default()
    };

    let dto =
        super::compute_backup_status_dto(&policy, &lifecycle, false, false, false, None, None);
    assert!(
        !dto.has_authorized_sync_backup_target,
        "S07-2: revoked friend/public syncs must not count as authorized backup targets"
    );
    assert_eq!(dto.status, "notConfigured");

    // Adding a non-revoked active public sync makes target available
    policy.public_syncs.push(crate::settings::StoredPublicSync {
        write_url: "https://active-pub.example.org/sync.php".to_string(),
        read_url: "https://active-pub.example.org/d".to_string(),
        drop_pub: crate::test_support::test_ed25519_pub_hex(0x44),
        access_pubkey: crate::test_support::test_ed25519_pub_hex(0x55),
        enabled: true,
        status: "active".to_string(),
        ..Default::default()
    });
    let dto_active =
        super::compute_backup_status_dto(&policy, &lifecycle, false, false, false, None, None);
    assert!(dto_active.has_authorized_sync_backup_target);

    // Public sync with known channels excluding "backup" must NOT count
    policy.public_syncs[1].authorized_channels = vec!["card".to_string(), "wot".to_string()];
    let dto_no_bkp =
        super::compute_backup_status_dto(&policy, &lifecycle, false, false, false, None, None);
    assert!(!dto_no_bkp.has_authorized_sync_backup_target);
    assert_eq!(dto_no_bkp.status, "notConfigured");

    // Friend sync that is pending_auth or disabled must NOT count
    policy
        .market_selected_syncs
        .push(crate::models::FrontendSyncDescriptor {
            write_url: "https://pending-friend.example.org/sync.php".to_string(),
            read_url: "https://pending-friend.example.org/d".to_string(),
            drop_pub: crate::test_support::test_ed25519_pub_hex(0x66),
            status: "pending_auth".to_string(),
            ..Default::default()
        });
    let dto_pending =
        super::compute_backup_status_dto(&policy, &lifecycle, false, false, false, None, None);
    assert!(!dto_pending.has_authorized_sync_backup_target);
    assert_eq!(dto_pending.status, "notConfigured");

    // Disabled URL excludes even active friend sync
    policy.market_selected_syncs[1].status = "active".to_string();
    policy
        .disabled_sync_urls
        .insert("https://pending-friend.example.org/sync.php".to_string());
    let dto_disabled =
        super::compute_backup_status_dto(&policy, &lifecycle, false, false, false, None, None);
    assert!(!dto_disabled.has_authorized_sync_backup_target);
    assert_eq!(dto_disabled.status, "notConfigured");

    // Re-enabling friend sync makes it authorized, until runtime probe reports all unauthorized
    policy.disabled_sync_urls.clear();
    let dto_ok =
        super::compute_backup_status_dto(&policy, &lifecycle, false, false, false, None, None);
    assert!(dto_ok.has_authorized_sync_backup_target);
    let dto_runtime_unauth =
        super::compute_backup_status_dto(&policy, &lifecycle, false, false, true, None, None);
    assert!(!dto_runtime_unauth.has_authorized_sync_backup_target);
    assert_eq!(dto_runtime_unauth.status, "notConfigured");
}

#[test]
fn plan10_manual_only_status_tracks_seal_hash_age_and_fails_safe_without_hash() {
    let policy = crate::settings::SecurityPolicy {
        backup_sync_folder: None,
        sync_backup_enabled: false,
        ..Default::default()
    };
    let fresh_ts = chrono::Utc::now().to_rfc3339();

    // Fail-safe zero-compat: legacy timestamp without stored seal hash must be pending
    let lc_no_hash = crate::settings::InternalLifecycleState {
        last_backup_at: Some(fresh_ts.clone()),
        last_local_backup_seal_hash: None,
        ..Default::default()
    };
    let dto_no_hash = super::compute_backup_status_dto(
        &policy,
        &lc_no_hash,
        false,
        false,
        false,
        Some("seal-1"),
        None,
    );
    assert_eq!(dto_no_hash.backup_mode, "manualOnly");
    assert_eq!(dto_no_hash.status, "pending");
    assert!(dto_no_hash.has_unsaved_changes);

    // Fresh manual export matching current seal hash -> ok (Option 1A)
    let lc_fresh = crate::settings::InternalLifecycleState {
        last_backup_at: Some(fresh_ts),
        last_local_backup_seal_hash: Some("seal-1".to_string()),
        ..Default::default()
    };
    let dto_fresh = super::compute_backup_status_dto(
        &policy,
        &lc_fresh,
        false,
        false,
        false,
        Some("seal-1"),
        None,
    );
    assert_eq!(dto_fresh.backup_mode, "manualOnly");
    assert_eq!(dto_fresh.status, "ok");
    assert!(!dto_fresh.has_unsaved_changes);

    // After a transaction advances the seal hash -> immediately pending
    let dto_after_tx = super::compute_backup_status_dto(
        &policy,
        &lc_fresh,
        false,
        false,
        false,
        Some("seal-2"),
        None,
    );
    assert_eq!(dto_after_tx.backup_mode, "manualOnly");
    assert_eq!(dto_after_tx.status, "pending");
    assert!(dto_after_tx.has_unsaved_changes);

    // Older than 14 days with matching seal hash -> outdated
    let lc_old = crate::settings::InternalLifecycleState {
        last_backup_at: Some("2020-01-01T00:00:00Z".to_string()),
        last_local_backup_seal_hash: Some("seal-1".to_string()),
        ..Default::default()
    };
    let dto_old = super::compute_backup_status_dto(
        &policy,
        &lc_old,
        false,
        false,
        false,
        Some("seal-1"),
        None,
    );
    assert_eq!(dto_old.backup_mode, "manualOnly");
    assert_eq!(dto_old.status, "outdated");
    assert!(!dto_old.has_unsaved_changes);
}

#[test]
fn test_merge_backup_delta_into_base_and_mismatch() {
    let base_manifest = b"base-manifest-v1";
    let base_sha = super::sha256_hex(base_manifest);

    let mut base = crate::models::PortableBackupContainer {
        container_format: "humoco-app-backup-v1".to_string(),
        created_at: "2026-01-01T00:00:00Z".to_string(),
        manifest_hex: human_money_core::hex::encode(base_manifest),
        blobs_hex: [
            ("keep.bin".to_string(), "aa".to_string()),
            ("remove.bin".to_string(), "bb".to_string()),
        ]
        .into_iter()
        .collect(),
        custom_standards: HashMap::new(),
    };

    let delta = crate::models::BackupDeltaContainer {
        container_format: "humoco-app-backup-delta-v1".to_string(),
        created_at: "2026-01-02T00:00:00Z".to_string(),
        base_manifest_sha256: base_sha,
        manifest_hex: human_money_core::hex::encode(b"manifest-v2"),
        put_blobs_hex: [("added.bin".to_string(), "cc".to_string())]
            .into_iter()
            .collect(),
        delete_blobs: vec!["remove.bin".to_string()],
        custom_standards: [("std1".to_string(), "toml".to_string())]
            .into_iter()
            .collect(),
    };

    super::merge_backup_delta_into_base(&mut base, &delta).expect("matching base must merge");
    assert_eq!(base.created_at, "2026-01-02T00:00:00Z");
    assert_eq!(
        base.manifest_hex,
        human_money_core::hex::encode(b"manifest-v2")
    );
    assert!(!base.blobs_hex.contains_key("remove.bin"));
    assert_eq!(
        base.blobs_hex.get("keep.bin").map(String::as_str),
        Some("aa")
    );
    assert_eq!(
        base.blobs_hex.get("added.bin").map(String::as_str),
        Some("cc")
    );
    assert_eq!(
        base.custom_standards.get("std1").map(String::as_str),
        Some("toml")
    );

    // Mismatching base_manifest_sha256 must be rejected
    let mut bad_delta = delta.clone();
    bad_delta.base_manifest_sha256 = "0000".to_string();
    let mismatch_err = super::merge_backup_delta_into_base(&mut base, &bad_delta)
        .expect_err("mismatching base_manifest_sha256 must fail");
    assert!(
        mismatch_err.contains("Backup delta base mismatch"),
        "unexpected delta mismatch error: {}",
        mismatch_err
    );

    // Mismatching base container_format must also be rejected
    let mut bad_base = base.clone();
    bad_base.container_format = "wrong-base-v99".to_string();
    let base_fmt_err = super::merge_backup_delta_into_base(&mut bad_base, &delta)
        .expect_err("unsupported base container format must fail");
    assert!(
        base_fmt_err.contains("Unsupported base backup container format: wrong-base-v99"),
        "unexpected base format error: {}",
        base_fmt_err
    );
}

struct SyncBackupMirrorHarness {
    _base_dir: TempDirGuard,
    base_dir_path: PathBuf,
    state: crate::AppState,
    server: crate::test_support::MockSyncServer,
    stealth_pk: String,
    read_url: String,
    base_slot_key: String,
    delta_slot_key: String,
}

async fn setup_base_delta_mirror_harness(name: &str, password: &str) -> SyncBackupMirrorHarness {
    use crate::test_support::{
        create_test_state, setup_test_app as setup_sync_test_app, MockSyncServer, ALICE_PHRASE,
    };
    let base_dir = temp_test_dir(name);
    let base_dir_path = base_dir.0.clone();
    let service = setup_sync_test_app(&base_dir.join("wallet"), "Alice", ALICE_PHRASE, password);
    let state = create_test_state(service);

    let (_admin_sk, admin_vk, _) = humoco_market::derive_drop_admin_keypair(&[0x42u8; 32], 0);
    let drop_pub = hex::encode(admin_vk.to_bytes());
    let server = MockSyncServer::start("alice_bkp".to_string(), drop_pub.clone()).await;

    let stealth_pk = {
        let s = state.service.lock().unwrap();
        let my_ed_sk = s
            .with_wallet_and_identity(|_w, id| id.signing_key.clone())
            .unwrap();
        humoco_market::derive_member_stealth_pubkey(&my_ed_sk, &drop_pub).unwrap()
    };
    server.members.lock().unwrap().push(stealth_pk.clone());

    let write_url = format!("{}/sync.php", server.base_url);
    let read_url = format!("{}/alice_bkp", server.base_url);
    let base_slot_key = format!("{}.backup", stealth_pk);
    let delta_slot_key = format!("{}.backup_delta", stealth_pk);

    {
        let mut s = state.service.lock().unwrap();
        state
            .mutate_security_policy(&mut s, Some(password), |policy| {
                policy.sync_backup_enabled = true;
                policy.market_selected_syncs = vec![crate::models::FrontendSyncDescriptor {
                    write_url,
                    read_url: read_url.clone(),
                    drop_pub,
                    ..Default::default()
                }];
            })
            .unwrap();
    }

    SyncBackupMirrorHarness {
        _base_dir: base_dir,
        base_dir_path,
        state,
        server,
        stealth_pk,
        read_url,
        base_slot_key,
        delta_slot_key,
    }
}

#[tokio::test]
async fn test_sync_backup_small_vs_large_base_and_delta_restore() {
    use crate::test_support::ALICE_PHRASE;
    use rand::{rngs::OsRng, RngCore};

    let password = "TestPassword123!";
    let h = setup_base_delta_mirror_harness("sync_backup_base_delta_e2e", password).await;

    // 1. Small wallet (< 64 KiB compressed): repeated mutations overwrite Base, never create Delta
    let res1 = super::sync_backup_with_standards_impl(
        Some(password.to_string()),
        None,
        HashMap::new(),
        &h.state,
    )
    .await
    .unwrap();
    assert_eq!(res1.uploaded_to, 1, "errors: {:?}", res1.errors);
    assert_eq!(res1.padded_bytes, 65_536);
    assert!(h
        .server
        .slots
        .lock()
        .unwrap()
        .contains_key(&h.base_slot_key));
    assert!(!h
        .server
        .slots
        .lock()
        .unwrap()
        .contains_key(&h.delta_slot_key));

    {
        let mut s = h.state.service.lock().unwrap();
        s.save_blob(
            crate::state::StorageTier::Sealed,
            "small_key",
            b"small-v2",
            Some(password),
        )
        .unwrap();
    }
    let res2 = super::sync_backup_with_standards_impl(
        Some(password.to_string()),
        None,
        HashMap::new(),
        &h.state,
    )
    .await
    .unwrap();
    assert_eq!(res2.uploaded_to, 1, "errors: {:?}", res2.errors);
    assert_eq!(res2.padded_bytes, 65_536);
    assert!(h
        .server
        .slots
        .lock()
        .unwrap()
        .contains_key(&h.base_slot_key));
    assert!(!h
        .server
        .slots
        .lock()
        .unwrap()
        .contains_key(&h.delta_slot_key));

    // 2. Large wallet (>= 128 KiB padded Base): triggers fresh Base rollover
    let mut big_random = vec![0u8; 150 * 1024];
    OsRng.fill_bytes(&mut big_random);
    {
        let mut s = h.state.service.lock().unwrap();
        s.save_blob(
            crate::state::StorageTier::Sealed,
            "big_blob",
            &big_random,
            Some(password),
        )
        .unwrap();
    }
    let res3 = super::sync_backup_with_standards_impl(
        Some(password.to_string()),
        None,
        HashMap::new(),
        &h.state,
    )
    .await
    .unwrap();
    assert_eq!(res3.uploaded_to, 1, "errors: {:?}", res3.errors);
    assert!(res3.padded_bytes >= 131_072);
    assert!(h
        .server
        .slots
        .lock()
        .unwrap()
        .contains_key(&h.base_slot_key));
    assert!(!h
        .server
        .slots
        .lock()
        .unwrap()
        .contains_key(&h.delta_slot_key));

    // 3. Small mutation after large Base -> uploads Delta slot & restores full merged state
    {
        let mut s = h.state.service.lock().unwrap();
        s.save_blob(
            crate::state::StorageTier::Sealed,
            "small_after_base",
            b"delta-payload",
            Some(password),
        )
        .unwrap();
    }
    let res4 = super::sync_backup_with_standards_impl(
        Some(password.to_string()),
        None,
        HashMap::new(),
        &h.state,
    )
    .await
    .unwrap();
    assert_eq!(res4.uploaded_to, 1, "errors: {:?}", res4.errors);
    assert_eq!(res4.padded_bytes, 65_536);
    assert!(h
        .server
        .slots
        .lock()
        .unwrap()
        .contains_key(&h.base_slot_key));
    assert!(h
        .server
        .slots
        .lock()
        .unwrap()
        .contains_key(&h.delta_slot_key));

    let fetch_client = crate::sync_client::create_sync_http_client();
    let master_seed = {
        let s = h.state.service.lock().unwrap();
        s.with_wallet_and_identity(|_w, id| id.signing_key.to_bytes())
            .unwrap()
    };
    let merged_container = match super::fetch_and_merge_backup_slot_strict(
        &fetch_client,
        &h.read_url,
        &h.stealth_pk,
        &master_seed,
        None,
    )
    .await
    {
        super::RemoteBackupFetchOutcome::Ready(c) => c,
        other => panic!(
            "merged backup container must be fetched cleanly, got {:?}",
            match other {
                super::RemoteBackupFetchOutcome::Ready(_) => "Ready".to_string(),
                super::RemoteBackupFetchOutcome::BaseReadyWithUnreadableDelta {
                    delta_error,
                    ..
                } => delta_error,
                super::RemoteBackupFetchOutcome::NotFound => "NotFound".to_string(),
                super::RemoteBackupFetchOutcome::UnsupportedFutureFormat(m)
                | super::RemoteBackupFetchOutcome::UnreadableLegacyOrCorrupt(m)
                | super::RemoteBackupFetchOutcome::TransientFailure(m) => m,
            }
        ),
    };
    let merged_bytes = serde_json::to_vec(&merged_container).unwrap();
    let staged_file = h.base_dir_path.join("merged_sync_restore.hmcbackup");
    crate::services::fs_helpers::write_file_atomic(&staged_file, &merged_bytes).unwrap();

    let restored_wallet_dir = h.base_dir_path.join("restored_wallet");
    let mut restored_service = AppService::new(&restored_wallet_dir).unwrap();
    let restore_creds = BackupRestoreCredentials::Mnemonic {
        phrase: ALICE_PHRASE,
        passphrase: None,
        language: human_money_core::MnemonicLanguage::English,
    };
    let (outcome, profile_name, _) = super::restore_backup_impl(
        &staged_file,
        restore_creds,
        password,
        "device-restored".to_string(),
        &mut restored_service,
    )
    .unwrap();
    assert_eq!(profile_name, "Alice");
    let mut verify_service = AppService::new(&restored_wallet_dir).unwrap();
    verify_service
        .login(
            &outcome.folder_name,
            password,
            false,
            "device-restored".to_string(),
        )
        .unwrap();
    assert_eq!(
        verify_service
            .load_blob(
                crate::state::StorageTier::Sealed,
                "big_blob",
                Some(password)
            )
            .unwrap(),
        big_random
    );
    assert_eq!(
        verify_service
            .load_blob(
                crate::state::StorageTier::Sealed,
                "small_after_base",
                Some(password)
            )
            .unwrap(),
        b"delta-payload"
    );
}

#[tokio::test]
async fn test_sync_backup_remote_base_wipe_heals_and_cleans_orphaned_delta() {
    use rand::{rngs::OsRng, RngCore};

    let password = "TestPassword123!";
    let h = setup_base_delta_mirror_harness("sync_backup_remote_wipe", password).await;

    let mut big_random = vec![0u8; 150 * 1024];
    OsRng.fill_bytes(&mut big_random);
    {
        let mut s = h.state.service.lock().unwrap();
        s.save_blob(
            crate::state::StorageTier::Sealed,
            "big_blob",
            &big_random,
            Some(password),
        )
        .unwrap();
    }
    let res_base = super::sync_backup_with_standards_impl(
        Some(password.to_string()),
        None,
        HashMap::new(),
        &h.state,
    )
    .await
    .unwrap();
    assert!(res_base.padded_bytes >= 131_072);

    {
        let mut s = h.state.service.lock().unwrap();
        s.save_blob(
            crate::state::StorageTier::Sealed,
            "small_after_base",
            b"delta-payload",
            Some(password),
        )
        .unwrap();
    }
    super::sync_backup_with_standards_impl(
        Some(password.to_string()),
        None,
        HashMap::new(),
        &h.state,
    )
    .await
    .unwrap();
    assert!(h
        .server
        .slots
        .lock()
        .unwrap()
        .contains_key(&h.delta_slot_key));

    // Remote Base wipe auto-recovery & orphaned Delta cleanup
    h.server.slots.lock().unwrap().remove(&h.base_slot_key);
    h.server.etags.lock().unwrap().remove(&h.base_slot_key);
    assert!(h
        .server
        .slots
        .lock()
        .unwrap()
        .contains_key(&h.delta_slot_key));

    let res_heal = super::sync_backup_with_standards_impl(
        Some(password.to_string()),
        None,
        HashMap::new(),
        &h.state,
    )
    .await
    .unwrap();
    assert_eq!(res_heal.uploaded_to, 1, "errors: {:?}", res_heal.errors);
    assert!(res_heal.padded_bytes >= 131_072);
    assert!(h
        .server
        .slots
        .lock()
        .unwrap()
        .contains_key(&h.base_slot_key));
    assert!(
        !h.server
            .slots
            .lock()
            .unwrap()
            .contains_key(&h.delta_slot_key),
        "orphaned delta slot must be deleted after Base re-upload"
    );
}

fn copy_dir_recursive_for_test(src: &std::path::Path, dst: &std::path::Path) {
    fs::create_dir_all(dst).unwrap();
    for entry in fs::read_dir(src).unwrap() {
        let entry = entry.unwrap();
        let ty = entry.file_type().unwrap();
        let dest_path = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_dir_recursive_for_test(&entry.path(), &dest_path);
        } else {
            fs::copy(entry.path(), &dest_path).unwrap();
        }
    }
}

async fn setup_authorized_backup_mirror(
    state: &crate::AppState,
    password: &str,
) -> crate::test_support::MockSyncServer {
    use crate::models::FrontendMemberPolicyDto;
    use crate::services::sync_engine::{finalize_sync_setup_impl, prepare_sync_setup_impl};
    use crate::test_support::MockSyncServer;

    let draft = prepare_sync_setup_impl(
        Some(FrontendMemberPolicyDto {
            direct_min: 2,
            hop2_enabled: true,
            bridge_min: 2,
            hop2_min: 2,
        }),
        Some(300),
        Some(256),
        None,
        None,
        Some(password.to_string()),
        state,
    )
    .unwrap();
    let server = MockSyncServer::start(draft.data_dir.clone(), draft.admin_pubkey.clone()).await;
    let fin = finalize_sync_setup_impl(
        server.base_url.clone(),
        None,
        Some(password.to_string()),
        state,
    )
    .await
    .unwrap();

    {
        let mut s = state.service.lock().unwrap();
        state
            .mutate_security_policy(&mut s, Some(password), |policy| {
                policy.sync_backup_enabled = true;
                policy.market_selected_syncs = vec![fin.descriptor.clone()];
            })
            .unwrap();
        let admin_pub = server.admin_pubkey.lock().unwrap().clone();
        let write_url = format!("{}/sync.php", server.base_url);
        let read_url = format!("{}/{}", server.base_url, server.data_dir);
        let lock_key = server.lock_pubkey.to_ascii_lowercase();
        state
            .mutate_internal_lifecycle(&mut s, Some(password), |lc| {
                lc.l2_probe_cache.insert(
                    lock_key.clone(),
                    crate::sync_client::FrontendLockServerProbeResult {
                        write_url,
                        read_url,
                        drop_pub: admin_pub.clone(),
                        lock_pub: lock_key,
                        admin_pub,
                        delegation_valid: true,
                        waf_probe_passed: true,
                        selftest_passed: true,
                        key_leak_safe: true,
                        passed: true,
                        latency_ms: 5,
                        max_retention_quarter: 20304,
                        pow_base_bits: 8,
                        allow_pow_tickets: false,
                        ticket_pow_bits: 16,
                        inode_warning: false,
                        used_inodes: 0,
                        max_inodes: 1000,
                        probed_at_secs: 1_760_000_000,
                        last_passed_at_secs: 1_760_000_000,
                        delegation: None,
                        sunset_at: None,
                        error: None,
                        max_entries_per_bucket: None,
                        max_entries_per_bound_bucket: None,
                    },
                );
            })
            .unwrap();
    }
    server
}

#[tokio::test]
async fn test_acknowledge_seal_sync_marks_wallet_synced() {
    use crate::test_support::{
        create_test_state, setup_test_app as setup_sync_test_app, ALICE_PHRASE,
    };
    use human_money_core::models::seal::SyncStatus;

    let base_dir = temp_test_dir("ack_seal_sync_marks_synced");
    let password = "TestPassword123!";
    let service = setup_sync_test_app(&base_dir.join("wallet"), "Alice", ALICE_PHRASE, password);
    let state = create_test_state(service);
    let server = setup_authorized_backup_mirror(&state, password).await;

    {
        let mut s = state.service.lock().unwrap();
        s.unlock_session(password, 3600).unwrap();
        s.save_blob(
            crate::state::StorageTier::Sealed,
            "seal_sync_check",
            b"initial-data",
            Some(password),
        )
        .unwrap();
        assert_eq!(s.get_seal_sync_status().unwrap(), SyncStatus::PendingUpload);
    }

    let res = super::sync_backup_with_standards_impl(
        Some(password.to_string()),
        None,
        HashMap::new(),
        &state,
    )
    .await
    .unwrap();
    assert_eq!(res.uploaded_to, 1, "errors: {:?}", res.errors);
    assert_eq!(server.slots.lock().unwrap().len(), 1);

    {
        let s = state.service.lock().unwrap();
        assert_eq!(s.get_seal_sync_status().unwrap(), SyncStatus::Synced);
    }
    let lc = state
        .get_or_load_internal_lifecycle_locked(Some(password))
        .unwrap();
    assert!(!lc.pending_restore_l2_reconciliation);
    assert!(lc.wallet_sync_alert.is_none());
}

struct ClonedMirrorSetup {
    _base_dir: TempDirGuard,
    server: crate::test_support::MockSyncServer,
    wallet_b_dir: PathBuf,
    server_slots_after_a: HashMap<String, Vec<u8>>,
    server_etags_after_a: HashMap<String, String>,
}

async fn setup_advanced_mirror_with_v1_clone(name: &str, password: &str) -> ClonedMirrorSetup {
    use crate::test_support::{
        create_test_state, setup_test_app as setup_sync_test_app, ALICE_PHRASE,
    };

    let base_dir = temp_test_dir(name);
    let wallet_a_dir = base_dir.join("wallet_a");
    let wallet_b_dir = base_dir.join("wallet_b");

    let service_a = setup_sync_test_app(&wallet_a_dir, "Alice", ALICE_PHRASE, password);
    let state_a = create_test_state(service_a);
    let server = setup_authorized_backup_mirror(&state_a, password).await;

    let res_a1 = super::sync_backup_with_standards_impl(
        Some(password.to_string()),
        None,
        HashMap::new(),
        &state_a,
    )
    .await
    .unwrap();
    assert_eq!(res_a1.uploaded_to, 1, "errors: {:?}", res_a1.errors);

    // Clone Device A at v1 BEFORE A advances
    copy_dir_recursive_for_test(&wallet_a_dir, &wallet_b_dir);

    {
        let mut s = state_a.service.lock().unwrap();
        s.save_blob(
            crate::state::StorageTier::Sealed,
            "tx_step_1",
            b"state-a-2",
            Some(password),
        )
        .unwrap();
        s.save_blob(
            crate::state::StorageTier::Sealed,
            "tx_step_2",
            b"state-a-3",
            Some(password),
        )
        .unwrap();
    }
    let res_a2 = super::sync_backup_with_standards_impl(
        Some(password.to_string()),
        None,
        HashMap::new(),
        &state_a,
    )
    .await
    .unwrap();
    assert_eq!(res_a2.uploaded_to, 1, "errors: {:?}", res_a2.errors);
    let server_slots_after_a = server.slots.lock().unwrap().clone();
    let server_etags_after_a = server.etags.lock().unwrap().clone();

    ClonedMirrorSetup {
        _base_dir: base_dir,
        server,
        wallet_b_dir,
        server_slots_after_a,
        server_etags_after_a,
    }
}

#[tokio::test]
async fn test_sync_backup_stale_clone_aborts_upload_and_blocks_spend() {
    use crate::services::preflight::{run_value_outflow_preflight, ValueOutflowPreflight};
    use crate::test_support::create_test_state;

    // Invariant: An unmodified stale v1 clone detecting a newer remote backup MUST abort upload,
    // persist stale_local_backup alert + pending_restore_l2_reconciliation, and fail spend preflight.
    let password = "TestPassword123!";
    let setup = setup_advanced_mirror_with_v1_clone("sync_backup_stale_guard", password).await;

    let mut service_b_stale = AppService::new(&setup.wallet_b_dir).unwrap();
    let profiles_stale = service_b_stale.list_profiles().unwrap();
    service_b_stale
        .login(
            &profiles_stale[0].folder_name,
            password,
            false,
            "device-drops-test".to_string(),
        )
        .unwrap();
    let state_b_stale = create_test_state(service_b_stale);
    {
        let mut lc = state_b_stale
            .get_or_load_internal_lifecycle_locked(Some(password))
            .unwrap();
        lc.backup_dirty = true;
        let mut s = state_b_stale.service.lock().unwrap();
        crate::state::save_store(
            &mut s,
            crate::state::STORE_INTERNAL_LIFECYCLE,
            &lc,
            Some(password),
        )
        .unwrap();
        state_b_stale.set_cached_internal_lifecycle(Some(lc));

        // Positive baseline BEFORE stale sync detects remote advancement: spend preflight passes
        run_value_outflow_preflight(
            &state_b_stale,
            &mut s,
            Some(password),
            &ValueOutflowPreflight {
                require_restore_reconciled: true,
                check_known_offender_dids: &[],
                check_blocking_intent_local_ids: &[],
                check_anchor_id_quorum_health: None,
                preverified_anchor_manifest: None,
            },
        )
        .expect("baseline preflight must pass before stale clone sync");
    }

    let res_b_stale = super::sync_backup_with_standards_impl(
        Some(password.to_string()),
        None,
        HashMap::new(),
        &state_b_stale,
    )
    .await
    .unwrap();
    assert_eq!(res_b_stale.uploaded_to, 0);
    assert_eq!(
        *setup.server.slots.lock().unwrap(),
        setup.server_slots_after_a
    );
    assert_eq!(
        *setup.server.etags.lock().unwrap(),
        setup.server_etags_after_a
    );

    let lc_stale = state_b_stale
        .get_or_load_internal_lifecycle_locked(Some(password))
        .unwrap();
    assert!(lc_stale.pending_restore_l2_reconciliation);
    assert_eq!(
        lc_stale.wallet_sync_alert.as_ref().map(|a| a.kind.as_str()),
        Some("stale_local_backup")
    );

    let spend_err = {
        let mut s = state_b_stale.service.lock().unwrap();
        run_value_outflow_preflight(
            &state_b_stale,
            &mut s,
            Some(password),
            &ValueOutflowPreflight {
                require_restore_reconciled: true,
                check_known_offender_dids: &[],
                check_blocking_intent_local_ids: &[],
                check_anchor_id_quorum_health: None,
                preverified_anchor_manifest: None,
            },
        )
    }
    .expect_err("stale clone must fail spend preflight after detecting newer remote backup");
    assert!(
        spend_err
            .message
            .contains("Online-Sicherheitsabgleich erforderlich"),
        "unexpected preflight error: {}",
        spend_err.message
    );
}

#[tokio::test]
async fn test_sync_backup_divergent_fork_aborts_upload_and_locks_seal() {
    use crate::test_support::create_test_state;

    // Invariant: A diverged clone (local offline write after v1) attempting sync against newer
    // remote state MUST abort upload, record fork_detected, and persist SealLockReason::ForkDetected.
    let password = "TestPassword123!";
    let setup = setup_advanced_mirror_with_v1_clone("sync_backup_fork_guard", password).await;

    let mut service_b_fork = AppService::new(&setup.wallet_b_dir).unwrap();
    let profiles_fork = service_b_fork.list_profiles().unwrap();
    service_b_fork
        .login(
            &profiles_fork[0].folder_name,
            password,
            false,
            "device-drops-test".to_string(),
        )
        .unwrap();
    service_b_fork
        .save_blob(
            crate::state::StorageTier::Sealed,
            "tx_fork_b",
            b"state-b-fork",
            Some(password),
        )
        .unwrap();
    let state_b_fork = create_test_state(service_b_fork);

    let res_b_fork = super::sync_backup_with_standards_impl(
        Some(password.to_string()),
        None,
        HashMap::new(),
        &state_b_fork,
    )
    .await
    .unwrap();
    assert_eq!(res_b_fork.uploaded_to, 0);
    assert!(
        res_b_fork
            .errors
            .iter()
            .any(|e| e.contains("FORK_DETECTED")),
        "expected FORK_DETECTED error, got {:?}",
        res_b_fork.errors
    );
    assert_eq!(
        *setup.server.slots.lock().unwrap(),
        setup.server_slots_after_a
    );

    // Atomic fork lockdown immediately logs out the active session and clears caches.
    let locked_err = state_b_fork
        .get_or_load_internal_lifecycle_locked(Some(password))
        .expect_err("atomic fork lockdown must immediately log out active session");
    assert_eq!(locked_err.code, "error.wallet.locked");

    let mut check_svc = AppService::new(&setup.wallet_b_dir).unwrap();
    let relogin_err = check_svc
        .login(
            &profiles_fork[0].folder_name,
            password,
            false,
            "device-drops-test".to_string(),
        )
        .expect_err("persisted ForkDetected seal lock must block subsequent login");
    assert!(
        matches!(
            relogin_err,
            human_money_core::app_service::AppFacadeError::WalletLockedDueToFork
        ),
        "expected WalletLockedDueToFork, got {relogin_err:?}"
    );
}

#[tokio::test]
async fn test_sync_backup_detects_server_rollback_with_signed_ack_and_heals() {
    use crate::test_support::{
        create_test_state, setup_test_app as setup_sync_test_app, ALICE_PHRASE,
    };

    let base_dir = temp_test_dir("sync_backup_server_rollback");
    let password = "TestPassword123!";
    let service = setup_sync_test_app(&base_dir.join("wallet"), "Alice", ALICE_PHRASE, password);
    let state = create_test_state(service);
    let server = setup_authorized_backup_mirror(&state, password).await;

    // 1. Upload v1 and snapshot server state
    let res1 = super::sync_backup_with_standards_impl(
        Some(password.to_string()),
        None,
        HashMap::new(),
        &state,
    )
    .await
    .unwrap();
    assert_eq!(res1.uploaded_to, 1, "errors: {:?}", res1.errors);
    let v1_slots = server.slots.lock().unwrap().clone();
    let v1_etags = server.etags.lock().unwrap().clone();

    // 2. Advance to v2 and sync -> server issues verified SlotAckReceipt
    {
        let mut s = state.service.lock().unwrap();
        s.save_blob(
            crate::state::StorageTier::Sealed,
            "rollback_step_2",
            b"v2-data",
            Some(password),
        )
        .unwrap();
    }
    let res2 = super::sync_backup_with_standards_impl(
        Some(password.to_string()),
        None,
        HashMap::new(),
        &state,
    )
    .await
    .unwrap();
    assert_eq!(res2.uploaded_to, 1, "errors: {:?}", res2.errors);
    let v2_etags = server.etags.lock().unwrap().clone();
    assert_ne!(v1_etags, v2_etags);

    // 3. Roll back server storage & ETags to stale v1 and advance local wallet to v3
    *server.slots.lock().unwrap() = v1_slots;
    *server.etags.lock().unwrap() = v1_etags;
    {
        let mut s = state.service.lock().unwrap();
        s.save_blob(
            crate::state::StorageTier::Sealed,
            "rollback_step_3",
            b"v3-data",
            Some(password),
        )
        .unwrap();
    }

    let res3 = super::sync_backup_with_standards_impl(
        Some(password.to_string()),
        None,
        HashMap::new(),
        &state,
    )
    .await
    .unwrap();
    assert_eq!(res3.uploaded_to, 1, "mirror must heal via Base re-upload");
    assert_ne!(*server.etags.lock().unwrap(), v2_etags);

    let lc = state
        .get_or_load_internal_lifecycle_locked(Some(password))
        .unwrap();
    let alert = lc
        .wallet_sync_alert
        .expect("server_rollback alert must be recorded");
    assert_eq!(alert.kind, "server_rollback");
    assert!(alert.has_signed_ack_proof);
}

#[tokio::test]
async fn test_sync_backup_wipe_alert_respects_server_ttl() {
    use crate::test_support::{
        create_test_state, setup_test_app as setup_sync_test_app, ALICE_PHRASE,
    };

    let base_dir = temp_test_dir("sync_backup_wipe_ttl");
    let password = "TestPassword123!";
    let service = setup_sync_test_app(&base_dir.join("wallet"), "Alice", ALICE_PHRASE, password);
    let state = create_test_state(service);
    let server = setup_authorized_backup_mirror(&state, password).await;

    // 1. Initial upload (mock server default ttl_days = 30)
    let res1 = super::sync_backup_with_standards_impl(
        Some(password.to_string()),
        None,
        HashMap::new(),
        &state,
    )
    .await
    .unwrap();
    assert_eq!(res1.uploaded_to, 1, "errors: {:?}", res1.errors);

    // 2. Wipe server slot WITHIN TTL -> must emit unexpected_data_loss and heal mirror
    server.slots.lock().unwrap().clear();
    server.etags.lock().unwrap().clear();
    {
        let mut s = state.service.lock().unwrap();
        s.save_blob(
            crate::state::StorageTier::Sealed,
            "wipe_within_ttl",
            b"step-2",
            Some(password),
        )
        .unwrap();
    }
    let res2 = super::sync_backup_with_standards_impl(
        Some(password.to_string()),
        None,
        HashMap::new(),
        &state,
    )
    .await
    .unwrap();
    assert_eq!(res2.uploaded_to, 1, "errors: {:?}", res2.errors);
    let lc2 = state
        .get_or_load_internal_lifecycle_locked(Some(password))
        .unwrap();
    assert_eq!(
        lc2.wallet_sync_alert.as_ref().map(|a| a.kind.as_str()),
        Some("unexpected_data_loss")
    );

    // 3. Clear alert, age base_uploaded_at past server ttl_days (7d), wipe again -> NO unexpected_data_loss
    *server.ttl_days.lock().unwrap() = 7;
    {
        let mut lc = lc2;
        lc.wallet_sync_alert = None;
        let now_secs = chrono::Utc::now().timestamp().max(0) as u64;
        let mut s = state.service.lock().unwrap();
        crate::state::save_store(
            &mut s,
            crate::state::STORE_INTERNAL_LIFECYCLE,
            &lc,
            Some(password),
        )
        .unwrap();
        state.set_cached_internal_lifecycle(Some(lc));

        let mut bkp_state: crate::state::StoredBackupSyncState =
            crate::state::load_store_or_default(
                &mut s,
                crate::state::STORE_BACKUP_SYNC_STATE,
                Some(password),
            )
            .unwrap();
        for mirror in bkp_state.mirrors_by_write_url.values_mut() {
            mirror.base_uploaded_at = now_secs.saturating_sub(10 * 86_400);
        }
        crate::state::save_store(
            &mut s,
            crate::state::STORE_BACKUP_SYNC_STATE,
            &bkp_state,
            Some(password),
        )
        .unwrap();
    }

    server.slots.lock().unwrap().clear();
    server.etags.lock().unwrap().clear();
    {
        let mut s = state.service.lock().unwrap();
        s.save_blob(
            crate::state::StorageTier::Sealed,
            "wipe_past_ttl",
            b"step-3",
            Some(password),
        )
        .unwrap();
    }
    let res3 = super::sync_backup_with_standards_impl(
        Some(password.to_string()),
        None,
        HashMap::new(),
        &state,
    )
    .await
    .unwrap();
    assert_eq!(res3.uploaded_to, 1, "errors: {:?}", res3.errors);
    let lc3 = state
        .get_or_load_internal_lifecycle_locked(Some(password))
        .unwrap();
    assert!(
        lc3.wallet_sync_alert.is_none(),
        "expired slot beyond ttl_days must not raise unexpected_data_loss alert: {:?}",
        lc3.wallet_sync_alert
    );
}

#[test]
fn test_preview_mnemonic_identity_collision_and_passphrase_isolation() {
    let base_dir = temp_test_dir("preview_collision");
    let wallet_dir = base_dir.join("wallet");
    let password = "TestPassword123!";
    let mut service = AppService::new(&wallet_dir).unwrap();
    service
        .create_profile(
            "Alice Root",
            PHRASE,
            None,
            password,
            human_money_core::MnemonicLanguage::English,
            "inst-1".to_string(),
            true,
            human_money_core::ProfileCreationOrigin::Fresh,
        )
        .unwrap();

    // Same secrets -> collides with Alice Root
    let root_preview = super::preview_mnemonic_identity_impl(
        PHRASE,
        None,
        Some(MnemonicLanguage::English),
        &wallet_dir,
        &service,
    )
    .unwrap();
    let coll = root_preview
        .local_collision
        .expect("root profile must collide");
    assert_eq!(coll.profile_name, "Alice Root");
    assert_eq!(coll.local_epoch, Some(0));
    assert_eq!(coll.local_tx_nonce, Some(0));
    assert!(!coll.is_locked_or_conflicted);

    // Same mnemonic with distinct BIP39 passphrase -> distinct user_id, NO collision
    let sub_preview = super::preview_mnemonic_identity_impl(
        PHRASE,
        Some("different-passphrase"),
        Some(MnemonicLanguage::English),
        &wallet_dir,
        &service,
    )
    .unwrap();
    assert!(sub_preview.user_id.starts_with("did:key:z"));
    assert_ne!(sub_preview.user_id, root_preview.user_id);
    assert!(sub_preview.local_collision.is_none());
}

#[tokio::test]
async fn test_probe_sync_backup_found_and_not_found() {
    use crate::test_support::{
        create_test_state, setup_test_app as setup_sync_test_app, MockSyncServer, ALICE_PHRASE,
    };

    let base_dir = temp_test_dir("probe_sync_backup_test");
    let wallet_dir = base_dir.join("wallet");
    let tmp_restore_dir = base_dir.join("tmp_restore");
    let password = "TestPassword123!";
    let service = setup_sync_test_app(&wallet_dir, "Alice", ALICE_PHRASE, password);
    let state = create_test_state(service);

    let (_admin_sk, admin_vk, _) = humoco_market::derive_drop_admin_keypair(&[0x55u8; 32], 0);
    let drop_pub = hex::encode(admin_vk.to_bytes());
    let server = MockSyncServer::start("alice_probe".to_string(), drop_pub.clone()).await;

    let stealth_pk = {
        let s = state.service.lock().unwrap();
        let my_ed_sk = s
            .with_wallet_and_identity(|_w, id| id.signing_key.clone())
            .unwrap();
        humoco_market::derive_member_stealth_pubkey(&my_ed_sk, &drop_pub).unwrap()
    };
    server.members.lock().unwrap().push(stealth_pk.clone());

    let write_url = format!("{}/sync.php", server.base_url);
    let read_url = format!("{}/alice_probe", server.base_url);

    {
        let mut s = state.service.lock().unwrap();
        state
            .mutate_security_policy(&mut s, Some(password), |policy| {
                policy.sync_backup_enabled = true;
                policy.market_selected_syncs = vec![crate::models::FrontendSyncDescriptor {
                    write_url: write_url.clone(),
                    read_url: read_url.clone(),
                    drop_pub: drop_pub.clone(),
                    ..Default::default()
                }];
            })
            .unwrap();
    }

    // 1. Before any backup is uploaded -> status must be "not_found" + resolved_sync_targets populated
    let probe_dir_empty = base_dir.join("empty_wallet");
    let empty_state = create_test_state(AppService::new(&probe_dir_empty).unwrap());
    let not_found_res = super::probe_sync_backup_impl(
        vec![write_url.clone()],
        ALICE_PHRASE.to_string(),
        None,
        Some(MnemonicLanguage::English),
        &probe_dir_empty,
        &tmp_restore_dir,
        &empty_state,
    )
    .await
    .unwrap();
    assert_eq!(not_found_res.status, "not_found");
    assert_eq!(not_found_res.resolved_sync_targets.len(), 1);
    assert_eq!(not_found_res.resolved_sync_targets[0].drop_pub, drop_pub);

    // 2. Upload backup, then probe with only plain write_url (tests fetch_sync_info + stealth resolution!)
    let sync_res = super::sync_backup_with_standards_impl(
        Some(password.to_string()),
        None,
        HashMap::new(),
        &state,
    )
    .await
    .unwrap();
    assert_eq!(sync_res.uploaded_to, 1);

    let found_res = super::probe_sync_backup_impl(
        vec![write_url.clone()],
        ALICE_PHRASE.to_string(),
        None,
        Some(MnemonicLanguage::English),
        &wallet_dir,
        &tmp_restore_dir,
        &state,
    )
    .await
    .unwrap();
    assert_eq!(found_res.status, "found");
    assert_eq!(found_res.matched_key_kind.as_deref(), Some("stealth"));
    assert!(found_res
        .staged_path
        .as_deref()
        .is_some_and(|p| Path::new(p).exists()));
    let inspection = found_res.inspection.expect("inspection must be populated");
    assert_eq!(inspection.profile_name, "Alice");
    let coll = inspection
        .local_collision
        .expect("found backup must report local profile collision");
    assert_eq!(coll.profile_name, "Alice");
    assert!(!coll.is_locked_or_conflicted);
}

#[tokio::test]
async fn test_replace_local_profile_and_reset_password_via_backup() {
    let base_dir = temp_test_dir("replace_and_pw_reset");
    let wallet_dir = base_dir.join("wallet");
    let standards_dir = base_dir.join("voucher_standards");
    let tmp_restore_dir = base_dir.join("tmp_restore");
    let old_pass = "OldPassword123!";
    let new_pass = "NewPassword456!";
    let bkp_pass = "BackupSecret789!";

    let mut service = setup_test_app(&wallet_dir, "Alice", old_pass);
    let original_folder = service.list_profiles().unwrap()[0].folder_name.clone();
    let alice_uid = service
        .with_wallet(|w| w.get_user_id().to_string())
        .unwrap();

    let bkp_file = base_dir.join("alice.hmcbackup");
    export_backup_file_for_test(
        &bkp_file,
        BackupProtection::CustomBackupPassword(bkp_pass),
        Some(old_pass),
        &mut service,
        HashMap::new(),
    )
    .unwrap();
    service.logout();

    let state = crate::test_support::create_test_state(service);

    // 1. Reset local password via backup password on the bound device
    super::reset_local_password_via_backup_impl(
        &original_folder,
        &bkp_file,
        "password",
        Some(bkp_pass),
        None,
        None,
        None,
        new_pass,
        "device-test-1".to_string(),
        &wallet_dir,
        &tmp_restore_dir,
        &state,
        None,
    )
    .unwrap();

    {
        let mut s = state.service.lock().unwrap();
        s.logout();
        let old_login_err = s
            .login(
                &original_folder,
                old_pass,
                false,
                "device-test-1".to_string(),
            )
            .expect_err("old password must be rejected after reset");
        assert!(
            matches!(
                &old_login_err,
                human_money_core::Error::Storage(
                    human_money_core::StorageError::AuthenticationFailed
                )
            ),
            "unexpected login error with old password: {}",
            old_login_err
        );
        s.login(
            &original_folder,
            new_pass,
            false,
            "device-test-1".to_string(),
        )
        .expect("new password must unlock wallet after reset");
        assert_eq!(
            s.with_wallet(|w| w.get_user_id().to_string()).unwrap(),
            alice_uid
        );
        s.logout();
    }

    // 2. Restore with replace_folder_name -> keeps clean name "Alice" and deletes original_folder
    let (outcome, _) = super::finalize_restored_wallet_and_reconcile_l2(
        &bkp_file,
        BackupRestoreCredentials::BackupPassword(bkp_pass),
        new_pass,
        "inst-replace".to_string(),
        Some(&original_folder),
        &wallet_dir,
        &standards_dir,
        &tmp_restore_dir,
        &state,
        None,
        None,
    )
    .await
    .unwrap();

    assert_eq!(outcome.profile_name, "Alice");
    assert_ne!(outcome.folder_name, original_folder);
    assert!(!wallet_dir.join(&original_folder).exists());

    let remaining_profiles = {
        let s = state.service.lock().unwrap();
        s.list_profiles().unwrap()
    };
    assert_eq!(remaining_profiles.len(), 1);
    assert_eq!(remaining_profiles[0].profile_name, "Alice");
    assert_eq!(remaining_profiles[0].folder_name, outcome.folder_name);
}

#[tokio::test]
async fn test_sync_backup_respects_wifi_only_skip() {
    use crate::test_support::{
        create_test_state, setup_test_app as setup_sync_test_app, ALICE_PHRASE,
    };

    let base_dir = temp_test_dir("sync_backup_wifi_only_skip");
    let wallet_dir = base_dir.join("wallet");
    let password = "TestPassword123!";
    let service = setup_sync_test_app(&wallet_dir, "Alice", ALICE_PHRASE, password);
    let state = create_test_state(service);

    {
        let mut s = state.service.lock().unwrap();
        state
            .mutate_security_policy(&mut s, Some(password), |policy| {
                policy.sync_backup_enabled = true;
            })
            .unwrap();
        state
            .mutate_ui_preferences(&mut s, Some(password), |prefs| {
                prefs.market_poll_wifi_only = true;
            })
            .unwrap();
    }

    let metered_res = super::sync_backup_with_standards_impl(
        Some(password.to_string()),
        Some(false),
        HashMap::new(),
        &state,
    )
    .await
    .unwrap();
    assert!(metered_res.skipped_wifi_only);
    assert_eq!(metered_res.uploaded_to, 0);
    assert!(metered_res.errors.is_empty());

    let manual_res = super::sync_backup_with_standards_impl(
        Some(password.to_string()),
        None,
        HashMap::new(),
        &state,
    )
    .await
    .unwrap();
    assert!(!manual_res.skipped_wifi_only);
}

#[tokio::test]
async fn k3_reconcile_restored_wallet_honors_fork_alert_vs_honest_offline() {
    let base_dir = temp_test_dir("k3_restore_reconcile");
    let password = "TestPassword123!";
    let svc = crate::test_support::setup_test_app(
        &base_dir,
        "Alice",
        crate::test_support::ALICE_PHRASE,
        password,
    );
    let state = crate::test_support::create_test_state(svc);

    // 1. Honest wallet without fork/stale alert and 0 anchored vouchers clears pending_restore_l2_reconciliation
    {
        let mut s = state.lock_service().unwrap();
        state
            .save_internal_lifecycle(
                &mut s,
                crate::settings::InternalLifecycleState {
                    pending_restore_l2_reconciliation: true,
                    wallet_sync_alert: None,
                    ..Default::default()
                },
                Some(password),
            )
            .unwrap();
    }
    let res_honest = super::reconcile_restored_wallet_l2_impl(Some(password.to_string()), &state)
        .await
        .unwrap();
    assert!(!res_honest.pending_restore_l2_reconciliation);

    // 2. Wallet with an active offline (N=0) voucher AND active stale_local_backup alert stays blocked
    {
        let ft_toml = human_money_core::test_utils::REGULAR_TEST_STANDARD_TOML.clone();
        let mut s = state.lock_service().unwrap();
        let creator = s.with_wallet(|w| w.profile.to_public_profile()).unwrap();
        let v_data = human_money_core::models::voucher::NewVoucherData {
            validity_duration: Some("P1Y".to_string()),
            non_redeemable_test_voucher: false,
            nominal_value: human_money_core::models::voucher::ValueDefinition {
                amount: "50.00".to_string(),
                unit: "FT".to_string(),
                ..Default::default()
            },
            collateral: None,
            creator_profile: creator,
            layer2_anchor: None,
            required_signatures: std::collections::BTreeMap::new(),
        };
        s.create_new_voucher(&ft_toml, v_data, Some(password))
            .unwrap();
        state
            .save_internal_lifecycle(
                &mut s,
                crate::settings::InternalLifecycleState {
                    pending_restore_l2_reconciliation: true,
                    wallet_sync_alert: Some(crate::settings::WalletSyncAlert {
                        kind: "stale_local_backup".to_string(),
                        mirror_write_url: "https://sync.example/sync.php".to_string(),
                        remote_epoch: Some(1),
                        remote_tx_nonce: Some(5),
                        local_epoch: 1,
                        local_tx_nonce: 2,
                        detected_at: "2026-11-20T00:00:00Z".to_string(),
                        has_signed_ack_proof: true,
                    }),
                    ..Default::default()
                },
                Some(password),
            )
            .unwrap();
    }
    let res_alert = super::reconcile_restored_wallet_l2_impl(Some(password.to_string()), &state)
        .await
        .unwrap();
    assert!(
        res_alert.pending_restore_l2_reconciliation,
        "K3: stale_local_backup / fork alert must keep pending_restore_l2_reconciliation locked when offline vouchers exist"
    );
}

#[tokio::test]
async fn s07_f14_container_format_and_sync_input_cap_enforced() {
    // Invariant: Container format parsers reject foreign version tags and probe_sync_backup_impl
    // enforces 1..=MAX_PROBE_SYNC_INPUTS bounds while valid containers/deltas pass.
    let base_dir = temp_test_dir("s07_f14_container_bounds");
    let mut src_svc = setup_test_app(&base_dir.join("src"), "Alice", "pw-src");
    let good_file = base_dir.join("good_format.hmcbackup");
    export_backup_file_for_test(
        &good_file,
        BackupProtection::MnemonicOnly,
        Some("pw-src"),
        &mut src_svc,
        HashMap::new(),
    )
    .unwrap();
    let probe_ok = probe_wallet_backup_impl(&good_file.to_string_lossy())
        .expect("valid v1 container format baseline must probe cleanly");
    assert_eq!(probe_ok.protection_mode, "mnemonic");

    let bad_file = base_dir.join("bad_format.hmcbackup");
    let container = PortableBackupContainer {
        container_format: "evil-backup-v99".to_string(),
        created_at: Utc::now().to_rfc3339(),
        manifest_hex: hex::encode(b"{}"),
        blobs_hex: HashMap::new(),
        custom_standards: HashMap::new(),
    };
    fs::write(&bad_file, serde_json::to_vec(&container).unwrap()).unwrap();
    let probe_err = probe_wallet_backup_impl(&bad_file.to_string_lossy())
        .expect_err("S07-F14: probe_wallet_backup_impl must reject unexpected container_format");
    assert!(
        probe_err
            .message
            .contains("Unsupported backup container format: evil-backup-v99"),
        "unexpected container_format error: {}",
        probe_err.message
    );

    let mut base = PortableBackupContainer {
        container_format: "humoco-app-backup-v1".to_string(),
        created_at: Utc::now().to_rfc3339(),
        manifest_hex: hex::encode(b"base"),
        blobs_hex: HashMap::new(),
        custom_standards: HashMap::new(),
    };
    let good_delta = BackupDeltaContainer {
        container_format: "humoco-app-backup-delta-v1".to_string(),
        created_at: Utc::now().to_rfc3339(),
        base_manifest_sha256: sha256_hex(b"base"),
        manifest_hex: hex::encode(b"mid"),
        put_blobs_hex: HashMap::new(),
        delete_blobs: vec![],
        custom_standards: HashMap::new(),
    };
    merge_backup_delta_into_base(&mut base, &good_delta)
        .expect("valid delta container format baseline must merge");

    let bad_delta = BackupDeltaContainer {
        container_format: "evil-delta-v99".to_string(),
        created_at: Utc::now().to_rfc3339(),
        base_manifest_sha256: sha256_hex(b"mid"),
        manifest_hex: hex::encode(b"new"),
        put_blobs_hex: HashMap::new(),
        delete_blobs: vec![],
        custom_standards: HashMap::new(),
    };
    let delta_err = merge_backup_delta_into_base(&mut base, &bad_delta)
        .expect_err("S07-F14: merge_backup_delta_into_base must reject unexpected delta format");
    assert!(
        delta_err.contains("Unsupported backup delta container format: evil-delta-v99"),
        "unexpected delta format error: {}",
        delta_err
    );

    let svc = AppService::new(&base_dir.join("w")).unwrap();
    let state = crate::test_support::create_test_state(svc);
    let empty_err = probe_sync_backup_impl(
        vec!["   ".to_string()],
        PHRASE.to_string(),
        None,
        Some(MnemonicLanguage::English),
        &base_dir.join("w"),
        &base_dir.join("tmp"),
        &state,
    )
    .await
    .expect_err("empty sync input list must be rejected");
    assert!(
        empty_err
            .message
            .contains("Sync-Dienst-Adresse darf nicht leer sein"),
        "unexpected empty sync input error: {}",
        empty_err.message
    );

    let too_many: Vec<String> = (0..33)
        .map(|i| format!("https://sync{}.example.org/sync.php", i))
        .collect();
    let cap_err = probe_sync_backup_impl(
        too_many,
        PHRASE.to_string(),
        None,
        Some(MnemonicLanguage::English),
        &base_dir.join("w"),
        &base_dir.join("tmp"),
        &state,
    )
    .await
    .expect_err("S07-F14: probe_sync_backup_impl must reject > 32 sync inputs");
    assert!(
        cap_err
            .message
            .contains("Too many sync inputs (33 > maximum 32)"),
        "unexpected cap error: {}",
        cap_err.message
    );
}

#[tokio::test]
async fn s07_f3_reset_password_via_backup_preserves_fork_lock_reason() {
    let base_dir = temp_test_dir("s07_f3_preserve_fork_lock");
    let wallet_dir = base_dir.join("wallet");
    let tmp_restore_dir = base_dir.join("tmp_restore");
    let old_pass = "OldPassword123!";
    let new_pass = "NewPassword456!";
    let bkp_pass = "BackupSecret789!";

    // Create profile WITHOUT retaining mnemonic so reset_local_password_via_backup takes the direct recovery branch
    let mut service = AppService::new(&wallet_dir).unwrap();
    service
        .create_profile(
            "Alice",
            PHRASE,
            None,
            old_pass,
            human_money_core::MnemonicLanguage::English,
            "device-f3".into(),
            false,
            human_money_core::ProfileCreationOrigin::Fresh,
        )
        .unwrap();
    let folder_name = service.list_profiles().unwrap()[0].folder_name.clone();
    let bkp_file = base_dir.join("alice.hmcbackup");
    export_backup_file_for_test(
        &bkp_file,
        BackupProtection::CustomBackupPassword(bkp_pass),
        Some(old_pass),
        &mut service,
        HashMap::new(),
    )
    .unwrap();
    service
        .persist_seal_lock_reason(
            human_money_core::models::seal::SealLockReason::ForkDetected,
            Some(old_pass),
        )
        .unwrap();
    service.logout();

    let state = crate::test_support::create_test_state(service);
    let reset_err = super::reset_local_password_via_backup_impl(
        &folder_name,
        &bkp_file,
        "password",
        Some(bkp_pass),
        None,
        None,
        None,
        new_pass,
        "device-f3".to_string(),
        &wallet_dir,
        &tmp_restore_dir,
        &state,
        None,
    )
    .unwrap_err();
    assert_eq!(
        reset_err.code, "error.security.walletLockedDueToFork",
        "S07-F3: fork-locked wallet must NOT silently unlock via backup-password reset"
    );
    assert!(
        !state.lock_service().unwrap().is_wallet_unlocked(),
        "S07-F3: failed login on fork-locked wallet must not leave an unlocked session"
    );

    let disk_storage = FileStorage::new(wallet_dir.join(&folder_name));
    let disk_seal = disk_storage
        .load_seal(&AuthMethod::Password(new_pass))
        .unwrap()
        .expect("persisted seal must exist under new password");
    assert_eq!(
        disk_seal.lock_reason,
        Some(human_money_core::models::seal::SealLockReason::ForkDetected),
        "S07-F3: reset_local_password_via_backup must preserve existing ForkDetected seal lock on disk"
    );
}

#[tokio::test]
async fn s07_f3_reset_password_via_backup_preserves_fork_lock_with_retained_mnemonic_and_mnemonic_mode(
) {
    let base_dir = temp_test_dir("s07_f3_preserve_fork_lock_mnemonic");
    let wallet_dir = base_dir.join("wallet");
    let tmp_restore_dir = base_dir.join("tmp_restore");
    let old_pass = "OldPassword123!";
    let pass_after_bkp = "NewPassword456!";
    let pass_after_mnemonic = "NewPassword789!";
    let bkp_pass = "BackupSecret789!";

    // Create profile WITH retaining mnemonic so `credential_mode = "password"` takes the mnemonic recovery branch.
    let mut service = AppService::new(&wallet_dir).unwrap();
    service
        .create_profile(
            "Alice",
            PHRASE,
            None,
            old_pass,
            human_money_core::MnemonicLanguage::English,
            "device-f3-mnemonic".into(),
            true,
            human_money_core::ProfileCreationOrigin::Fresh,
        )
        .unwrap();
    let folder_name = service.list_profiles().unwrap()[0].folder_name.clone();
    let bkp_file = base_dir.join("alice.hmcbackup");
    export_backup_file_for_test(
        &bkp_file,
        BackupProtection::CustomBackupPassword(bkp_pass),
        Some(old_pass),
        &mut service,
        HashMap::new(),
    )
    .unwrap();
    service
        .persist_seal_lock_reason(
            human_money_core::models::seal::SealLockReason::ForkDetected,
            Some(old_pass),
        )
        .unwrap();
    let disk_storage = FileStorage::new(wallet_dir.join(&folder_name));
    let seal_before = disk_storage
        .load_seal(&AuthMethod::Password(old_pass))
        .unwrap()
        .expect("seal before reset must exist");
    service.logout();

    let state = crate::test_support::create_test_state(service);
    let err_bkp = super::reset_local_password_via_backup_impl(
        &folder_name,
        &bkp_file,
        "password",
        Some(bkp_pass),
        None,
        None,
        None,
        pass_after_bkp,
        "device-f3-mnemonic".to_string(),
        &wallet_dir,
        &tmp_restore_dir,
        &state,
        None,
    )
    .unwrap_err();
    assert_eq!(err_bkp.code, "error.security.walletLockedDueToFork");
    assert!(!state.lock_service().unwrap().is_wallet_unlocked());
    let seal_after_bkp = disk_storage
        .load_seal(&AuthMethod::Password(pass_after_bkp))
        .unwrap()
        .expect("seal must be readable with new password after retained-mnemonic backup reset");
    assert_eq!(
        seal_after_bkp.lock_reason,
        Some(human_money_core::models::seal::SealLockReason::ForkDetected)
    );
    assert_eq!(
        seal_after_bkp.seal.payload.epoch,
        seal_before.seal.payload.epoch
    );

    let err_mnemonic = super::reset_local_password_via_backup_impl(
        &folder_name,
        &bkp_file,
        "mnemonic",
        None,
        Some(PHRASE),
        None,
        Some(crate::models::MnemonicLanguage::English),
        pass_after_mnemonic,
        "device-f3-mnemonic".to_string(),
        &wallet_dir,
        &tmp_restore_dir,
        &state,
        None,
    )
    .unwrap_err();
    assert_eq!(err_mnemonic.code, "error.security.walletLockedDueToFork");
    assert!(!state.lock_service().unwrap().is_wallet_unlocked());
    let seal_after_mnemonic = disk_storage
        .load_seal(&AuthMethod::Password(pass_after_mnemonic))
        .unwrap()
        .expect("seal must be readable with new password after mnemonic reset");
    assert_eq!(
        seal_after_mnemonic.lock_reason,
        Some(human_money_core::models::seal::SealLockReason::ForkDetected)
    );
    assert_eq!(
        seal_after_mnemonic.seal.payload.epoch,
        seal_before.seal.payload.epoch
    );
}

#[tokio::test]
async fn s07_f7_f8_restore_rejects_metadata_spoof_replace_and_preserves_unrelated_tmp_restore_file()
{
    let base_dir = temp_test_dir("s07_f7_f8_restore_safety");
    let wallet_dir = base_dir.join("wallet");
    let standards_dir = base_dir.join("standards");
    let tmp_restore_dir = base_dir.join("tmp_restore");
    let pass = "TestPassword123!";

    let mut service = AppService::new(&wallet_dir).unwrap();
    service
        .create_profile(
            "Bob Victim",
            crate::test_support::BOB_PHRASE,
            None,
            pass,
            human_money_core::MnemonicLanguage::English,
            "inst-bob".into(),
            true,
            human_money_core::ProfileCreationOrigin::Fresh,
        )
        .unwrap();
    let bob_folder = service.list_profiles().unwrap()[0].folder_name.clone();
    service.logout();

    // Create Alice in another dir and export a backup into a user folder whose name contains "tmp_restore"
    let alice_src_dir = base_dir.join("alice_src");
    let mut alice_svc = setup_test_app(&alice_src_dir, "Alice", pass);
    let alice_uid = alice_svc
        .with_wallet(|w| w.get_user_id().to_string())
        .unwrap();
    let user_dir = base_dir.join("my_tmp_restore_backups");
    fs::create_dir_all(&user_dir).unwrap();
    let user_bkp = user_dir.join("alice.hmcbackup");
    export_backup_file_for_test(
        &user_bkp,
        BackupProtection::MnemonicOnly,
        Some(pass),
        &mut alice_svc,
        HashMap::new(),
    )
    .unwrap();

    // Poison profile_metadata.json so Bob's folder claims Alice's user_id!
    record_profile_metadata_in_dir(&wallet_dir, &bob_folder, Some(alice_uid)).unwrap();

    let state = crate::test_support::create_test_state(service);

    // 1. S07-F7: Attempting to replace Bob's folder using Alice's backup MUST fail (not silently keep or delete Bob!)
    let replace_err = super::finalize_restored_wallet_and_reconcile_l2(
        &user_bkp,
        BackupRestoreCredentials::Mnemonic {
            phrase: PHRASE,
            passphrase: None,
            language: human_money_core::MnemonicLanguage::English,
        },
        pass,
        "inst-f7".to_string(),
        Some(&bob_folder),
        &wallet_dir,
        &standards_dir,
        &tmp_restore_dir,
        &state,
        None,
        None,
    )
    .await
    .expect_err("S07-F7: replacing another user's folder via poisoned profile_metadata.json must fail closed");
    assert!(
        replace_err
            .message
            .contains("cryptographic ownership could not be verified"),
        "unexpected metadata spoof replace error: {}",
        replace_err.message
    );
    assert!(
        wallet_dir.join(&bob_folder).exists(),
        "S07-F7: victim folder must NOT be deleted"
    );

    // 2. S07-F8: Restoring Alice cleanly must NOT delete user_bkp outside tmp_restore_dir
    let ok_res = super::finalize_restored_wallet_and_reconcile_l2(
        &user_bkp,
        BackupRestoreCredentials::Mnemonic {
            phrase: PHRASE,
            passphrase: None,
            language: human_money_core::MnemonicLanguage::English,
        },
        pass,
        "inst-f8".to_string(),
        None,
        &wallet_dir,
        &standards_dir,
        &tmp_restore_dir,
        &state,
        None,
        None,
    )
    .await;
    assert!(ok_res.is_ok());
    assert!(
        user_bkp.exists(),
        "S07-F8: backup file outside tmp_restore_dir whose path contains 'tmp_restore' must NOT be deleted"
    );
}

#[tokio::test]
async fn s07_f10_f17_uncached_ack_rejected_no_tofu_and_timeout_zero_backup_status() {
    use crate::test_support::{
        create_test_state, setup_test_app as setup_sync_test_app, MockSyncServer, ALICE_PHRASE,
    };

    let base_dir = temp_test_dir("s07_f10_f17_no_tofu_timeout_zero");
    let wallet_dir = base_dir.join("wallet");
    let password = "TestPassword123!";
    let service = setup_sync_test_app(&wallet_dir, "Alice", ALICE_PHRASE, password);
    let state = create_test_state(service);

    // Configure an uncached mirror (no verified l2_probe_cache entry) -> SlotAckReceipt must NOT be accepted via TOFU!
    let (_admin_sk, admin_vk, _) = humoco_market::derive_drop_admin_keypair(&[0x77u8; 32], 0);
    let drop_pub = hex::encode(admin_vk.to_bytes());
    let server = MockSyncServer::start("no_tofu_bkp".to_string(), drop_pub.clone()).await;
    let stealth_pk = {
        let s = state.service.lock().unwrap();
        let sk = s
            .with_wallet_and_identity(|_w, id| id.signing_key.clone())
            .unwrap();
        humoco_market::derive_member_stealth_pubkey(&sk, &drop_pub).unwrap()
    };
    server.members.lock().unwrap().push(stealth_pk);

    let write_url = format!("{}/sync.php", server.base_url);
    let read_url = format!("{}/no_tofu_bkp", server.base_url);
    {
        let mut s = state.service.lock().unwrap();
        state
            .mutate_security_policy(&mut s, Some(password), |policy| {
                policy.sync_backup_enabled = true;
                policy.market_selected_syncs = vec![crate::models::FrontendSyncDescriptor {
                    write_url: write_url.clone(),
                    read_url: read_url.clone(),
                    drop_pub: drop_pub.clone(),
                    ..Default::default()
                }];
                // Also add a revoked public sync that must be ignored
                policy.public_syncs = vec![crate::settings::StoredPublicSync {
                    write_url: "https://revoked.example.org/sync.php".to_string(),
                    read_url: "https://revoked.example.org/data".to_string(),
                    drop_pub: "99".repeat(32),
                    register_url: None,
                    access_pubkey: "88".repeat(32),
                    enabled: true,
                    authorized_channels: vec![],
                    status: "revoked".to_string(),
                    sunset_at: None,
                    revocation_reason: None,
                    replacement: None,
                    ..Default::default()
                }];
            })
            .unwrap();
    }

    let res = super::sync_backup_with_standards_impl(
        Some(password.to_string()),
        None,
        HashMap::new(),
        &state,
    )
    .await
    .unwrap();
    assert_eq!(res.uploaded_to, 1);
    assert_eq!(res.authorized_targets, 1);

    let stored_sync_state: crate::state::StoredBackupSyncState = {
        let mut s = state.service.lock().unwrap();
        crate::state::load_store_or_default(
            &mut s,
            crate::state::STORE_BACKUP_SYNC_STATE,
            Some(password),
        )
        .unwrap()
    };
    let norm_url = normalize_sync_url(&write_url);
    let mirror = stored_sync_state
        .mirrors_by_write_url
        .get(&norm_url)
        .expect("mirror state must be keyed by normalized write_url");
    assert!(
        mirror.last_slot_ack.is_none(),
        "S07-F10: uncached mirror SlotAckReceipt must NOT be accepted via TOFU"
    );

    // S07-F17: get_backup_status_impl must work under session_timeout_seconds == 0 with cached own_sync_descriptor
    {
        let mut s = state.service.lock().unwrap();
        state
            .mutate_security_policy(&mut s, Some(password), |policy| {
                policy.session_timeout_seconds = 0;
                policy.market_selected_syncs.clear();
                policy.public_syncs.clear();
            })
            .unwrap();
        let own_admin = crate::state::StoredSyncAdmin {
            descriptor: humoco_market::DropDescriptor {
                write_url: write_url.clone(),
                read_url: read_url.clone(),
                slot_id: None,
                drop_pub: drop_pub.clone(),
            },
            sync_index: 0,
            data_dir: "no_tofu_bkp".to_string(),
            max_members: 50,
            max_total_storage_mb: 100,
            max_user_storage_mb: 10,
            policies: Default::default(),
            allow: vec![],
            last_members_hash: Default::default(),
            revocation: None,
            relocation: None,
        };
        crate::state::save_store(
            &mut s,
            crate::state::STORE_SYNC_ADMIN,
            &Some(own_admin),
            Some(password),
        )
        .unwrap();
    }

    let mut reloaded_svc = AppService::new(&wallet_dir).unwrap();
    let folder = reloaded_svc.list_profiles().unwrap()[0].folder_name.clone();
    reloaded_svc
        .login(&folder, password, false, "device-drops-test".to_string())
        .unwrap();
    let reloaded_state = create_test_state(AppService::new(&wallet_dir).unwrap());
    {
        reloaded_state
            .initialize_profile_session(&mut reloaded_svc, password)
            .unwrap();
        *reloaded_state.service.lock().unwrap() = reloaded_svc;
    }

    let status = super::get_backup_status_impl(&reloaded_state).unwrap();
    assert!(
        status.has_authorized_sync_backup_target,
        "S07-F17: get_backup_status_impl must read cached own_sync_descriptor under timeout == 0"
    );
}

#[tokio::test]
async fn s07_f1_reconcile_restored_wallet_blocks_clear_when_fork_alert_with_offline_and_anchored_vouchers(
) {
    use crate::test_support::{create_test_state, setup_test_app, ALICE_PHRASE};
    use human_money_core::humoco_proto::manifest::AnchorManifest;
    use human_money_core::models::voucher::{NewVoucherData, ValueDefinition};

    let base_dir = temp_test_dir("s07_f1_fork_with_anchored_and_offline");
    let password = "TestPassword123!";
    let svc = setup_test_app(&base_dir, "Alice", ALICE_PHRASE, password);
    let state = create_test_state(svc);

    // Start a mock server acting as a healthy L2 static lock server for the anchored voucher
    let (admin_sk, admin_vk, _) = humoco_market::derive_drop_admin_keypair(&[0x55u8; 32], 0);
    let drop_pub = hex::encode(admin_vk.to_bytes());
    let server = crate::test_support::MockSyncServer::start("f1_l2".to_string(), drop_pub).await;
    let lock_pub_bytes =
        human_money_core::humoco_proto::decode_hex_fixed::<32>(&server.lock_pubkey).unwrap();

    let manifest = AnchorManifest {
        server: crate::sync_client::signed_server_entry_for_test(
            format!("{}/sync.php", server.base_url),
            format!("{}/f1_l2", server.base_url),
            &admin_sk,
            lock_pub_bytes,
        ),
        creator_root_pub: [0x22u8; 32],
        issued_at_ms: 1_760_000_000_000,
        retain_until_quarter: 20294,
    };
    let anchor_id = manifest.anchor_id().unwrap();

    {
        let ft_toml = human_money_core::test_utils::REGULAR_TEST_STANDARD_TOML.clone();
        let mut s = state.lock_service().unwrap();
        let creator = s.with_wallet(|w| w.profile.to_public_profile()).unwrap();

        // 1. Active offline voucher (N=0)
        s.create_new_voucher(
            &ft_toml,
            NewVoucherData {
                validity_duration: Some("P1Y".to_string()),
                non_redeemable_test_voucher: false,
                nominal_value: ValueDefinition {
                    amount: "20.00".to_string(),
                    unit: "FT".to_string(),
                    ..Default::default()
                },
                collateral: None,
                creator_profile: creator.clone(),
                layer2_anchor: None,
                required_signatures: std::collections::BTreeMap::new(),
            },
            Some(password),
        )
        .unwrap();

        // 2. Active anchored voucher (N=1) with manifest stored in wallet
        s.update_l2_anchor_manifest(manifest, Some(password))
            .unwrap();
        s.create_new_voucher(
            &ft_toml,
            NewVoucherData {
                validity_duration: Some("P1Y".to_string()),
                non_redeemable_test_voucher: false,
                nominal_value: ValueDefinition {
                    amount: "30.00".to_string(),
                    unit: "FT".to_string(),
                    ..Default::default()
                },
                collateral: None,
                creator_profile: creator,
                layer2_anchor: Some(anchor_id),
                required_signatures: std::collections::BTreeMap::new(),
            },
            Some(password),
        )
        .unwrap();

        // 3. Set active fork_detected alert + ForkDetected seal lock + pending_restore_l2_reconciliation
        s.persist_seal_lock_reason(
            human_money_core::models::seal::SealLockReason::ForkDetected,
            Some(password),
        )
        .unwrap();
        state
            .save_internal_lifecycle(
                &mut s,
                crate::settings::InternalLifecycleState {
                    pending_restore_l2_reconciliation: true,
                    wallet_sync_alert: Some(crate::settings::WalletSyncAlert {
                        kind: "fork_detected".to_string(),
                        mirror_write_url: "https://sync.example.org/sync.php".to_string(),
                        remote_epoch: Some(1),
                        remote_tx_nonce: Some(4),
                        local_epoch: 1,
                        local_tx_nonce: 2,
                        detected_at: "2026-11-21T00:00:00Z".to_string(),
                        has_signed_ack_proof: true,
                    }),
                    ..Default::default()
                },
                Some(password),
            )
            .unwrap();
    }

    let res = super::reconcile_restored_wallet_l2_impl(Some(password.to_string()), &state)
        .await
        .unwrap();
    assert_eq!(res.active_voucher_queries_count, 1);
    assert!(
        res.pending_restore_l2_reconciliation,
        "S07-F1: fork alert + active offline voucher must keep pending_restore_l2_reconciliation locked even when anchored voucher resolves"
    );
    let seal_lock = state
        .lock_service()
        .unwrap()
        .get_seal_lock_reason(Some(password))
        .unwrap();
    assert_eq!(
        seal_lock,
        Some(human_money_core::models::seal::SealLockReason::ForkDetected),
        "S07-F1: ForkDetected seal lock must NOT be cleared while offline voucher is exposed"
    );
}

async fn setup_3way_backup_harness(
    dir_tag: &str,
    password: &str,
) -> (
    TempDirGuard,
    crate::AppState,
    crate::test_support::MockSyncServer,
    crate::test_support::MockSyncServer,
    crate::test_support::MockSyncServer,
    String,
) {
    use crate::test_support::{
        create_test_state, setup_test_app as setup_sync_test_app, MockSyncServer, ALICE_PHRASE,
    };
    use rand::{rngs::OsRng, RngCore};

    let base_dir = temp_test_dir(dir_tag);
    let service = setup_sync_test_app(&base_dir.join("wallet"), "Alice", ALICE_PHRASE, password);
    let state = create_test_state(service);

    let pk1 = crate::test_support::test_ed25519_pub_hex(0x61);
    let pk2 = crate::test_support::test_ed25519_pub_hex(0x62);
    let pk3 = crate::test_support::test_ed25519_pub_hex(0x63);

    let m1 = MockSyncServer::start("bkp1".to_string(), pk1.clone()).await;
    let m2 = MockSyncServer::start("bkp2".to_string(), pk2.clone()).await;
    let m3 = MockSyncServer::start("bkp3".to_string(), pk3.clone()).await;

    let my_ed_sk = {
        let s = state.service.lock().unwrap();
        s.with_wallet_and_identity(|_, id| id.signing_key.clone())
            .unwrap()
    };
    for (srv, pk) in [(&m1, &pk1), (&m2, &pk2), (&m3, &pk3)] {
        let stealth = humoco_market::derive_member_stealth_pubkey(&my_ed_sk, pk).unwrap();
        srv.members.lock().unwrap().push(stealth);
    }

    {
        let mut s = state.service.lock().unwrap();
        state
            .mutate_security_policy(&mut s, Some(password), |policy| {
                policy.sync_backup_enabled = true;
                policy.market_selected_syncs = vec![
                    crate::models::FrontendSyncDescriptor {
                        write_url: format!("{}/sync.php", m1.base_url),
                        read_url: format!("{}/bkp1", m1.base_url),
                        drop_pub: pk1,
                        status: "active".to_string(),
                        ..Default::default()
                    },
                    crate::models::FrontendSyncDescriptor {
                        write_url: format!("{}/sync.php", m2.base_url),
                        read_url: format!("{}/bkp2", m2.base_url),
                        drop_pub: pk2,
                        status: "active".to_string(),
                        ..Default::default()
                    },
                    crate::models::FrontendSyncDescriptor {
                        write_url: format!("{}/sync.php", m3.base_url),
                        read_url: format!("{}/bkp3", m3.base_url),
                        drop_pub: pk3,
                        status: "active".to_string(),
                        ..Default::default()
                    },
                ];
            })
            .unwrap();

        let mut big_random = vec![0u8; 150 * 1024];
        OsRng.fill_bytes(&mut big_random);
        s.save_blob(
            crate::state::StorageTier::Sealed,
            "large_wallet_data",
            &big_random,
            Some(password),
        )
        .unwrap();
    }

    let seal_hash = {
        let s = state.service.lock().unwrap();
        s.get_current_seal()
            .ok()
            .flatten()
            .and_then(|seal| seal.compute_hash().ok())
            .unwrap_or_default()
    };
    (base_dir, state, m1, m2, m3, seal_hash)
}

#[tokio::test]
async fn wave2_backup_3way_base_convergence_prevents_delta_ping_pong() {
    let password = "TestPassword123!";
    let (_base_dir, state, m1, m2, m3, _seal) =
        setup_3way_backup_harness("wave2_backup_3way_converge", password).await;

    let r1 = super::sync_backup_with_standards_impl(
        Some(password.to_string()),
        None,
        HashMap::new(),
        &state,
    )
    .await
    .unwrap();
    assert_eq!(r1.uploaded_to, 3, "errors: {:?}", r1.errors);

    // Wipe m3's remote Base + mutate local state -> m3 forces Base; ALL 3 converge onto new base_sha256
    m3.slots.lock().unwrap().clear();
    m3.etags.lock().unwrap().clear();
    {
        let mut s = state.service.lock().unwrap();
        s.save_blob(
            crate::state::StorageTier::Sealed,
            "after_wipe_delta",
            b"step-2",
            Some(password),
        )
        .unwrap();
    }
    let r2 = super::sync_backup_with_standards_impl(
        Some(password.to_string()),
        None,
        HashMap::new(),
        &state,
    )
    .await
    .unwrap();
    assert_eq!(r2.uploaded_to, 3, "errors: {:?}", r2.errors);

    {
        let mut s = state.service.lock().unwrap();
        let st = crate::state::load_store_or_default(
            &mut s,
            crate::state::STORE_BACKUP_SYNC_STATE,
            Some(password),
        )
        .unwrap();
        let k1 = crate::services::common::normalize_sync_url(&format!("{}/sync.php", m1.base_url));
        let k2 = crate::services::common::normalize_sync_url(&format!("{}/sync.php", m2.base_url));
        let k3 = crate::services::common::normalize_sync_url(&format!("{}/sync.php", m3.base_url));
        let sha1 = st.mirrors_by_write_url[&k1].base_manifest_sha256.clone();
        let sha2 = st.mirrors_by_write_url[&k2].base_manifest_sha256.clone();
        let sha3 = st.mirrors_by_write_url[&k3].base_manifest_sha256.clone();
        assert_eq!(
            sha1, sha2,
            "m1 & m2 must converge onto identical base_sha256"
        );
        assert_eq!(
            sha2, sha3,
            "m2 & m3 must converge onto identical base_sha256"
        );
    }

    // Round 3 uses compact Delta cleanly without Base ping-pong
    {
        let mut s = state.service.lock().unwrap();
        s.save_blob(
            crate::state::StorageTier::Sealed,
            "delta_after_converge",
            b"step-3",
            Some(password),
        )
        .unwrap();
    }
    let r3 = super::sync_backup_with_standards_impl(
        Some(password.to_string()),
        None,
        HashMap::new(),
        &state,
    )
    .await
    .unwrap();
    assert_eq!(r3.uploaded_to, 3, "errors: {:?}", r3.errors);
    assert!(r3.padded_bytes < 131_072);
}

#[tokio::test]
async fn wave2_backup_mirror3_head_error_keeps_backup_dirty() {
    let password = "TestPassword123!";
    let (_base_dir, state, _m1, _m2, mut m3, _seal) =
        setup_3way_backup_harness("wave2_backup_m3_head_err", password).await;

    let r1 = super::sync_backup_with_standards_impl(
        Some(password.to_string()),
        None,
        HashMap::new(),
        &state,
    )
    .await
    .unwrap();
    assert_eq!(r1.uploaded_to, 3);

    m3._shutdown_tx
        .take()
        .expect("m3 shutdown channel must exist")
        .send(())
        .expect("m3 shutdown send must succeed");
    {
        let mut s = state.service.lock().unwrap();
        s.save_blob(
            crate::state::StorageTier::Sealed,
            "mirror3_down_mut",
            b"step-4",
            Some(password),
        )
        .unwrap();
        let mut lc = state
            .get_or_load_internal_lifecycle(&mut s, Some(password))
            .unwrap();
        lc.backup_dirty = true;
        state
            .save_internal_lifecycle(&mut s, lc, Some(password))
            .unwrap();
    }
    let r2 = super::sync_backup_with_standards_impl(
        Some(password.to_string()),
        None,
        HashMap::new(),
        &state,
    )
    .await
    .unwrap();
    assert_eq!(r2.uploaded_to, 2);
    assert!(!r2.errors.is_empty());
    let mut s = state.service.lock().unwrap();
    let lc = state
        .get_or_load_internal_lifecycle(&mut s, Some(password))
        .unwrap();
    assert!(
        lc.backup_dirty,
        "backup_dirty must remain true when Mirror #3 fails HEAD capability probe"
    );
}

#[tokio::test]
async fn wave5_backup_caps_authorized_mirrors_at_top3_with_fallthrough() {
    let password = "TestPassword123!";
    let (_base_dir, state, m1, m2, m3, _seal) =
        setup_3way_backup_harness("wave5_backup_top3_cap", password).await;
    let pk4 = crate::test_support::test_ed25519_pub_hex(0x64);
    let m4 = crate::test_support::MockSyncServer::start("bkp4".to_string(), pk4.clone()).await;
    let m4_write_url =
        humoco_market::canonicalize_write_url(&format!("{}/sync.php", m4.base_url)).unwrap();
    let acc4 = {
        let s = state.service.lock().unwrap();
        let id_ctx =
            crate::services::common::SyncIdentityContext::from_service(&s, Some(password)).unwrap();
        let (_, _, acc) =
            humoco_market::derive_public_drop_keypair(&id_ctx.master_seed, &pk4).unwrap();
        acc
    };
    m4.members.lock().unwrap().push(acc4.clone());

    // Add a genuinely authorized 4th public sync -> total 4 eligible, must cap uploads at 3 (skipping m4)
    {
        let mut s = state.service.lock().unwrap();
        state
            .mutate_security_policy(&mut s, Some(password), |policy| {
                policy.public_syncs.push(crate::settings::StoredPublicSync {
                    write_url: m4_write_url.clone(),
                    read_url: format!("{}/bkp4", m4.base_url),
                    drop_pub: pk4,
                    access_pubkey: acc4,
                    enabled: true,
                    authorized_channels: vec!["backup".to_string()],
                    status: "active".to_string(),
                    ..Default::default()
                });
            })
            .unwrap();
    }

    let res = super::sync_backup_with_standards_impl(
        Some(password.to_string()),
        None,
        HashMap::new(),
        &state,
    )
    .await
    .unwrap();
    assert_eq!(res.authorized_targets, 3);
    assert_eq!(res.uploaded_to, 3);
    assert!(!m1.slots.lock().unwrap().is_empty());
    assert!(!m2.slots.lock().unwrap().is_empty());
    assert!(!m3.slots.lock().unwrap().is_empty());
    assert!(
        m4.slots.lock().unwrap().is_empty(),
        "Standby #4 backup mirror must NOT receive uploads when Top-3 succeed"
    );

    // Revoke authorization on Mirror #1 -> fallthrough must promote authorized #4 to maintain 3-way redundancy
    m1.members.lock().unwrap().clear();
    {
        let mut s = state.service.lock().unwrap();
        let mut bstate = crate::state::load_store_or_default(
            &mut s,
            crate::state::STORE_BACKUP_SYNC_STATE,
            Some(password),
        )
        .unwrap();
        bstate.base_manifest_sha256 = None;
        bstate.mirrors_by_write_url.clear();
        crate::state::save_store(
            &mut s,
            crate::state::STORE_BACKUP_SYNC_STATE,
            &bstate,
            Some(password),
        )
        .unwrap();
    }
    let res2 = super::sync_backup_with_standards_impl(
        Some(password.to_string()),
        None,
        HashMap::new(),
        &state,
    )
    .await
    .unwrap();
    assert_eq!(res2.authorized_targets, 3);
    assert_eq!(res2.uploaded_to, 3);
    assert!(
        !m4.slots.lock().unwrap().is_empty(),
        "Standby #4 backup mirror must receive fallthrough upload when Mirror #1 becomes unauthorized"
    );
}

#[test]
fn export_wallet_backup_file_requires_full_access_and_preserves_dirty_state() {
    let base_dir = temp_test_dir("export_wallet_full_gate_no_dirty_clear");
    let password = "TestPassword123!";
    let service = setup_test_app(&base_dir.join("wallet"), "Alice", password);
    let state = crate::test_support::create_test_state(service);

    {
        let mut s = state.service.lock().unwrap();
        state
            .mutate_internal_lifecycle(&mut s, Some(password), |lc| {
                lc.backup_dirty = true;
                lc.last_backup_at = None;
            })
            .unwrap();
        let folder = s.list_profiles().unwrap()[0].folder_name.clone();
        s.enable_secondary_auth(
            password,
            "123456",
            human_money_core::SecondaryScope::DailyPay,
        )
        .unwrap();
        s.logout();
        let mode = s
            .login_with_secondary(&folder, "123456", false, "device-test-1".into())
            .unwrap();
        assert_eq!(mode, human_money_core::AccessMode::DailyPay);
    }

    let daily_err = export_wallet_backup_file_with_standards_impl(
        crate::models::BackupProtectionMode::MnemonicOnly,
        None,
        Some("123456"),
        &state,
        HashMap::new(),
    )
    .unwrap_err();
    assert_eq!(daily_err.code, "error.auth.insufficientAccessMode");

    let exported = export_wallet_backup_file_with_standards_impl(
        crate::models::BackupProtectionMode::MnemonicOnly,
        None,
        Some(password),
        &state,
        HashMap::new(),
    )
    .unwrap();

    assert!(exported.summary.total_blobs > 0);
    assert!(exported.summary.destination_path.is_empty());
    let parsed = parse_portable_backup_container(exported.container_json.as_bytes())
        .expect("container_json must parse as valid humoco-app-backup-v1");
    assert_eq!(parsed.container_format, BACKUP_CONTAINER_FORMAT_V1);
    assert_eq!(parsed.blobs_hex.len(), exported.summary.total_blobs);

    let mut s = state.service.lock().unwrap();
    let lc = state
        .get_or_load_internal_lifecycle(&mut s, Some(password))
        .unwrap();
    assert!(
        lc.backup_dirty,
        "export_wallet_backup_file must NOT clear backup_dirty before frontend write succeeds"
    );
    assert_eq!(
        lc.last_backup_at, None,
        "export_wallet_backup_file must NOT set last_backup_at before frontend write succeeds"
    );
}

#[test]
fn mark_wallet_backup_exported_requires_full_access_and_clears_dirty_flag() {
    let base_dir = temp_test_dir("mark_exported_full_gate");
    let password = "TestPassword123!";
    let service = setup_test_app(&base_dir.join("wallet"), "Alice", password);
    let state = crate::test_support::create_test_state(service);

    {
        let mut s = state.service.lock().unwrap();
        state
            .mutate_internal_lifecycle(&mut s, Some(password), |lc| {
                lc.backup_dirty = true;
                lc.last_backup_at = None;
            })
            .unwrap();
        let folder = s.list_profiles().unwrap()[0].folder_name.clone();
        s.enable_secondary_auth(
            password,
            "123456",
            human_money_core::SecondaryScope::DailyPay,
        )
        .unwrap();
        s.logout();
        let mode = s
            .login_with_secondary(&folder, "123456", false, "device-test-1".into())
            .unwrap();
        assert_eq!(mode, human_money_core::AccessMode::DailyPay);
    }

    let daily_err = mark_wallet_backup_exported_impl(Some("123456"), None, &state).unwrap_err();
    assert_eq!(daily_err.code, "error.auth.insufficientAccessMode");

    {
        let mut s = state.service.lock().unwrap();
        let lc_before = state
            .get_or_load_internal_lifecycle(&mut s, Some(password))
            .unwrap();
        assert!(lc_before.backup_dirty);
        assert_eq!(lc_before.last_backup_at, None);
    }

    mark_wallet_backup_exported_impl(Some(password), None, &state).unwrap();

    let mut s = state.service.lock().unwrap();
    let lc_after = state
        .get_or_load_internal_lifecycle(&mut s, Some(password))
        .unwrap();
    assert!(!lc_after.backup_dirty);
    assert!(
        lc_after.last_backup_at.is_some(),
        "mark_wallet_backup_exported_impl must set last_backup_at after Full elevation"
    );
    assert!(
        lc_after.last_local_backup_seal_hash.is_some(),
        "mark_wallet_backup_exported_impl must persist the exported seal hash"
    );
}

#[test]
fn plan10_export_window_race_keeps_backup_pending_when_seal_advances() {
    let base_dir = temp_test_dir("export_window_race");
    let password = "TestPassword123!";
    let mut service = setup_test_app(&base_dir.join("wallet"), "Alice", password);
    service.unlock_session(password, 600).unwrap();
    let state = crate::test_support::create_test_state(service);

    let exported = export_wallet_backup_file_with_standards_impl(
        crate::models::BackupProtectionMode::MnemonicOnly,
        None,
        Some(password),
        &state,
        HashMap::new(),
    )
    .unwrap();
    let exported_hash = exported
        .exported_seal_hash
        .clone()
        .expect("exported backup must carry exported_seal_hash");

    // Simulate a wallet mutation arriving while the OS save dialog is open
    {
        let mut s = state.service.lock().unwrap();
        state
            .mutate_ui_preferences(&mut s, Some(password), |prefs| {
                prefs.balance_view_mode = "net".to_string();
            })
            .unwrap();
    }

    // Confirming the export must record the OLD exported hash and keep backup_dirty = true
    mark_wallet_backup_exported_impl(Some(password), Some(&exported_hash), &state).unwrap();

    let mut s = state.service.lock().unwrap();
    let lc = state
        .get_or_load_internal_lifecycle(&mut s, Some(password))
        .unwrap();
    assert_eq!(
        lc.last_local_backup_seal_hash.as_deref(),
        Some(exported_hash.as_str())
    );
    assert!(
        lc.backup_dirty,
        "mutation during save dialog must leave backup dirty"
    );
    drop(s);

    let status = super::get_backup_status_impl(&state).unwrap();
    assert_eq!(status.backup_mode, "manualOnly");
    assert_eq!(status.status, "pending");
    assert!(status.has_unsaved_changes);
}

#[test]
fn plan10_cosmetic_ui_pref_preserves_clean_manual_backup_without_masking_dirty_tx() {
    let base_dir = temp_test_dir("cosmetic_ui_pref_seal");
    let password = "TestPassword123!";
    let mut service = setup_test_app(&base_dir.join("wallet"), "Alice", password);
    service.unlock_session(password, 600).unwrap();
    let state = crate::test_support::create_test_state(service);

    // 1. Start from a fresh manual export
    let exported = export_wallet_backup_file_with_standards_impl(
        crate::models::BackupProtectionMode::MnemonicOnly,
        None,
        Some(password),
        &state,
        HashMap::new(),
    )
    .unwrap();
    assert!(
        exported
            .exported_seal_hash
            .as_deref()
            .is_some_and(|h| !h.is_empty()),
        "exported_seal_hash must be non-empty"
    );
    mark_wallet_backup_exported_impl(
        Some(password),
        exported.exported_seal_hash.as_deref(),
        &state,
    )
    .unwrap();
    let clean_status = super::get_backup_status_impl(&state).unwrap();
    assert_eq!(clean_status.backup_mode, "manualOnly");
    assert_eq!(clean_status.status, "ok");
    assert!(!clean_status.has_unsaved_changes);

    // 2. Cosmetic UI preference change preserves clean manual status
    crate::services::settings_service::patch_ui_preferences_impl(
        crate::settings::UiPreferencesPatch {
            balance_view_mode: Some("net".to_string()),
            ..Default::default()
        },
        Some(password.to_string()),
        &state,
    )
    .unwrap();
    let after_cosmetic = super::get_backup_status_impl(&state).unwrap();
    assert_eq!(after_cosmetic.status, "ok");
    assert!(!after_cosmetic.has_unsaved_changes);

    // 3. Real mutation advances seal without updating last_local_backup_seal_hash -> pending
    {
        let mut s = state.service.lock().unwrap();
        state
            .mutate_ui_preferences(&mut s, Some(password), |prefs| {
                prefs.market_show_unknown = false;
            })
            .unwrap();
    }
    let after_real_change = super::get_backup_status_impl(&state).unwrap();
    assert_eq!(after_real_change.status, "pending");

    // 4. Subsequent cosmetic UI change MUST NOT mask the unsaved real change
    crate::services::settings_service::patch_ui_preferences_impl(
        crate::settings::UiPreferencesPatch {
            balance_view_mode: Some("spendable".to_string()),
            ..Default::default()
        },
        Some(password.to_string()),
        &state,
    )
    .unwrap();
    let after_second_cosmetic = super::get_backup_status_impl(&state).unwrap();
    assert_eq!(after_second_cosmetic.status, "pending");
    assert!(after_second_cosmetic.has_unsaved_changes);
}

#[test]
fn plan10_sync_wallet_backup_folder_leaves_status_ok_on_first_and_repeat_sync() {
    let base_dir = temp_test_dir("folder_sync_seal_ok");
    let backup_folder = base_dir.join("cloud_folder");
    fs::create_dir_all(&backup_folder).unwrap();
    let password = "TestPassword123!";
    let mut service = setup_test_app(&base_dir.join("wallet"), "Alice", password);
    service.unlock_session(password, 600).unwrap();
    let state = crate::test_support::create_test_state(service);

    // 1. First sync changes security_policy (backup_sync_folder + mode) -> must follow-up sync
    //    and record the post-policy seal hash so status immediately reports "ok".
    super::sync_wallet_backup_folder_with_standards_impl(
        backup_folder.to_string_lossy().to_string(),
        crate::models::BackupProtectionMode::MnemonicOnly,
        None,
        Some(password),
        false,
        &state,
        HashMap::new(),
    )
    .unwrap();
    let after_first = super::get_backup_status_impl(&state).unwrap();
    assert_eq!(after_first.backup_mode, "localFolder");
    assert_eq!(after_first.status, "ok");
    assert!(!after_first.has_unsaved_changes);
    assert!(!after_first.backup_dirty);

    // 2. Repeat sync with unchanged policy must stay "ok" without unnecessary policy bump.
    super::sync_wallet_backup_folder_with_standards_impl(
        backup_folder.to_string_lossy().to_string(),
        crate::models::BackupProtectionMode::MnemonicOnly,
        None,
        Some(password),
        false,
        &state,
        HashMap::new(),
    )
    .unwrap();
    let after_repeat = super::get_backup_status_impl(&state).unwrap();
    assert_eq!(after_repeat.backup_mode, "localFolder");
    assert_eq!(after_repeat.status, "ok");
    assert!(!after_repeat.has_unsaved_changes);
    assert!(!after_repeat.backup_dirty);
}

#[tokio::test]
async fn restore_n0_voucher_locks_pending_reconciliation_and_confirm_command_unlocks_active() {
    use human_money_core::models::profile::PublicProfile;
    use human_money_core::models::voucher::{NewVoucherData, ValueDefinition};
    use human_money_core::wallet::instance::VoucherStatus;

    let base_dir = temp_test_dir("restore_confirm_n0_unspent");
    let password = "TestPassword123!";
    let std_toml = human_money_core::test_utils::REGULAR_TEST_STANDARD_TOML.clone();

    let mut svc = setup_test_app(&base_dir.join("src"), "Alice N0", password);
    let uid = svc.with_wallet(|w| w.get_user_id().to_string()).unwrap();
    let voucher = svc
        .create_new_voucher(
            &std_toml,
            NewVoucherData {
                creator_profile: PublicProfile {
                    id: Some(uid.clone()),
                    ..Default::default()
                },
                nominal_value: ValueDefinition {
                    amount: "25".into(),
                    ..Default::default()
                },
                layer2_anchor: None,
                ..Default::default()
            },
            Some(password),
        )
        .unwrap();
    let local_id = human_money_core::Wallet::calculate_local_instance_id(&voucher, &uid).unwrap();

    let (_outcome, restored_state) =
        export_and_finalize_restore_for_test(&base_dir, "restored", &mut svc, password).await;

    let status_before = restored_state
        .lock_service()
        .unwrap()
        .with_wallet(|w| w.get_voucher_instance(&local_id).unwrap().status.clone())
        .unwrap();
    assert_eq!(
        status_before,
        VoucherStatus::PendingReconciliation {
            has_l2_anchor: false,
            restore_status: human_money_core::wallet::instance::PendingRestoreStatus::Active,
        }
    );

    let next_status = {
        let mut s = restored_state.lock_service().unwrap();
        s.confirm_restored_voucher_unspent(&local_id, Some(password))
            .unwrap()
    };
    assert_eq!(next_status, VoucherStatus::Active);

    let status_after = restored_state
        .lock_service()
        .unwrap()
        .with_wallet(|w| w.get_voucher_instance(&local_id).unwrap().status.clone())
        .unwrap();
    assert_eq!(status_after, VoucherStatus::Active);
}

#[tokio::test]
async fn ws6_reconcile_restored_wallet_l2_requires_full_access_and_rejects_dailypay() {
    let dir = temp_test_dir("ws6_reconcile_full_gate");
    let master_pw = "MasterSecret99!";
    let pin = "654321";
    let (mut svc, _) = human_money_core::test_utils::setup_service_with_profile(
        &dir,
        &human_money_core::test_utils::ACTORS.alice,
        "Alice",
        master_pw,
    );
    svc.unlock_session(master_pw, 600).unwrap();
    let folder = svc.list_profiles().unwrap()[0].folder_name.clone();
    svc.enable_secondary_auth(master_pw, pin, human_money_core::SecondaryScope::DailyPay)
        .unwrap();
    svc.logout();
    let mode = svc
        .login_with_secondary(&folder, pin, false, "test-id".into())
        .unwrap();
    assert_eq!(mode, human_money_core::AccessMode::DailyPay);

    let state = crate::test_support::create_test_state(svc);
    let err = super::reconcile_restored_wallet_l2_impl(None, &state)
        .await
        .expect_err("DailyPay PIN session without master password must be rejected");
    assert_eq!(err.code, "error.auth.insufficientAccessMode");

    let ok_res = super::reconcile_restored_wallet_l2_impl(Some(master_pw.to_string()), &state)
        .await
        .expect("explicit master password must authorize reconcile_restored_wallet_l2");
    assert!(!ok_res.pending_restore_l2_reconciliation);
}

#[tokio::test]
async fn test_10c_fork_alert_locks_expired_and_incomplete_and_reconcile_tracks_expired_offline() {
    let dir_guard = temp_test_dir("10c_fork_expired");
    let pw = "Pw10cFork!";
    let (mut svc, _) = human_money_core::test_utils::setup_service_with_profile(
        &dir_guard.0,
        &human_money_core::test_utils::ACTORS.alice,
        "Alice10cApp",
        pw,
    );
    let uid = svc.with_wallet(|w| w.get_user_id().to_string()).unwrap();

    // Seed an offline (N=0) Expired voucher AND an offline Incomplete voucher + stale_local_backup alert.
    svc.create_new_voucher(
        &human_money_core::test_utils::REGULAR_TEST_STANDARD_TOML,
        human_money_core::models::voucher::NewVoucherData {
            creator_profile: human_money_core::models::profile::PublicProfile {
                id: Some(uid.clone()),
                ..Default::default()
            },
            nominal_value: human_money_core::models::voucher::ValueDefinition {
                amount: "20.00".into(),
                ..Default::default()
            },
            validity_duration: Some("P1Y".into()),
            ..Default::default()
        },
        Some(pw),
    )
    .unwrap();
    svc.create_new_voucher(
        &human_money_core::test_utils::REGULAR_TEST_STANDARD_TOML,
        human_money_core::models::voucher::NewVoucherData {
            creator_profile: human_money_core::models::profile::PublicProfile {
                id: Some(uid),
                ..Default::default()
            },
            nominal_value: human_money_core::models::voucher::ValueDefinition {
                amount: "30.00".into(),
                ..Default::default()
            },
            validity_duration: Some("P1Y".into()),
            ..Default::default()
        },
        Some(pw),
    )
    .unwrap();
    {
        let (w, _) = svc.get_unlocked_mut_for_test();
        let mut iter = w.voucher_store.vouchers.values_mut();
        iter.next().unwrap().status = human_money_core::VoucherStatus::Expired;
        iter.next().unwrap().status = human_money_core::VoucherStatus::Incomplete {
            reasons: vec![
                human_money_core::wallet::instance::ValidationFailureReason::RequiredSignatureMissing {
                    role_description: "guarantor".into(),
                },
            ],
        };
    }
    svc.flush_wallet_and_seal_for_test(Some(pw)).unwrap();
    let state = crate::test_support::create_test_state(svc);
    {
        let mut s = state.lock_service().unwrap();
        state
            .mutate_internal_lifecycle(&mut s, Some(pw), |lc| {
                lc.pending_restore_l2_reconciliation = true;
                lc.wallet_sync_alert = Some(crate::settings::WalletSyncAlert {
                    kind: "stale_local_backup".to_string(),
                    mirror_write_url: "https://sync.example.org/sync.php".to_string(),
                    remote_epoch: Some(1),
                    remote_tx_nonce: Some(2),
                    local_epoch: 1,
                    local_tx_nonce: 1,
                    detected_at: "2026-11-21T00:00:00Z".to_string(),
                    has_signed_ack_proof: false,
                });
            })
            .unwrap();
    }

    let res = super::reconcile_restored_wallet_l2_impl(Some(pw.to_string()), &state)
        .await
        .unwrap();
    assert!(
        res.pending_restore_l2_reconciliation,
        "#10c: stale_local_backup + offline Expired/Incomplete vouchers must keep pending_restore_l2_reconciliation locked"
    );
}

async fn spawn_static_404_http_server() -> (u16, tokio::task::JoinHandle<()>) {
    use tokio::io::AsyncWriteExt;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let handle = tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let mut buf = [0u8; 1024];
                let _ = tokio::io::AsyncReadExt::read(&mut socket, &mut buf).await;
                let _ = socket
                    .write_all(
                        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    )
                    .await;
            });
        }
    });
    (port, handle)
}

struct MockUnreachableSetup {
    _dir: TempDirGuard,
    state: crate::state::AppState,
    lid: String,
}

async fn setup_unreachable_anchored_wallet(
    name: &str,
    pw: &str,
    set_fork_lock: bool,
    initial_pending_reconcile: bool,
) -> MockUnreachableSetup {
    use ed25519_dalek::{Signer, SigningKey};
    use human_money_core::humoco_proto::{encode_quarter, AnchorManifest, GenesisTicket};
    use human_money_core::models::profile::PublicProfile;
    use human_money_core::models::voucher::{NewVoucherData, ValueDefinition};
    use human_money_core::services::l2_gateway;

    let dir_guard = temp_test_dir(name);
    let dead_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let p_dead = dead_listener.local_addr().unwrap().port();
    drop(dead_listener);

    let (mut svc, _) = human_money_core::test_utils::setup_service_with_profile(
        &dir_guard.0,
        &human_money_core::test_utils::ACTORS.alice,
        "AliceN1Unreach",
        pw,
    );
    let uid = svc.with_wallet(|w| w.get_user_id().to_string()).unwrap();
    let anchor_nonce = [88u8; 32];
    let creator_mig_pub = svc
        .with_wallet_and_identity(|_, id| {
            l2_gateway::derive_anchor_root_signing_key(id, &anchor_nonce)
                .map(|k| k.verifying_key().to_bytes())
        })
        .unwrap()
        .unwrap();
    let retain_q = encode_quarter(2035, 4).unwrap();
    let sk0 = SigningKey::from_bytes(&[81u8; 32]);
    let lp0 = sk0.verifying_key().to_bytes();
    let se0 = crate::sync_client::signed_server_entry_for_test(
        format!("http://127.0.0.1:{p_dead}/sync.php"),
        format!("http://127.0.0.1:{p_dead}/d"),
        &sk0,
        lp0,
    );
    let manifest = AnchorManifest {
        server: se0.clone(),
        creator_root_pub: creator_mig_pub,
        issued_at_ms: 1_760_000_000_000,
        retain_until_quarter: retain_q,
    };
    let anchor_id = manifest.anchor_id().unwrap();
    let tickets: Vec<GenesisTicket> = [(&sk0, lp0)]
        .into_iter()
        .map(|(sk, lp)| {
            let mut t = GenesisTicket {
                anchor_id,
                retain_until_quarter: retain_q,
                issued_at: 1_760_000_000,
                lock_pub: lp,
                sig: [0u8; 64],
                bound_root_slot: None,
            };
            t.sig = sk.sign(&t.digest()).to_bytes();
            t
        })
        .collect();
    svc.register_l2_anchor_template_with_nonce(
        manifest.clone(),
        tickets,
        Some(&anchor_nonce),
        Some(pw),
    )
    .unwrap();
    svc.update_l2_anchor_manifest(manifest, Some(pw)).unwrap();
    svc.create_new_voucher(
        &human_money_core::test_utils::REGULAR_TEST_STANDARD_TOML,
        NewVoucherData {
            creator_profile: PublicProfile {
                id: Some(uid),
                ..Default::default()
            },
            nominal_value: ValueDefinition {
                amount: "25.00".into(),
                ..Default::default()
            },
            layer2_anchor: Some(anchor_id),
            ..Default::default()
        },
        Some(pw),
    )
    .unwrap();
    let lid = svc
        .with_wallet(|w| w.voucher_store.vouchers.keys().next().unwrap().clone())
        .unwrap();
    if initial_pending_reconcile {
        let (w, _) = svc.get_unlocked_mut_for_test();
        w.voucher_store.vouchers.get_mut(&lid).unwrap().status =
            human_money_core::VoucherStatus::PendingReconciliation {
                has_l2_anchor: true,
                restore_status: human_money_core::wallet::instance::PendingRestoreStatus::Active,
            };
        svc.flush_wallet_and_seal_for_test(Some(pw)).unwrap();
    }
    if set_fork_lock {
        svc.persist_seal_lock_reason(
            human_money_core::models::seal::SealLockReason::ForkDetected,
            Some(pw),
        )
        .unwrap();
    }
    let state = crate::test_support::create_test_state(svc);
    {
        let mut s = state.lock_service().unwrap();
        let make_probe = |se: &human_money_core::humoco_proto::ServerEntry| {
            let lock_pub = hex::encode(se.lock_pub);
            let admin_pub = hex::encode(se.admin_pub);
            crate::sync_client::FrontendLockServerProbeResult {
                write_url: se.write_url.clone(),
                read_url: se.read_url.clone(),
                drop_pub: admin_pub.clone(),
                admin_pub: admin_pub.clone(),
                lock_pub: lock_pub.clone(),
                delegation_valid: true,
                waf_probe_passed: true,
                selftest_passed: true,
                key_leak_safe: true,
                passed: true,
                latency_ms: 1,
                max_retention_quarter: retain_q,
                pow_base_bits: 0,
                allow_pow_tickets: false,
                ticket_pow_bits: 0,
                inode_warning: false,
                used_inodes: 0,
                max_inodes: 1000,
                max_entries_per_bucket: None,
                max_entries_per_bound_bucket: None,
                probed_at_secs: 1_760_000_000,
                last_passed_at_secs: 1_760_000_000,
                delegation: Some(crate::sync_client::SyncLockDelegationDto {
                    admin_pub,
                    lock_pub,
                    write_url: se.write_url.clone(),
                    read_url: se.read_url.clone(),
                    issued_at: se.locator_issued_at,
                    sig: hex::encode(se.locator_sig),
                }),
                sunset_at: None,
                error: None,
            }
        };
        state
            .mutate_internal_lifecycle(&mut s, Some(pw), |lc| {
                lc.pending_restore_l2_reconciliation = true;
                lc.l2_probe_cache
                    .insert(hex::encode(se0.lock_pub), make_probe(&se0));
                if set_fork_lock {
                    lc.wallet_sync_alert = Some(crate::settings::WalletSyncAlert {
                        kind: "fork_detected".to_string(),
                        mirror_write_url: "https://sync.example.org/sync.php".to_string(),
                        remote_epoch: Some(1),
                        remote_tx_nonce: Some(2),
                        local_epoch: 1,
                        local_tx_nonce: 1,
                        detected_at: "2026-11-21T00:00:00Z".to_string(),
                        has_signed_ack_proof: false,
                    });
                }
            })
            .unwrap();
    }
    MockUnreachableSetup {
        _dir: dir_guard,
        state,
        lid,
    }
}

#[tokio::test]
async fn test_10c_cleared_fork_inconclusive_404_keeps_restore_lock_and_returns_partial() {
    let pw = "Pw10cPartial!";
    let setup =
        setup_unreachable_anchored_wallet("10c_cleared_fork_partial", pw, true, false).await;

    let res = super::reconcile_restored_wallet_l2_impl(Some(pw.to_string()), &setup.state)
        .await
        .unwrap();
    assert!(
        res.pending_restore_l2_reconciliation,
        "unreachable N=1 protection server after ForkDetected clear is Inconclusive and MUST keep pending_restore_l2_reconciliation=true"
    );
    assert_eq!(res.l2_reconciliation_status, "offline");

    let s = setup.state.lock_service().unwrap();
    let v_status = s
        .with_wallet(|w| w.voucher_store.vouchers[&setup.lid].status.clone())
        .unwrap();
    assert!(
        matches!(v_status, human_money_core::VoucherStatus::Active),
        "voucher status stays Active under global ForkDetected/restore spend lock when N=1 server is offline, got {v_status:?}"
    );
    assert!(
        matches!(
            s.get_seal_lock_reason(Some(pw)),
            Ok(Some(
                human_money_core::models::seal::SealLockReason::ForkDetected
            ))
        ),
        "ForkDetected seal lock must remain intact while N=1 protection server is unreachable"
    );
}

#[tokio::test]
async fn test_10c_reconcile_if_pending_refuses_clear_when_anchored_pending_remains() {
    let pw = "Pw10cIfPending!";
    let setup = setup_unreachable_anchored_wallet("10c_if_pending_partial", pw, false, true).await;
    let session = {
        let s = setup.state.lock_service().unwrap();
        setup.state.session_token_for_service(&s).unwrap()
    };

    let cleared = crate::services::l2_anchor_service::reconcile_restored_wallet_if_pending(
        &setup.state,
        &session,
        Some(pw),
    )
    .await
    .unwrap();
    assert!(
        !cleared,
        "reconcile_restored_wallet_if_pending must return false while PendingReconciliation {{ has_l2_anchor: true }} remains"
    );
    {
        let s = setup.state.lock_service().unwrap();
        assert!(
            crate::services::l2_anchor_service::has_pending_anchored_reconciliation_vouchers(&s),
            "helper must report true while PendingReconciliation {{ has_l2_anchor: true }} exists"
        );
    }
    let lc = setup
        .state
        .get_or_load_internal_lifecycle_locked(Some(pw))
        .unwrap();
    assert!(
        lc.pending_restore_l2_reconciliation,
        "global restore spend lock must remain true while anchored PendingReconciliation voucher remains"
    );
}

#[test]
fn sync_backup_folder_force_full_rejects_newer_manifest_and_mode_switch() {
    let base_dir = temp_test_dir("folder_rollback_guard");
    let wallet_dir = base_dir.join("wallet");
    let old_wallet_dir = base_dir.join("wallet_old");
    let sync_dir = base_dir.join("sync_folder");
    let password = "TestPassword123!";
    let mut service = setup_test_app(&wallet_dir, "Rollback Guard", password);

    let profiles = service.list_profiles().unwrap();
    let folder = profiles[0].folder_name.clone();

    // Recursive copy of wallet_dir while at initial tx_nonce
    fn copy_dir_all(src: &Path, dst: &Path) {
        fs::create_dir_all(dst).unwrap();
        for entry in fs::read_dir(src).unwrap() {
            let entry = entry.unwrap();
            let dst_p = dst.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                copy_dir_all(&entry.path(), &dst_p);
            } else {
                fs::copy(entry.path(), dst_p).unwrap();
            }
        }
    }
    copy_dir_all(&wallet_dir, &old_wallet_dir);

    // Advance main service state (tx_nonce increases) and sync newer manifest to folder
    let ft_toml = human_money_core::test_utils::REGULAR_TEST_STANDARD_TOML.clone();
    let uid = service
        .with_wallet(|w| w.get_user_id().to_string())
        .unwrap();
    service
        .create_new_voucher(
            &ft_toml,
            human_money_core::NewVoucherData {
                nominal_value: human_money_core::ValueDefinition {
                    amount: "10.00".into(),
                    ..Default::default()
                },
                creator_profile: human_money_core::models::profile::PublicProfile {
                    id: Some(uid),
                    ..Default::default()
                },
                non_redeemable_test_voucher: true,
                ..Default::default()
            },
            Some(password),
        )
        .unwrap();
    sync_backup_folder_impl(
        &sync_dir,
        "mnemonic",
        BackupProtection::MnemonicOnly,
        Some(password),
        false,
        &mut service,
        HashMap::new(),
    )
    .unwrap();
    let newer_manifest_bytes = fs::read(sync_dir.join("manifest.enc")).unwrap();

    // Open stale copy at older tx_nonce and attempt force_full overwrite -> must reject fail-closed
    let mut old_service = AppService::new(&old_wallet_dir).unwrap();
    old_service
        .login(&folder, password, false, "device-test-1".to_string())
        .unwrap();
    let err = sync_backup_folder_impl(
        &sync_dir,
        "mnemonic",
        BackupProtection::MnemonicOnly,
        Some(password),
        true,
        &mut old_service,
        HashMap::new(),
    )
    .unwrap_err();
    assert!(
        err.message.to_lowercase().contains("newer")
            || err.message.to_lowercase().contains("rollback")
            || err.message.to_lowercase().contains("fork")
            || err.message.to_lowercase().contains("outdated"),
        "#13b: force_full folder sync must fail closed against newer remote manifest, got: {err:?}"
    );
    assert_eq!(
        fs::read(sync_dir.join("manifest.enc")).unwrap(),
        newer_manifest_bytes,
        "#13b: rejected force_full must not overwrite newer manifest.enc"
    );
}

#[test]
fn find_local_profile_collision_detects_when_multiple_integrity_siblings_exist() {
    let base_dir = temp_test_dir("multi_sibling_collision");
    let sync_dir = base_dir.join("sync_src");
    let password = "TestPassword123!";
    let mut service = setup_test_app(&base_dir, "Sibling A", password);
    let user_id = service
        .with_wallet(|w| w.get_user_id().to_string())
        .unwrap();
    sync_backup_folder_impl(
        &sync_dir,
        "mnemonic",
        BackupProtection::MnemonicOnly,
        Some(password),
        false,
        &mut service,
        HashMap::new(),
    )
    .unwrap();
    drop(service);

    // Restore a second local sibling into the SAME base_dir so 2 profiles hold valid integrity records for `user_id`
    let mut restore_svc = AppService::new(&base_dir).unwrap();
    let creds = BackupRestoreCredentials::Mnemonic {
        phrase: PHRASE,
        passphrase: None,
        language: human_money_core::MnemonicLanguage::English,
    };
    restore_backup_impl(
        &sync_dir,
        creds,
        password,
        "device-test-2".to_string(),
        &mut restore_svc,
    )
    .unwrap();
    drop(restore_svc);

    let svc = AppService::new(&base_dir).unwrap();
    let collision =
        find_local_profile_collision_impl(&base_dir, &svc, &user_id, None, &HashMap::new());
    assert_eq!(
        collision.as_ref().map(|c| c.user_id.as_str()),
        Some(user_id.as_str()),
        "#13b: multiple local profiles sharing integrity-verified user_id must still report collision"
    );
}

#[test]
fn test_e3_portable_and_folder_backup_blocked_when_seal_locked() {
    use human_money_core::models::seal::SealLockReason;

    let dir = temp_test_dir("e3_backup_lock");
    let pw = "PwE3BackupLock!";
    let init_wallet = |subdir: &str| {
        let wallet_dir = dir.join(subdir);
        let mut svc = AppService::new(&wallet_dir).unwrap();
        svc.create_profile(
            "AliceE3",
            PHRASE,
            None,
            pw,
            human_money_core::MnemonicLanguage::English,
            format!("dev-e3-app-{subdir}"),
            true,
            human_money_core::ProfileCreationOrigin::Fresh,
        )
        .unwrap();
        svc.unlock_session(pw, 60).unwrap();
        svc
    };

    // Positive baseline: unlocked wallet exports both portable container & folder sync cleanly.
    let mut ok_svc = init_wallet("wallet_ok");
    crate::services::backup_service::local_io::build_portable_backup_container_impl(
        BackupProtection::MnemonicOnly,
        Some(pw),
        &mut ok_svc,
        HashMap::new(),
    )
    .expect("unlocked portable backup baseline must succeed");
    let ok_sync_dir = dir.join("sync_ok");
    crate::services::backup_service::local_io::sync_backup_folder_impl(
        &ok_sync_dir,
        "mnemonic",
        BackupProtection::MnemonicOnly,
        Some(pw),
        false,
        &mut ok_svc,
        HashMap::new(),
    )
    .expect("unlocked folder sync baseline must succeed");
    assert!(ok_sync_dir.join("manifest.enc").exists());

    let reasons = [
        (
            SealLockReason::ForkDetected,
            "error.security.walletLockedDueToFork",
            None,
        ),
        (
            SealLockReason::SupersededByHandover {
                target_epoch: 4,
                is_seed_recovery: false,
                detected_at: Utc::now().to_rfc3339(),
            },
            "error.security.supersededByHandover",
            Some("4"),
        ),
        (
            SealLockReason::ConcurrentCloneDetected {
                detected_at: Utc::now().to_rfc3339(),
            },
            "error.security.concurrentCloneDetected",
            None,
        ),
    ];

    for (idx, (reason, expected_code, expected_target_epoch)) in reasons.into_iter().enumerate() {
        let mut svc = init_wallet(&format!("wallet_locked_{idx}"));
        svc.persist_seal_lock_reason(reason, Some(pw)).unwrap();
        let port_err =
            crate::services::backup_service::local_io::build_portable_backup_container_impl(
                BackupProtection::MnemonicOnly,
                Some(pw),
                &mut svc,
                HashMap::new(),
            )
            .expect_err("locked wallet must block portable backup export");
        assert_eq!(port_err.code, expected_code);
        assert_eq!(
            port_err.details.get("targetEpoch").map(String::as_str),
            expected_target_epoch
        );

        let locked_sync_dir = dir.join(format!("sync_locked_{idx}"));
        let sync_err = crate::services::backup_service::local_io::sync_backup_folder_impl(
            &locked_sync_dir,
            "mnemonic",
            BackupProtection::MnemonicOnly,
            Some(pw),
            false,
            &mut svc,
            HashMap::new(),
        )
        .expect_err("locked wallet must block folder backup sync");
        assert_eq!(sync_err.code, expected_code);
        assert!(!locked_sync_dir.join("manifest.enc").exists());
        assert!(!locked_sync_dir.join("blobs").exists());
    }
}

struct PostGcSetup {
    _dir: TempDirGuard,
    tasks: Vec<tokio::task::JoinHandle<()>>,
    state: crate::state::AppState,
    lid_gc: String,
    lid_fresh: String,
}

impl Drop for PostGcSetup {
    fn drop(&mut self) {
        for t in &self.tasks {
            t.abort();
        }
    }
}

async fn setup_post_gc_and_fresh_anchored_wallet(pw: &str) -> PostGcSetup {
    use ed25519_dalek::{Signer, SigningKey};
    use human_money_core::humoco_proto::{encode_quarter, AnchorManifest, GenesisTicket};
    use human_money_core::models::profile::PublicProfile;
    use human_money_core::models::voucher::{NewVoucherData, ValueDefinition};
    use human_money_core::services::l2_gateway;

    let dir = temp_test_dir("e4_post_gc");
    let (p0, h0) = spawn_static_404_http_server().await;
    let (p1, h1) = spawn_static_404_http_server().await;
    let (p2, h2) = spawn_static_404_http_server().await;

    let (mut svc, _) = human_money_core::test_utils::setup_service_with_profile(
        &dir.0,
        &human_money_core::test_utils::ACTORS.alice,
        "AlicePostGc",
        pw,
    );
    let uid = svc.with_wallet(|w| w.get_user_id().to_string()).unwrap();

    let mut register_anchor = |seed: u8,
                               nonce: &[u8],
                               retain_q: u16|
     -> (
        [u8; 32],
        Vec<human_money_core::humoco_proto::ServerEntry>,
        u16,
    ) {
        let cmig = svc
            .with_wallet_and_identity(|_, id| {
                l2_gateway::derive_anchor_root_signing_key(id, nonce)
                    .map(|k| k.verifying_key().to_bytes())
            })
            .unwrap()
            .unwrap();
        let sk = SigningKey::from_bytes(&[seed; 32]);
        let _ = (p1, p2);
        let server = crate::sync_client::signed_server_entry_for_test(
            format!("http://127.0.0.1:{p0}/sync.php"),
            format!("http://127.0.0.1:{p0}/d"),
            &sk,
            sk.verifying_key().to_bytes(),
        );
        let manifest = AnchorManifest {
            server: server.clone(),
            creator_root_pub: cmig,
            issued_at_ms: 1_580_000_000_000,
            retain_until_quarter: retain_q,
        };
        let aid = manifest.anchor_id().unwrap();
        let mut ticket = GenesisTicket {
            anchor_id: aid,
            retain_until_quarter: retain_q,
            issued_at: 1_580_000_000,
            lock_pub: sk.verifying_key().to_bytes(),
            sig: [0u8; 64],
            bound_root_slot: None,
        };
        ticket.sig = sk.sign(&ticket.digest()).to_bytes();
        svc.register_l2_anchor_template_with_nonce(
            manifest.clone(),
            vec![ticket],
            Some(nonce),
            Some(pw),
        )
        .unwrap();
        svc.update_l2_anchor_manifest(manifest, Some(pw)).unwrap();
        (aid, vec![server], retain_q)
    };

    let (aid_gc, servers_gc, retain_q_gc) =
        register_anchor(11, b"gc-nonce", encode_quarter(2022, 1).unwrap());
    let (aid_fresh, servers_fresh, retain_q_fresh) =
        register_anchor(21, b"fresh-nonce", encode_quarter(2035, 4).unwrap());

    let v_gc = {
        struct MockTimeGuard;
        impl Drop for MockTimeGuard {
            fn drop(&mut self) {
                human_money_core::services::utils::set_mock_time(None);
            }
        }
        let _mock_time = MockTimeGuard;
        human_money_core::services::utils::set_mock_time(Some(
            "2020-02-01T00:00:00.000000Z".to_string(),
        ));
        svc.create_new_voucher(
            &human_money_core::test_utils::REGULAR_TEST_STANDARD_TOML,
            NewVoucherData {
                creator_profile: PublicProfile {
                    id: Some(uid.clone()),
                    ..Default::default()
                },
                nominal_value: ValueDefinition {
                    amount: "10.00".into(),
                    ..Default::default()
                },
                layer2_anchor: Some(aid_gc),
                ..Default::default()
            },
            Some(pw),
        )
        .unwrap()
    };
    let folder_name = svc.active_profile_folder_name().unwrap();
    svc.logout();
    svc.login(&folder_name, pw, false, "test-id".into())
        .unwrap();
    svc.unlock_session(pw, 600).unwrap();
    let v_fresh = svc
        .create_new_voucher(
            &human_money_core::test_utils::REGULAR_TEST_STANDARD_TOML,
            NewVoucherData {
                creator_profile: PublicProfile {
                    id: Some(uid),
                    ..Default::default()
                },
                nominal_value: ValueDefinition {
                    amount: "20.00".into(),
                    ..Default::default()
                },
                layer2_anchor: Some(aid_fresh),
                ..Default::default()
            },
            Some(pw),
        )
        .unwrap();

    let (lid_gc, lid_fresh) = {
        let (w, _) = svc.get_unlocked_mut_for_test();
        let lid_gc = w
            .voucher_store
            .vouchers
            .iter()
            .find(|(_, i)| i.voucher.voucher_id == v_gc.voucher_id)
            .map(|(k, _)| k.clone())
            .unwrap();
        let lid_fresh = w
            .voucher_store
            .vouchers
            .iter()
            .find(|(_, i)| i.voucher.voucher_id == v_fresh.voucher_id)
            .map(|(k, _)| k.clone())
            .unwrap();
        w.voucher_store.vouchers.get_mut(&lid_gc).unwrap().status =
            human_money_core::VoucherStatus::PendingReconciliation {
                has_l2_anchor: true,
                restore_status: human_money_core::wallet::instance::PendingRestoreStatus::Expired,
            };
        w.voucher_store.vouchers.get_mut(&lid_fresh).unwrap().status =
            human_money_core::VoucherStatus::PendingReconciliation {
                has_l2_anchor: true,
                restore_status: human_money_core::wallet::instance::PendingRestoreStatus::Active,
            };
        svc.flush_wallet_and_seal_for_test(Some(pw)).unwrap();
        (lid_gc, lid_fresh)
    };

    let state = crate::test_support::create_test_state(svc);
    {
        let mut s = state.lock_service().unwrap();
        let make_probe = |se: &human_money_core::humoco_proto::ServerEntry, retain_q: u16| {
            let lock_pub = hex::encode(se.lock_pub);
            let admin_pub = hex::encode(se.admin_pub);
            crate::sync_client::FrontendLockServerProbeResult {
                write_url: se.write_url.clone(),
                read_url: se.read_url.clone(),
                drop_pub: admin_pub.clone(),
                admin_pub: admin_pub.clone(),
                lock_pub: lock_pub.clone(),
                delegation_valid: true,
                waf_probe_passed: true,
                selftest_passed: true,
                key_leak_safe: true,
                passed: true,
                latency_ms: 1,
                max_retention_quarter: retain_q,
                pow_base_bits: 0,
                allow_pow_tickets: false,
                ticket_pow_bits: 0,
                inode_warning: false,
                used_inodes: 0,
                max_inodes: 1000,
                max_entries_per_bucket: None,
                max_entries_per_bound_bucket: None,
                probed_at_secs: 1_760_000_000,
                last_passed_at_secs: 1_760_000_000,
                delegation: Some(crate::sync_client::SyncLockDelegationDto {
                    admin_pub,
                    lock_pub,
                    write_url: se.write_url.clone(),
                    read_url: se.read_url.clone(),
                    issued_at: se.locator_issued_at,
                    sig: hex::encode(se.locator_sig),
                }),
                sunset_at: None,
                error: None,
            }
        };
        state
            .mutate_internal_lifecycle(&mut s, Some(pw), |lc| {
                lc.pending_restore_l2_reconciliation = true;
                for se in &servers_gc {
                    lc.l2_probe_cache
                        .insert(hex::encode(se.lock_pub), make_probe(se, retain_q_gc));
                }
                for se in &servers_fresh {
                    lc.l2_probe_cache
                        .insert(hex::encode(se.lock_pub), make_probe(se, retain_q_fresh));
                }
            })
            .unwrap();
    }

    PostGcSetup {
        _dir: dir,
        tasks: vec![h0, h1, h2],
        state,
        lid_gc,
        lid_fresh,
    }
}

#[tokio::test]
async fn restore_post_gc_anchored_voucher_stays_pending_reconciliation_then_unlocks_wallet_on_manual_confirm(
) {
    let pw = "PwE4PostGc!";

    // Ordering 1: reconcile first (post-GC stays PendingReconciliation, fresh becomes Active), then confirm post-GC -> unlocks wallet.
    let setup1 = setup_post_gc_and_fresh_anchored_wallet(pw).await;
    let res = crate::services::backup_service::restore::reconcile_restored_wallet_l2_impl(
        Some(pw.to_string()),
        &setup1.state,
    )
    .await
    .unwrap();
    assert_eq!(res.l2_reconciliation_status, "partial");
    assert!(res.pending_restore_l2_reconciliation);

    {
        let s = setup1.state.lock_service().unwrap();
        s.with_wallet(|w| {
            assert!(matches!(
                w.voucher_store.vouchers[&setup1.lid_fresh].status,
                human_money_core::VoucherStatus::Active
            ));
            assert!(matches!(
                w.voucher_store.vouchers[&setup1.lid_gc].status,
                human_money_core::VoucherStatus::PendingReconciliation {
                    has_l2_anchor: true,
                    ..
                }
            ));
        })
        .unwrap();
    }
    let next_status = crate::commands::vouchers::confirm_restored_voucher_unspent_impl(
        &setup1.lid_gc,
        Some(pw),
        &setup1.state,
    )
    .unwrap();
    assert_eq!(next_status, "expired");
    let lc1 = setup1
        .state
        .get_or_load_internal_lifecycle_locked(Some(pw))
        .unwrap();
    assert!(
        !lc1.pending_restore_l2_reconciliation,
        "manual confirm of sole remaining post-GC voucher MUST clear pending_restore_l2_reconciliation"
    );

    // Ordering 2: confirm post-GC first (lock stays true because fresh pending remains), then reconcile_if_pending clears cleanly without deadlocking on confirmed Expired voucher.
    let setup2 = setup_post_gc_and_fresh_anchored_wallet(pw).await;
    crate::commands::vouchers::confirm_restored_voucher_unspent_impl(
        &setup2.lid_gc,
        Some(pw),
        &setup2.state,
    )
    .unwrap();
    let lc2_mid = setup2
        .state
        .get_or_load_internal_lifecycle_locked(Some(pw))
        .unwrap();
    assert!(
        lc2_mid.pending_restore_l2_reconciliation,
        "spend lock must stay true while fresh anchored PendingReconciliation remains"
    );
    let session2 = {
        let s = setup2.state.lock_service().unwrap();
        setup2.state.session_token_for_service(&s).unwrap()
    };
    let cleared = crate::services::l2_anchor_service::reconcile_restored_wallet_if_pending(
        &setup2.state,
        &session2,
        Some(pw),
    )
    .await
    .unwrap();
    assert!(
        cleared,
        "reconcile_if_pending must clear lock once fresh pending resolves"
    );
    let lc2_end = setup2
        .state
        .get_or_load_internal_lifecycle_locked(Some(pw))
        .unwrap();
    assert!(!lc2_end.pending_restore_l2_reconciliation);
}

#[test]
fn k3_reset_local_password_via_backup_enforces_device_mismatch_and_integrity_gate() {
    let base_dir = temp_test_dir("k3_bkp_pw_reset_gates");
    let wallet_dir = base_dir.join("wallet");
    let tmp_restore_dir = base_dir.join("tmp_restore");
    let old_pass = "OldPassGates123!";
    let new_pass = "NewPassGates456!";
    let bkp_pass = "BkpPassGates789!";

    let mut service = AppService::new(&wallet_dir).unwrap();
    service
        .create_profile(
            "Alice",
            PHRASE,
            None,
            old_pass,
            human_money_core::MnemonicLanguage::English,
            "device-bound-k3".into(),
            false,
            human_money_core::ProfileCreationOrigin::Fresh,
        )
        .unwrap();
    let folder = service.list_profiles().unwrap()[0].folder_name.clone();
    let bkp_file = base_dir.join("alice.hmcbackup");
    export_backup_file_for_test(
        &bkp_file,
        BackupProtection::CustomBackupPassword(bkp_pass),
        Some(old_pass),
        &mut service,
        HashMap::new(),
    )
    .unwrap();
    service.logout();

    let state = crate::test_support::create_test_state(service);

    // 1. Device mismatch MUST fail closed before modifying password or seal
    let mismatch_err = super::reset_local_password_via_backup_impl(
        &folder,
        &bkp_file,
        "password",
        Some(bkp_pass),
        None,
        None,
        None,
        new_pass,
        "device-other-intruder".to_string(),
        &wallet_dir,
        &tmp_restore_dir,
        &state,
        None,
    )
    .expect_err("device mismatch must block local backup password reset");
    assert_eq!(mismatch_err.code, "error.auth.deviceMismatch");
    assert!(!state.lock_service().unwrap().is_wallet_unlocked());

    // 2. Missing/tampered local storage integrity on same device MUST fail closed (never silently re-signed)
    let integrity_path = wallet_dir.join(&folder).join("storage_integrity.json");
    std::fs::remove_file(&integrity_path).unwrap();
    let integrity_err = super::reset_local_password_via_backup_impl(
        &folder,
        &bkp_file,
        "password",
        Some(bkp_pass),
        None,
        None,
        None,
        new_pass,
        "device-bound-k3".to_string(),
        &wallet_dir,
        &tmp_restore_dir,
        &state,
        None,
    )
    .expect_err("missing/tampered storage integrity must fail closed");
    assert_eq!(integrity_err.code, "error.internal.unknown");
    assert!(
        integrity_err.message.contains("integrity verification"),
        "expected StorageError::IntegrityViolation message, got: {:?}",
        integrity_err
    );
    assert!(!state.lock_service().unwrap().is_wallet_unlocked());
}

#[test]
fn k3_local_backup_folder_and_file_export_pin_seal_hash_across_270_offline_mutations() {
    let base_dir = temp_test_dir("k3_local_backup_pin_270");
    let wallet_dir = base_dir.join("wallet");
    let backup_folder = base_dir.join("usb_backup");
    let password = "TestPassword123!";
    let mut service = setup_test_app(&wallet_dir, "Alice", password);

    // 1. Sync to local backup folder (e.g. USB drive) and export a portable backup file.
    super::sync_backup_folder_impl(
        &backup_folder,
        "mnemonic",
        BackupProtection::MnemonicOnly,
        Some(password),
        false,
        &mut service,
        HashMap::new(),
    )
    .expect("initial local backup folder sync must succeed");

    let resync_idempotent = super::sync_backup_folder_impl(
        &backup_folder,
        "mnemonic",
        BackupProtection::MnemonicOnly,
        Some(password),
        false,
        &mut service,
        HashMap::new(),
    )
    .expect("idempotent local backup folder sync must succeed");
    assert_eq!(
        resync_idempotent.changed_blobs, 0,
        "R3-3: immediate re-sync must report zero changed blobs"
    );

    // Advance by 1 mutation so the portable file export has a distinct seal hash from the folder backup.
    service
        .save_blob(
            crate::state::StorageTier::Sealed,
            "k3_pre_export",
            b"step-0",
            Some(password),
        )
        .unwrap();
    let exported = super::build_portable_backup_container_impl(
        BackupProtection::MnemonicOnly,
        Some(password),
        &mut service,
        HashMap::new(),
    )
    .expect("portable backup file export must succeed");
    let exported_container: super::PortableBackupContainer =
        serde_json::from_str(&exported.container_json).unwrap();
    let exported_manifest_bytes =
        human_money_core::hex::decode(&exported_container.manifest_hex).unwrap();

    // 2. Perform 270 offline sealed mutations (> MAX_RECENT_SEALS = 256) so both initial seal
    // hashes roll out of the `recent_seals` ring buffer.
    for i in 1..=270u32 {
        service
            .save_blob(
                crate::state::StorageTier::Sealed,
                "k3_offline_tick",
                &i.to_le_bytes(),
                Some(password),
            )
            .unwrap();
    }

    // 3. Both the older portable backup file and the older USB folder manifest must still be
    // recognized as `LocalIsNewer` (NOT `ForkDetected`), and re-syncing the folder must succeed.
    let export_report = service
        .inspect_mnemonic_backup_with_unlocked_identity(&exported_manifest_bytes, Some(password))
        .expect("inspecting older exported backup manifest must succeed");
    assert_eq!(
        export_report.sync_state,
        Some(human_money_core::models::seal::SealSyncState::LocalIsNewer),
        "#6: portable backup file export must pin its seal hash so >256 offline mutations stay LocalIsNewer"
    );

    let resync = super::sync_backup_folder_impl(
        &backup_folder,
        "mnemonic",
        BackupProtection::MnemonicOnly,
        Some(password),
        false,
        &mut service,
        HashMap::new(),
    )
    .expect("#6: local backup folder re-sync must succeed after >256 offline mutations instead of ForkDetected");
    assert!(
        resync.total_blobs > 0,
        "re-synced backup folder must report non-empty blob inventory"
    );
}

#[tokio::test]
async fn r3_2_cloud_backup_partial_mirror_upload_pins_seal_hash_across_270_mutations() {
    use crate::test_support::{
        create_test_state, setup_test_app as setup_sync_test_app, ALICE_PHRASE,
    };
    use human_money_core::models::seal::SyncStatus;

    let base_dir = temp_test_dir("r3_2_partial_mirror_pin_270");
    let password = "TestPassword123!";
    let service = setup_sync_test_app(&base_dir.join("wallet"), "Alice", ALICE_PHRASE, password);
    let state = create_test_state(service);
    let server = setup_authorized_backup_mirror(&state, password).await;
    let (bad_port, bad_handle) = spawn_static_404_http_server().await;

    let good_desc = {
        let mut s = state.service.lock().unwrap();
        s.unlock_session(password, 3600).unwrap();
        let good = state
            .load_security_policy(&mut s, Some(password))
            .unwrap()
            .market_selected_syncs[0]
            .clone();
        let mut bad = good.clone();
        bad.write_url = format!("http://127.0.0.1:{bad_port}/sync.php");
        bad.read_url = format!("http://127.0.0.1:{bad_port}/data");
        state
            .mutate_security_policy(&mut s, Some(password), |p| {
                p.market_selected_syncs = vec![good.clone(), bad];
            })
            .unwrap();
        s.save_blob(
            crate::state::StorageTier::Sealed,
            "r3_2_seed",
            b"seed-data",
            Some(password),
        )
        .unwrap();
        good
    };

    // 1. Partial cloud upload: 1 mirror succeeds (`uploaded_to == 1`), 1 fails (`!clear_dirty`).
    let partial = super::sync_backup_with_standards_impl(
        Some(password.to_string()),
        None,
        HashMap::new(),
        &state,
    )
    .await
    .unwrap();
    assert_eq!(partial.uploaded_to, 1);
    assert!(!partial.errors.is_empty());
    bad_handle.abort();

    // Capture the seal hash that was uploaded to `server` (`good_desc`) before >260 offline mutations.
    let uploaded_seal_hash = {
        let s = state.service.lock().unwrap();
        let folder = s.list_profiles().unwrap()[0].folder_name.clone();
        let storage =
            human_money_core::storage::FileStorage::new(base_dir.join("wallet").join(&folder));
        storage
            .load_seal(&human_money_core::storage::AuthMethod::Password(password))
            .unwrap()
            .unwrap()
            .seal
            .compute_hash()
            .unwrap()
    };

    // 2. Perform 270 offline sealed mutations (> MAX_RECENT_SEALS = 256) and verify pinned hash survives.
    {
        let mut s = state.service.lock().unwrap();
        state
            .mutate_security_policy(&mut s, Some(password), |p| {
                p.market_selected_syncs = vec![good_desc];
            })
            .unwrap();
        for i in 1..=270u32 {
            s.save_blob(
                crate::state::StorageTier::Sealed,
                "r3_2_offline_tick",
                &i.to_le_bytes(),
                Some(password),
            )
            .unwrap();
        }
        let folder = s.list_profiles().unwrap()[0].folder_name.clone();
        let storage =
            human_money_core::storage::FileStorage::new(base_dir.join("wallet").join(&folder));
        let pinned = storage
            .load_seal(&human_money_core::storage::AuthMethod::Password(password))
            .unwrap()
            .unwrap()
            .pinned_backup_hashes;
        assert!(
            pinned.contains(&uploaded_seal_hash),
            "R3-2: partial mirror upload (uploaded_to > 0 && !clear_dirty) must still pin uploaded seal hash"
        );
    }

    // 3. Re-syncing once healthy mirror recovers must succeed as Synced (never ForkDetected).
    let recovered = super::sync_backup_with_standards_impl(
        Some(password.to_string()),
        None,
        HashMap::new(),
        &state,
    )
    .await
    .unwrap();
    assert_eq!(recovered.uploaded_to, 1, "errors: {:?}", recovered.errors);
    assert!(recovered.errors.is_empty());
    let s = state.service.lock().unwrap();
    assert_eq!(s.get_seal_sync_status().unwrap(), SyncStatus::Synced);
    let _ = server;
}

fn sha256_hex_bytes(data: &[u8]) -> String {
    use sha2::Digest;
    hex::encode(sha2::Sha256::digest(data))
}

#[tokio::test]
async fn phase4b_h5_delta_exceeding_channel_limit_triggers_base_rollover_and_heterogeneous_mirrors()
{
    use rand::{rngs::OsRng, RngCore};

    let password = "TestPassword123!";
    let h = setup_base_delta_mirror_harness("phase4b_h5_hetero", password).await;

    let (_admin_sk2, admin_vk2, _) = humoco_market::derive_drop_admin_keypair(&[0x43u8; 32], 0);
    let drop_pub2 = hex::encode(admin_vk2.to_bytes());
    let server2 =
        crate::test_support::MockSyncServer::start("alice_bkp2".to_string(), drop_pub2.clone())
            .await;
    let stealth_pk2 = {
        let s = h.state.service.lock().unwrap();
        let my_ed_sk = s
            .with_wallet_and_identity(|_w, id| id.signing_key.clone())
            .unwrap();
        humoco_market::derive_member_stealth_pubkey(&my_ed_sk, &drop_pub2).unwrap()
    };
    server2.members.lock().unwrap().push(stealth_pk2.clone());

    // Heterogeneous mirror limits:
    // Mirror 1 (h.server): 2 MiB backup, tight 64 KiB backup_delta
    // Mirror 2 (server2): 2 MiB backup, 512 KiB backup_delta
    h.server
        .channel_max_bytes
        .lock()
        .unwrap()
        .insert("backup".to_string(), 2 * 1024 * 1024);
    h.server
        .channel_max_bytes
        .lock()
        .unwrap()
        .insert("backup_delta".to_string(), 65_536);
    server2
        .channel_max_bytes
        .lock()
        .unwrap()
        .insert("backup".to_string(), 2 * 1024 * 1024);
    server2
        .channel_max_bytes
        .lock()
        .unwrap()
        .insert("backup_delta".to_string(), 512 * 1024);

    {
        let mut s = h.state.service.lock().unwrap();
        let mut big_base = vec![0u8; 300 * 1024];
        OsRng.fill_bytes(&mut big_base);
        s.save_blob(
            crate::state::StorageTier::Sealed,
            "h5_big_base",
            &big_base,
            Some(password),
        )
        .unwrap();
        h.state
            .mutate_security_policy(&mut s, Some(password), |p| {
                p.market_selected_syncs
                    .push(crate::models::FrontendSyncDescriptor {
                        write_url: format!("{}/sync.php", server2.base_url),
                        read_url: format!("{}/alice_bkp2", server2.base_url),
                        drop_pub: drop_pub2,
                        ..Default::default()
                    });
            })
            .unwrap();
    }

    let r1 = super::sync_backup_with_standards_impl(
        Some(password.to_string()),
        None,
        HashMap::new(),
        &h.state,
    )
    .await
    .unwrap();
    assert_eq!(r1.uploaded_to, 2, "errors: {:?}", r1.errors);
    assert!(r1.errors.is_empty());

    // 80 KiB incompressible mutation -> delta is 131,072B (> 65,536B on server1, <= 512 KiB on server2)
    {
        let mut s = h.state.service.lock().unwrap();
        let mut mut_blob = vec![0u8; 80 * 1024];
        OsRng.fill_bytes(&mut mut_blob);
        s.save_blob(
            crate::state::StorageTier::Sealed,
            "h5_big_delta",
            &mut_blob,
            Some(password),
        )
        .unwrap();
    }

    let r2 = super::sync_backup_with_standards_impl(
        Some(password.to_string()),
        None,
        HashMap::new(),
        &h.state,
    )
    .await
    .unwrap();
    assert_eq!(r2.uploaded_to, 2, "errors: {:?}", r2.errors);
    assert!(r2.errors.is_empty());

    // Both mirrors converge cleanly onto the new base without hitting HTTP 413 on Mirror 1's tight backup_delta limit
    assert!(!h
        .server
        .slots
        .lock()
        .unwrap()
        .contains_key(&h.delta_slot_key));
    let delta2_key = format!("{}.backup_delta", stealth_pk2);
    assert!(!server2.slots.lock().unwrap().contains_key(&delta2_key));
    let base2_key = format!("{}.backup", stealth_pk2);
    assert!(h
        .server
        .slots
        .lock()
        .unwrap()
        .contains_key(&h.base_slot_key));
    assert!(server2.slots.lock().unwrap().contains_key(&base2_key));
}

#[tokio::test]
async fn phase4b_h5_507_on_backup_delta_tags_backup_delta_channel() {
    use rand::{rngs::OsRng, RngCore};

    let password = "TestPassword123!";
    let h = setup_base_delta_mirror_harness("phase4b_h5_507_delta", password).await;
    h.server
        .channel_max_bytes
        .lock()
        .unwrap()
        .insert("backup".to_string(), 2 * 1024 * 1024);
    h.server
        .channel_max_bytes
        .lock()
        .unwrap()
        .insert("backup_delta".to_string(), 512 * 1024);

    let write_url = {
        let mut s = h.state.service.lock().unwrap();
        h.state
            .initialize_profile_session(&mut s, password)
            .unwrap();
        let mut big = vec![0u8; 160 * 1024];
        OsRng.fill_bytes(&mut big);
        s.save_blob(
            crate::state::StorageTier::Sealed,
            "h5_507_base",
            &big,
            Some(password),
        )
        .unwrap();
        h.state
            .load_security_policy(&mut s, Some(password))
            .unwrap()
            .market_selected_syncs[0]
            .write_url
            .clone()
    };
    let canon_url =
        crate::services::sync_engine::card_sync::canonical_own_sync_probe_key(&write_url);
    let r1 = super::sync_backup_with_standards_impl(
        Some(password.to_string()),
        None,
        HashMap::new(),
        &h.state,
    )
    .await
    .unwrap();
    assert_eq!(r1.uploaded_to, 1, "errors: {:?}", r1.errors);

    {
        let mut s = h.state.service.lock().unwrap();
        s.save_blob(
            crate::state::StorageTier::Sealed,
            "h5_507_small",
            b"delta-tick",
            Some(password),
        )
        .unwrap();
    }
    h.server
        .fail_put_channels
        .lock()
        .unwrap()
        .insert("backup_delta".to_string(), 507);

    let r2 = super::sync_backup_with_standards_impl(
        Some(password.to_string()),
        None,
        HashMap::new(),
        &h.state,
    )
    .await
    .unwrap();
    assert_eq!(r2.uploaded_to, 0);
    assert!(r2.errors.iter().any(|e| e.contains("507")));

    assert!(h.state.quota_exceeded_sync_urls().contains(&canon_url));

    // Clearing "backup" must NOT clear the "backup_delta" 507 flag
    h.state
        .update_sync_quota_exceeded(&write_url, "backup", false);
    assert!(h.state.quota_exceeded_sync_urls().contains(&canon_url));

    // Clearing "backup_delta" clears the warning
    h.state
        .update_sync_quota_exceeded(&write_url, "backup_delta", false);
    assert!(!h.state.quota_exceeded_sync_urls().contains(&canon_url));
}

#[tokio::test]
async fn phase4b_h6_head_backup_delta_500_fails_closed_without_overwrite() {
    let password = "TestPassword123!";
    let h = setup_base_delta_mirror_harness("phase4b_h6_head_delta_500", password).await;

    let r1 = super::sync_backup_with_standards_impl(
        Some(password.to_string()),
        None,
        HashMap::new(),
        &h.state,
    )
    .await
    .unwrap();
    assert_eq!(r1.uploaded_to, 1, "errors: {:?}", r1.errors);
    let orig_base = h
        .server
        .slots
        .lock()
        .unwrap()
        .get(&h.base_slot_key)
        .unwrap()
        .clone();

    {
        let mut s = h.state.service.lock().unwrap();
        s.save_blob(
            crate::state::StorageTier::Sealed,
            "h6_head_mut",
            b"v2",
            Some(password),
        )
        .unwrap();
    }
    h.server
        .fail_head_channels
        .lock()
        .unwrap()
        .insert("backup_delta".to_string(), 500);

    let r2 = super::sync_backup_with_standards_impl(
        Some(password.to_string()),
        None,
        HashMap::new(),
        &h.state,
    )
    .await
    .unwrap();
    assert_eq!(r2.uploaded_to, 0);
    assert!(r2
        .errors
        .iter()
        .any(|e| e.contains("Backup delta capability probe failed") && e.contains("500")));
    assert_eq!(
        h.server
            .slots
            .lock()
            .unwrap()
            .get(&h.base_slot_key)
            .unwrap(),
        &orig_base
    );
}

#[tokio::test]
async fn phase4b_h6_get_backup_delta_500_fails_closed_during_inspection() {
    use rand::{rngs::OsRng, RngCore};

    let password = "TestPassword123!";
    let h = setup_base_delta_mirror_harness("phase4b_h6_get_delta_500", password).await;
    h.server
        .channel_max_bytes
        .lock()
        .unwrap()
        .insert("backup".to_string(), 2 * 1024 * 1024);
    h.server
        .channel_max_bytes
        .lock()
        .unwrap()
        .insert("backup_delta".to_string(), 512 * 1024);

    {
        let mut s = h.state.service.lock().unwrap();
        let mut big = vec![0u8; 160 * 1024];
        OsRng.fill_bytes(&mut big);
        s.save_blob(
            crate::state::StorageTier::Sealed,
            "h6_get_base",
            &big,
            Some(password),
        )
        .unwrap();
    }
    assert_eq!(
        super::sync_backup_with_standards_impl(
            Some(password.to_string()),
            None,
            HashMap::new(),
            &h.state,
        )
        .await
        .unwrap()
        .uploaded_to,
        1
    );
    {
        let mut s = h.state.service.lock().unwrap();
        s.save_blob(
            crate::state::StorageTier::Sealed,
            "h6_get_d",
            b"delta-1",
            Some(password),
        )
        .unwrap();
    }
    assert_eq!(
        super::sync_backup_with_standards_impl(
            Some(password.to_string()),
            None,
            HashMap::new(),
            &h.state,
        )
        .await
        .unwrap()
        .uploaded_to,
        1
    );
    let orig_base = h
        .server
        .slots
        .lock()
        .unwrap()
        .get(&h.base_slot_key)
        .unwrap()
        .clone();

    // Force remote inspection by clearing cached backup sync state
    {
        let mut s = h.state.service.lock().unwrap();
        crate::state::save_store(
            &mut s,
            crate::state::STORE_BACKUP_SYNC_STATE,
            &crate::state::StoredBackupSyncState::default(),
            Some(password),
        )
        .unwrap();
    }
    h.server
        .fail_get_channels
        .lock()
        .unwrap()
        .insert("backup_delta".to_string(), 500);

    let res = super::sync_backup_with_standards_impl(
        Some(password.to_string()),
        None,
        HashMap::new(),
        &h.state,
    )
    .await
    .unwrap();
    assert_eq!(res.uploaded_to, 0);
    assert!(res
        .errors
        .iter()
        .any(|e| e.contains("Inspection skipped") && e.contains("500")));
    assert_eq!(
        h.server
            .slots
            .lock()
            .unwrap()
            .get(&h.base_slot_key)
            .unwrap(),
        &orig_base
    );
}

#[tokio::test]
async fn phase4b_h6_companion_412_base_rollover_aborts_on_concurrent_delta() {
    let password = "TestPassword123!";
    let h = setup_base_delta_mirror_harness("phase4b_h6_race_base", password).await;
    assert_eq!(
        super::sync_backup_with_standards_impl(
            Some(password.to_string()),
            None,
            HashMap::new(),
            &h.state,
        )
        .await
        .unwrap()
        .uploaded_to,
        1
    );
    let orig_base = h
        .server
        .slots
        .lock()
        .unwrap()
        .get(&h.base_slot_key)
        .unwrap()
        .clone();

    {
        let mut s = h.state.service.lock().unwrap();
        s.save_blob(
            crate::state::StorageTier::Sealed,
            "race_base_mut",
            b"v2",
            Some(password),
        )
        .unwrap();
    }

    let (hit_rx, release_tx) = h.server.arm_method_pause_gate(Some("PUT"), "/sync.php");
    let state_arc = std::sync::Arc::new(h.state);
    let state_bg = std::sync::Arc::clone(&state_arc);
    let task = tokio::spawn(async move {
        super::sync_backup_with_standards_impl(
            Some(password.to_string()),
            None,
            HashMap::new(),
            &state_bg,
        )
        .await
    });

    hit_rx.await.unwrap();
    // Concurrent delta appears after client ran HEAD + inspection
    let concurrent_delta = b"concurrent-delta-payload".to_vec();
    let cd_etag = format!("\"{}\"", sha256_hex_bytes(&concurrent_delta));
    h.server
        .slots
        .lock()
        .unwrap()
        .insert(h.delta_slot_key.clone(), concurrent_delta.clone());
    h.server
        .etags
        .lock()
        .unwrap()
        .insert(h.delta_slot_key.clone(), cd_etag);
    release_tx.send(true).unwrap();

    let res = task.await.unwrap().unwrap();
    assert_eq!(res.uploaded_to, 0);
    assert!(res.errors.iter().any(|e| e.contains("412")));
    assert_eq!(
        h.server
            .slots
            .lock()
            .unwrap()
            .get(&h.base_slot_key)
            .unwrap(),
        &orig_base
    );
    assert_eq!(
        h.server
            .slots
            .lock()
            .unwrap()
            .get(&h.delta_slot_key)
            .unwrap(),
        &concurrent_delta
    );
}

#[tokio::test]
async fn phase4b_h6_companion_412_delta_upload_aborts_on_concurrent_base() {
    use rand::{rngs::OsRng, RngCore};

    let password = "TestPassword123!";
    let h = setup_base_delta_mirror_harness("phase4b_h6_race_delta", password).await;
    h.server
        .channel_max_bytes
        .lock()
        .unwrap()
        .insert("backup".to_string(), 2 * 1024 * 1024);
    h.server
        .channel_max_bytes
        .lock()
        .unwrap()
        .insert("backup_delta".to_string(), 512 * 1024);

    {
        let mut s = h.state.service.lock().unwrap();
        let mut big = vec![0u8; 160 * 1024];
        OsRng.fill_bytes(&mut big);
        s.save_blob(
            crate::state::StorageTier::Sealed,
            "race_d_base",
            &big,
            Some(password),
        )
        .unwrap();
    }
    assert_eq!(
        super::sync_backup_with_standards_impl(
            Some(password.to_string()),
            None,
            HashMap::new(),
            &h.state,
        )
        .await
        .unwrap()
        .uploaded_to,
        1
    );
    {
        let mut s = h.state.service.lock().unwrap();
        s.save_blob(
            crate::state::StorageTier::Sealed,
            "race_d_tick",
            b"v2",
            Some(password),
        )
        .unwrap();
    }

    let (hit_rx, release_tx) = h.server.arm_method_pause_gate(Some("PUT"), "/sync.php");
    let state_arc = std::sync::Arc::new(h.state);
    let state_bg = std::sync::Arc::clone(&state_arc);
    let task = tokio::spawn(async move {
        super::sync_backup_with_standards_impl(
            Some(password.to_string()),
            None,
            HashMap::new(),
            &state_bg,
        )
        .await
    });

    hit_rx.await.unwrap();
    let concurrent_base = b"concurrent-new-base-from-other-device".to_vec();
    let cb_etag = format!("\"{}\"", sha256_hex_bytes(&concurrent_base));
    h.server
        .slots
        .lock()
        .unwrap()
        .insert(h.base_slot_key.clone(), concurrent_base.clone());
    h.server
        .etags
        .lock()
        .unwrap()
        .insert(h.base_slot_key.clone(), cb_etag);
    release_tx.send(true).unwrap();

    let res = task.await.unwrap().unwrap();
    assert_eq!(res.uploaded_to, 0);
    assert!(res.errors.iter().any(|e| e.contains("412")));
    assert_eq!(
        h.server
            .slots
            .lock()
            .unwrap()
            .get(&h.base_slot_key)
            .unwrap(),
        &concurrent_base
    );
    assert!(!h
        .server
        .slots
        .lock()
        .unwrap()
        .contains_key(&h.delta_slot_key));
}

#[tokio::test]
async fn phase4b_m1_seal_pinned_in_seal_enc_before_put_completes_and_survives_270_mutations() {
    let password = "TestPassword123!";
    let h = setup_base_delta_mirror_harness("phase4b_m1_pre_pin", password).await;

    let (expected_seal_hash, wallet_profile_dir) = {
        let mut s = h.state.service.lock().unwrap();
        s.unlock_session(password, 3600).unwrap();
        s.save_blob(
            crate::state::StorageTier::Sealed,
            "m1_init",
            b"seed",
            Some(password),
        )
        .unwrap();
        let hash = s
            .get_current_seal()
            .unwrap()
            .unwrap()
            .compute_hash()
            .unwrap();
        let folder = s.list_profiles().unwrap()[0].folder_name.clone();
        (hash, h.base_dir_path.join("wallet").join(folder))
    };

    let (hit_rx, release_tx) = h.server.arm_method_pause_gate(Some("PUT"), "/sync.php");
    let state_arc = std::sync::Arc::new(h.state);
    let state_bg = std::sync::Arc::clone(&state_arc);
    let task = tokio::spawn(async move {
        super::sync_backup_with_standards_impl(
            Some(password.to_string()),
            None,
            HashMap::new(),
            &state_bg,
        )
        .await
    });

    // While HTTP PUT is paused on the wire, seal.enc MUST ALREADY have the uploaded seal pinned!
    hit_rx.await.unwrap();
    let storage = human_money_core::storage::FileStorage::new(&wallet_profile_dir);
    let seal_record = storage
        .load_seal(&human_money_core::storage::AuthMethod::Password(password))
        .unwrap()
        .unwrap();
    let cur_seal_hash = seal_record.seal.compute_hash().unwrap();
    let pinned_before_put = seal_record.pinned_backup_hashes;
    assert!(
        pinned_before_put.contains(&cur_seal_hash),
        "M1: seal.enc must be pinned BEFORE PUT response returns (expected_before_sync={}, cur_seal={}, pinned={:?})",
        expected_seal_hash,
        cur_seal_hash,
        pinned_before_put
    );
    release_tx.send(true).unwrap();

    let res = task.await.unwrap().unwrap();
    assert_eq!(res.uploaded_to, 1, "errors: {:?}", res.errors);

    // Perform 270 offline mutations (> 256 ring capacity) and confirm re-sync stays Synced
    {
        let mut s = state_arc.service.lock().unwrap();
        for i in 1..=270u32 {
            s.save_blob(
                crate::state::StorageTier::Sealed,
                "m1_tick",
                &i.to_le_bytes(),
                Some(password),
            )
            .unwrap();
        }
    }
    let res2 = super::sync_backup_with_standards_impl(
        Some(password.to_string()),
        None,
        HashMap::new(),
        &state_arc,
    )
    .await
    .unwrap();
    assert_eq!(res2.uploaded_to, 1, "errors: {:?}", res2.errors);
    assert!(res2.errors.is_empty());
    let s = state_arc.service.lock().unwrap();
    assert_eq!(
        s.get_seal_sync_status().unwrap(),
        human_money_core::models::seal::SyncStatus::Synced
    );
}

#[tokio::test]
async fn phase4b_m5b_encrypted_slots_hide_custom_standards_and_decrypt_on_probe() {
    use rand::{rngs::OsRng, RngCore};

    let password = "TestPassword123!";
    let h = setup_base_delta_mirror_harness("phase4b_m5b_confidential", password).await;
    h.server
        .channel_max_bytes
        .lock()
        .unwrap()
        .insert("backup".to_string(), 2 * 1024 * 1024);
    h.server
        .channel_max_bytes
        .lock()
        .unwrap()
        .insert("backup_delta".to_string(), 512 * 1024);

    let mut custom_standards = HashMap::new();
    custom_standards.insert(
        "secret_region".to_string(),
        "CONFIDENTIAL-RULE-42".to_string(),
    );

    {
        let mut s = h.state.service.lock().unwrap();
        let mut big = vec![0u8; 160 * 1024];
        OsRng.fill_bytes(&mut big);
        s.save_blob(
            crate::state::StorageTier::Sealed,
            "m5b_big",
            &big,
            Some(password),
        )
        .unwrap();
    }
    let write_url = {
        let mut s = h.state.service.lock().unwrap();
        h.state
            .load_security_policy(&mut s, Some(password))
            .unwrap()
            .market_selected_syncs[0]
            .write_url
            .clone()
    };

    assert_eq!(
        super::sync_backup_with_standards_impl(
            Some(password.to_string()),
            None,
            custom_standards.clone(),
            &h.state,
        )
        .await
        .unwrap()
        .uploaded_to,
        1
    );
    {
        let mut s = h.state.service.lock().unwrap();
        s.save_blob(
            crate::state::StorageTier::Sealed,
            "m5b_d",
            b"tick",
            Some(password),
        )
        .unwrap();
    }
    assert_eq!(
        super::sync_backup_with_standards_impl(
            Some(password.to_string()),
            None,
            custom_standards,
            &h.state,
        )
        .await
        .unwrap()
        .uploaded_to,
        1
    );

    {
        let slots = h.server.slots.lock().unwrap();
        for key in [&h.base_slot_key, &h.delta_slot_key] {
            let raw = slots.get(key).unwrap();
            assert!(!raw
                .windows(b"custom_standards".len())
                .any(|w| w == b"custom_standards"));
            assert!(!raw
                .windows(b"CONFIDENTIAL-RULE-42".len())
                .any(|w| w == b"CONFIDENTIAL-RULE-42"));
        }
    }

    let tmp_restore = temp_test_dir("phase4b_m5b_probe_restore");
    let probe_res = super::probe_sync_backup_impl(
        vec![write_url],
        crate::test_support::ALICE_PHRASE.to_string(),
        None,
        Some(crate::models::MnemonicLanguage::English),
        &h.base_dir_path.join("other_dir"),
        &tmp_restore.0,
        &h.state,
    )
    .await
    .unwrap();
    let staged_path = probe_res
        .staged_path
        .expect("encrypted slots must probe/decrypt cleanly");
    assert_eq!(probe_res.inspection.unwrap().custom_standard_count, 1);
    assert!(std::path::Path::new(&staged_path).exists());
}

#[tokio::test]
async fn phase4b_m5b_legacy_unencrypted_own_backup_and_delta_upgrade_cleanly() {
    let password = "TestPassword123!";
    let h = setup_base_delta_mirror_harness("phase4b_m5b_legacy_upgrade", password).await;

    let write_url = {
        let mut s = h.state.service.lock().unwrap();
        h.state
            .load_security_policy(&mut s, Some(password))
            .unwrap()
            .market_selected_syncs[0]
            .write_url
            .clone()
    };

    // Build legacy/unreadable HMBKP002 base & delta blobs containing bogus custom_standards
    let make_legacy_hmbkp002 = |payload_bytes: &[u8]| -> Vec<u8> {
        let mut blob = vec![0xAAu8; humoco_market::BACKUP_PAD_BLOCK_BYTES];
        blob[..8].copy_from_slice(humoco_market::BACKUP_SLOT_MAGIC);
        blob[8..12].copy_from_slice(&(payload_bytes.len() as u32).to_be_bytes());
        blob[12..12 + payload_bytes.len()].copy_from_slice(payload_bytes);
        blob
    };
    let legacy_base = make_legacy_hmbkp002(
        br#"{"container_format":"humoco-app-backup-v1","created_at":"2026-01-01T00:00:00Z","manifest_hex":"00","blobs_hex":{},"custom_standards":{"attacker_injected":"bad"}}"#,
    );
    let legacy_delta = make_legacy_hmbkp002(
        br#"{"container_format":"humoco-app-backup-delta-v1","created_at":"2026-01-01T00:00:00Z","base_manifest_sha256":"00","manifest_hex":"00","put_blobs_hex":{},"delete_blobs":[],"custom_standards":{"attacker_delta":"bad"}}"#,
    );
    {
        let mut slots = h.server.slots.lock().unwrap();
        let mut etags = h.server.etags.lock().unwrap();
        etags.insert(
            h.base_slot_key.clone(),
            format!("\"{}\"", sha256_hex_bytes(&legacy_base)),
        );
        slots.insert(h.base_slot_key.clone(), legacy_base);
        etags.insert(
            h.delta_slot_key.clone(),
            format!("\"{}\"", sha256_hex_bytes(&legacy_delta)),
        );
        slots.insert(h.delta_slot_key.clone(), legacy_delta);
    }

    // Must overwrite cleanly via CAS without deadlocking and without merging legacy custom_standards
    let res = super::sync_backup_with_standards_impl(
        Some(password.to_string()),
        None,
        HashMap::new(),
        &h.state,
    )
    .await
    .unwrap();
    assert_eq!(res.uploaded_to, 1, "errors: {:?}", res.errors);
    assert!(res.errors.is_empty());
    assert!(!h
        .server
        .slots
        .lock()
        .unwrap()
        .contains_key(&h.delta_slot_key));

    let tmp_restore = temp_test_dir("phase4b_m5b_legacy_probe");
    let probe_res = super::probe_sync_backup_impl(
        vec![write_url],
        crate::test_support::ALICE_PHRASE.to_string(),
        None,
        Some(crate::models::MnemonicLanguage::English),
        &h.base_dir_path.join("other_dir"),
        &tmp_restore.0,
        &h.state,
    )
    .await
    .unwrap();
    assert_eq!(probe_res.inspection.unwrap().custom_standard_count, 0);
}

#[tokio::test]
async fn phase4b_m5b_future_format_hmbkp003_hard_stops_without_overwriting_base_or_delta() {
    let password = "TestPassword123!";
    let h = setup_base_delta_mirror_harness("phase4b_m5b_future_stop", password).await;

    // Seed base legitimately first
    assert_eq!(
        super::sync_backup_with_standards_impl(
            Some(password.to_string()),
            None,
            HashMap::new(),
            &h.state,
        )
        .await
        .unwrap()
        .uploaded_to,
        1
    );

    // Case 1: Future HMBKP003 in backup_delta must hard-stop without touching server
    let mut future_delta = vec![0x77u8; humoco_market::BACKUP_PAD_BLOCK_BYTES];
    future_delta[..8].copy_from_slice(b"HMBKP003");
    {
        let mut s = h.state.service.lock().unwrap();
        crate::state::save_store(
            &mut s,
            crate::state::STORE_BACKUP_SYNC_STATE,
            &crate::state::StoredBackupSyncState::default(),
            Some(password),
        )
        .unwrap();
    }
    {
        let mut slots = h.server.slots.lock().unwrap();
        let mut etags = h.server.etags.lock().unwrap();
        etags.insert(
            h.delta_slot_key.clone(),
            format!("\"{}\"", sha256_hex_bytes(&future_delta)),
        );
        slots.insert(h.delta_slot_key.clone(), future_delta.clone());
    }
    let res_delta = super::sync_backup_with_standards_impl(
        Some(password.to_string()),
        None,
        HashMap::new(),
        &h.state,
    )
    .await
    .unwrap();
    assert_eq!(res_delta.uploaded_to, 0);
    assert!(res_delta
        .errors
        .iter()
        .any(|e| e.contains("unsupported") && e.contains("v3")));
    assert_eq!(
        h.server
            .slots
            .lock()
            .unwrap()
            .get(&h.delta_slot_key)
            .unwrap(),
        &future_delta
    );

    // Case 2: Future HMBKP003 directly in backup base slot must also hard-stop
    let mut future_base = vec![0x88u8; humoco_market::BACKUP_PAD_BLOCK_BYTES];
    future_base[..8].copy_from_slice(b"HMBKP003");
    {
        let mut slots = h.server.slots.lock().unwrap();
        let mut etags = h.server.etags.lock().unwrap();
        slots.remove(&h.delta_slot_key);
        etags.remove(&h.delta_slot_key);
        etags.insert(
            h.base_slot_key.clone(),
            format!("\"{}\"", sha256_hex_bytes(&future_base)),
        );
        slots.insert(h.base_slot_key.clone(), future_base.clone());
    }
    let res_base = super::sync_backup_with_standards_impl(
        Some(password.to_string()),
        None,
        HashMap::new(),
        &h.state,
    )
    .await
    .unwrap();
    assert_eq!(res_base.uploaded_to, 0);
    assert!(res_base
        .errors
        .iter()
        .any(|e| e.contains("unsupported") && e.contains("v3")));
    assert_eq!(
        h.server
            .slots
            .lock()
            .unwrap()
            .get(&h.base_slot_key)
            .unwrap(),
        &future_base
    );
}

#[tokio::test]
async fn stale_clone_with_corrupt_delta_still_aborts_on_newer_valid_base() {
    use crate::test_support::create_test_state;

    // Invariant: A valid newer remote `backup` base MUST still trigger RemoteIsNewer abort even
    // when `backup_delta` fails AEAD/JSON verification — a corrupt delta must not discard `base`.
    let password = "TestPassword123!";
    let mut setup =
        setup_advanced_mirror_with_v1_clone("sync_backup_corrupt_delta_base_guard", password).await;

    let base_key = setup
        .server_slots_after_a
        .keys()
        .find(|k| !k.ends_with("backup_delta"))
        .expect("uploaded base backup slot")
        .clone();
    let delta_key = base_key
        .strip_suffix("backup")
        .map(|p| format!("{p}backup_delta"))
        .expect("derive backup_delta slot key");
    let valid_base_bytes = setup.server_slots_after_a[&base_key].clone();

    let mut corrupt_delta = vec![0xDEu8; humoco_market::BACKUP_PAD_BLOCK_BYTES];
    corrupt_delta[..8].copy_from_slice(b"HMBKP002");
    {
        let mut slots = setup.server.slots.lock().unwrap();
        let mut etags = setup.server.etags.lock().unwrap();
        etags.insert(
            delta_key.clone(),
            format!("\"{}\"", sha256_hex_bytes(&corrupt_delta)),
        );
        slots.insert(delta_key.clone(), corrupt_delta.clone());
    }
    setup.server_slots_after_a = setup.server.slots.lock().unwrap().clone();
    setup.server_etags_after_a = setup.server.etags.lock().unwrap().clone();

    let mut service_b_stale = AppService::new(&setup.wallet_b_dir).unwrap();
    let profiles_stale = service_b_stale.list_profiles().unwrap();
    service_b_stale
        .login(
            &profiles_stale[0].folder_name,
            password,
            false,
            "device-drops-test".to_string(),
        )
        .unwrap();
    let state_b_stale = create_test_state(service_b_stale);
    {
        let mut lc = state_b_stale
            .get_or_load_internal_lifecycle_locked(Some(password))
            .unwrap();
        lc.backup_dirty = true;
        let mut s = state_b_stale.service.lock().unwrap();
        crate::state::save_store(
            &mut s,
            crate::state::STORE_INTERNAL_LIFECYCLE,
            &lc,
            Some(password),
        )
        .unwrap();
        state_b_stale.set_cached_internal_lifecycle(Some(lc));
    }

    let res_b_stale = super::sync_backup_with_standards_impl(
        Some(password.to_string()),
        None,
        HashMap::new(),
        &state_b_stale,
    )
    .await
    .unwrap();
    assert_eq!(res_b_stale.uploaded_to, 0);
    assert_eq!(
        *setup.server.slots.lock().unwrap().get(&base_key).unwrap(),
        valid_base_bytes,
        "stale device must NOT overwrite newer valid backup base when backup_delta is corrupt"
    );
    assert_eq!(
        *setup.server.slots.lock().unwrap().get(&delta_key).unwrap(),
        corrupt_delta
    );
    let lc_stale = state_b_stale
        .get_or_load_internal_lifecycle_locked(Some(password))
        .unwrap();
    assert!(lc_stale.pending_restore_l2_reconciliation);
    assert_eq!(
        lc_stale.wallet_sync_alert.as_ref().map(|a| a.kind.as_str()),
        Some("stale_local_backup")
    );
}

#[tokio::test]
async fn probe_sync_backup_surfaces_unsupported_future_format_instead_of_not_found() {
    let password = "TestPassword123!";
    let h = setup_base_delta_mirror_harness("probe_future_format_err", password).await;

    let mut future_base = vec![0x88u8; humoco_market::BACKUP_PAD_BLOCK_BYTES];
    future_base[..8].copy_from_slice(b"HMBKP003");
    {
        let mut slots = h.server.slots.lock().unwrap();
        let mut etags = h.server.etags.lock().unwrap();
        etags.insert(
            h.base_slot_key.clone(),
            format!("\"{}\"", sha256_hex_bytes(&future_base)),
        );
        slots.insert(h.base_slot_key.clone(), future_base);
    }

    let tmp_restore = temp_test_dir("probe_future_format_err_tmp");
    let write_url = h.server.base_url.clone();
    let err = super::probe_sync_backup_impl(
        vec![write_url],
        crate::test_support::ALICE_PHRASE.to_string(),
        None,
        Some(crate::models::MnemonicLanguage::English),
        &h.base_dir_path.join("other_dir"),
        &tmp_restore.0,
        &h.state,
    )
    .await
    .expect_err(
        "restore probe must surface UnsupportedFutureFormat instead of reporting not_found",
    );
    assert!(
        err.message.contains("unsupported") && err.message.contains("v3"),
        "unexpected restore probe error: {}",
        err.message
    );
}

#[test]
fn issue5_restore_replaces_same_identity_sibling_with_corrupt_seal_and_journal() {
    let base_dir = temp_test_dir("issue5_corrupt_sibling_replace");
    let wallet_dir = base_dir.join("wallet");
    let sync_dir = base_dir.join("sync_folder");
    let password = "TestPassword123!";

    let mut service = setup_test_app(&wallet_dir, "Alice Primary", password);
    let old_folder = service.active_profile_folder_name().unwrap();
    let _alice_identity = service
        .with_wallet_and_identity(|_, id| id.clone())
        .unwrap();

    sync_backup_folder_impl(
        &sync_dir,
        "mnemonic",
        BackupProtection::MnemonicOnly,
        Some(password),
        false,
        &mut service,
        HashMap::new(),
    )
    .unwrap();
    service.logout();

    // Corrupt real FileStorage seal.enc and vouchers.enc inside the old sibling folder
    // while keeping storage_integrity.json intact (simulates #5 local corruption before restore).
    let old_dir = wallet_dir.join(&old_folder);
    assert!(
        old_dir.join("seal.enc").exists(),
        "setup must create real seal.enc before corruption"
    );
    assert!(
        old_dir.join("vouchers.enc").exists(),
        "setup must create real vouchers.enc before corruption"
    );
    assert!(
        old_dir.join("storage_integrity.json").exists(),
        "setup must create real storage_integrity.json before corruption"
    );
    fs::write(old_dir.join("seal.enc"), b"{corrupt-seal-enc").unwrap();
    fs::write(old_dir.join("vouchers.enc"), b"{corrupt-vouchers-enc").unwrap();

    let mut restore_service = AppService::new(&wallet_dir).unwrap();
    let creds = BackupRestoreCredentials::Mnemonic {
        phrase: PHRASE,
        passphrase: None,
        language: human_money_core::MnemonicLanguage::English,
    };
    let (outcome, _name, _) = restore_backup_impl(
        &sync_dir,
        creds,
        "NewPassword123!",
        "inst_issue5".to_string(),
        &mut restore_service,
    )
    .unwrap();

    let final_name = super::restore::replace_local_profile_with_restored(
        &mut restore_service,
        &wallet_dir,
        &old_folder,
    )
    .expect("restore replacement must succeed via integrity record even if sibling seal/wallet is corrupt");
    assert_eq!(final_name, "Alice Primary");
    assert!(
        !old_dir.exists(),
        "corrupt replaced sibling folder must be removed"
    );
    assert!(wallet_dir.join(&outcome.folder_name).exists());

    // Fail-closed baseline: without valid seal AND without valid storage_integrity.json, refuse replacement.
    let rogue_dir = wallet_dir.join("rogue_corrupt");
    fs::create_dir_all(&rogue_dir).unwrap();
    fs::write(rogue_dir.join("seal.enc"), b"{corrupt").unwrap();
    fs::write(rogue_dir.join("storage_integrity.json"), b"{corrupt").unwrap();
    let err = super::restore::replace_local_profile_with_restored(
        &mut restore_service,
        &wallet_dir,
        "rogue_corrupt",
    )
    .expect_err("replacement must fail closed when neither seal nor integrity proves ownership");
    assert!(
        err.message.contains("ownership could not be verified"),
        "unexpected unverified-ownership error: {}",
        err.message
    );
}

struct PaketBServerEntry {
    server: crate::test_support::MockSyncServer,
    write_url: String,
    read_url: String,
    drop_pub: String,
}

async fn start_private_mock_sync(
    tag: &str,
    seed_byte: u8,
    my_ed_sk: &ed25519_dalek::SigningKey,
    channels: Option<&[&str]>,
) -> PaketBServerEntry {
    let (_sk, vk, _) = humoco_market::derive_drop_admin_keypair(&[seed_byte; 32], 0);
    let drop_pub = hex::encode(vk.to_bytes());
    let server =
        crate::test_support::MockSyncServer::start(tag.to_string(), drop_pub.clone()).await;
    let stealth_pk = humoco_market::derive_member_stealth_pubkey(my_ed_sk, &drop_pub).unwrap();
    if let Some(chs) = channels {
        let mut cm = server.channel_members.lock().unwrap();
        for ch in chs {
            cm.insert((*ch).to_string(), vec![stealth_pk.clone()]);
        }
    } else {
        server.members.lock().unwrap().push(stealth_pk);
    }
    let write_url = format!("{}/sync.php", server.base_url);
    let read_url = format!("{}/{}", server.base_url, tag);
    PaketBServerEntry {
        server,
        write_url,
        read_url,
        drop_pub,
    }
}

async fn start_public_mock_sync(
    tag: &str,
    seed_byte: u8,
    master_seed: &[u8; 32],
    is_starter_sync: bool,
) -> (PaketBServerEntry, crate::settings::StoredPublicSync, String) {
    let (_sk, vk, _) = humoco_market::derive_drop_admin_keypair(&[seed_byte; 32], 0);
    let drop_pub = hex::encode(vk.to_bytes());
    let server =
        crate::test_support::MockSyncServer::start(tag.to_string(), drop_pub.clone()).await;
    let write_url = format!("{}/sync.php", server.base_url);
    let read_url = format!("{}/{}", server.base_url, tag);
    let (_, _, pub_hex) =
        humoco_market::derive_public_drop_keypair(master_seed, &drop_pub).unwrap();
    server.members.lock().unwrap().push(pub_hex.clone());
    let stored = crate::settings::StoredPublicSync {
        write_url: write_url.clone(),
        read_url: read_url.clone(),
        drop_pub: drop_pub.clone(),
        access_pubkey: pub_hex.clone(),
        enabled: true,
        authorized_channels: vec!["card".into(), "post".into(), "backup".into()],
        status: "active".into(),
        is_starter_sync,
        registration_mode: Some("pow".into()),
        backup_ttl_days: Some(90),
        ..Default::default()
    };
    (
        PaketBServerEntry {
            server,
            write_url,
            read_url,
            drop_pub,
        },
        stored,
        pub_hex,
    )
}

fn setup_paket_b_wallet(
    name: &str,
    password: &str,
) -> (
    TempDirGuard,
    crate::AppState,
    ed25519_dalek::SigningKey,
    [u8; 32],
) {
    let dir = temp_test_dir(name);
    let svc = crate::test_support::setup_test_app(
        &dir.join("wallet"),
        "Alice",
        crate::test_support::ALICE_PHRASE,
        password,
    );
    let state = crate::test_support::create_test_state(svc);
    let (my_ed_sk, master_seed) = {
        let s = state.service.lock().unwrap();
        let sk = s
            .with_wallet_and_identity(|_, id| id.signing_key.clone())
            .unwrap();
        let seed = sk.to_bytes();
        (sk, seed)
    };
    (dir, state, my_ed_sk, master_seed)
}

fn to_contact_desc(e: &PaketBServerEntry) -> crate::models::FrontendSyncDescriptor {
    crate::models::FrontendSyncDescriptor {
        write_url: e.write_url.clone(),
        read_url: e.read_url.clone(),
        drop_pub: e.drop_pub.clone(),
        status: "active".into(),
        ..Default::default()
    }
}

#[tokio::test]
async fn paket_b_keeps_starter_sync_with_single_private_target() {
    let pw = "TestPassword123!";
    let (_dir, state, my_ed_sk, master_seed) = setup_paket_b_wallet("pb_single_priv", pw);
    let f1 = start_private_mock_sync("f1", 0x11, &my_ed_sk, None).await;
    let (starter, starter_stored, starter_pk) =
        start_public_mock_sync("starter", 0x91, &master_seed, true).await;

    {
        let mut s = state.service.lock().unwrap();
        state
            .mutate_security_policy(&mut s, Some(pw), |p| {
                p.sync_backup_enabled = true;
                p.market_selected_syncs = vec![to_contact_desc(&f1)];
                p.public_syncs = vec![starter_stored.clone()];
            })
            .unwrap();
    }

    let res = super::sync_backup_with_standards_impl(Some(pw.into()), None, HashMap::new(), &state)
        .await
        .unwrap();
    assert_eq!(res.uploaded_to, 2, "errors: {:?}", res.errors);
    assert!(starter
        .server
        .slots
        .lock()
        .unwrap()
        .contains_key(&format!("{starter_pk}.backup")));
    let policy = state
        .get_or_load_security_policy(&mut state.service.lock().unwrap(), Some(pw))
        .unwrap();
    assert_eq!(policy.public_syncs.len(), 1);
}

#[tokio::test]
async fn paket_b_keeps_starter_when_extra_friends_lack_backup_channel() {
    let pw = "TestPassword123!";
    let (_dir, state, my_ed_sk, master_seed) = setup_paket_b_wallet("pb_no_backup_ch", pw);
    let f1 = start_private_mock_sync("f1", 0x12, &my_ed_sk, None).await;
    let f2 = start_private_mock_sync("f2", 0x13, &my_ed_sk, Some(&["card", "post"])).await;
    let f3 = start_private_mock_sync("f3", 0x14, &my_ed_sk, Some(&["card", "post"])).await;
    let (starter, starter_stored, starter_pk) =
        start_public_mock_sync("starter", 0x92, &master_seed, true).await;

    {
        let mut s = state.service.lock().unwrap();
        state
            .mutate_security_policy(&mut s, Some(pw), |p| {
                p.sync_backup_enabled = true;
                p.market_selected_syncs = vec![
                    to_contact_desc(&f1),
                    to_contact_desc(&f2),
                    to_contact_desc(&f3),
                ];
                p.public_syncs = vec![starter_stored.clone()];
            })
            .unwrap();
    }

    let res = super::sync_backup_with_standards_impl(Some(pw.into()), None, HashMap::new(), &state)
        .await
        .unwrap();
    assert_eq!(res.uploaded_to, 2, "errors: {:?}", res.errors);
    assert!(starter
        .server
        .slots
        .lock()
        .unwrap()
        .contains_key(&format!("{starter_pk}.backup")));
    let policy = state
        .get_or_load_security_policy(&mut state.service.lock().unwrap(), Some(pw))
        .unwrap();
    assert_eq!(policy.public_syncs.len(), 1);
}

#[tokio::test]
async fn paket_b_keeps_starter_when_two_private_urls_share_same_drop_pub_alias() {
    let pw = "TestPassword123!";
    let (_dir, state, my_ed_sk, master_seed) = setup_paket_b_wallet("pb_alias_drop_pub", pw);
    let f1 = start_private_mock_sync("f1", 0x15, &my_ed_sk, None).await;
    // Same seed_byte 0x15 => identical drop_pub (alias server)
    let f2_alias = start_private_mock_sync("f2a", 0x15, &my_ed_sk, None).await;
    let (starter, starter_stored, starter_pk) =
        start_public_mock_sync("starter", 0x93, &master_seed, true).await;

    {
        let mut s = state.service.lock().unwrap();
        state
            .mutate_security_policy(&mut s, Some(pw), |p| {
                p.sync_backup_enabled = true;
                p.market_selected_syncs = vec![to_contact_desc(&f1), to_contact_desc(&f2_alias)];
                p.public_syncs = vec![starter_stored.clone()];
            })
            .unwrap();
    }

    let res = super::sync_backup_with_standards_impl(Some(pw.into()), None, HashMap::new(), &state)
        .await
        .unwrap();
    assert_eq!(res.uploaded_to, 3, "errors: {:?}", res.errors);
    assert!(starter
        .server
        .slots
        .lock()
        .unwrap()
        .contains_key(&format!("{starter_pk}.backup")));
    let policy = state
        .get_or_load_security_policy(&mut state.service.lock().unwrap(), Some(pw))
        .unwrap();
    assert_eq!(policy.public_syncs.len(), 1);
}

#[tokio::test]
async fn paket_b_blocks_retirement_on_507_then_retires_after_two_independent_uploads_with_guardian_no_deadlock(
) {
    use crate::models::recovery::{
        GuardianAssignmentRecord, GuardianAssignmentStatus, RecoveryOwnerState,
    };

    let pw = "TestPassword123!";
    let (_dir, state, my_ed_sk, master_seed) = setup_paket_b_wallet("pb_507_and_retire", pw);
    let f1 = start_private_mock_sync("f1", 0x21, &my_ed_sk, None).await;
    let f2 = start_private_mock_sync("f2", 0x22, &my_ed_sk, None).await;
    let (starter, starter_stored, starter_pk) =
        start_public_mock_sync("starter", 0x94, &master_seed, true).await;

    // Seed a confirmed guardian to verify locator enqueue completes without deadlocking on backup_op_lock.
    {
        let owner_did = state
            .service
            .lock()
            .unwrap()
            .with_wallet(|w| w.get_user_id().to_string())
            .unwrap();
        let bob_did = human_money_core::crypto::create_user_id(
            &ed25519_dalek::SigningKey::from_bytes(&[0xBB; 32]).verifying_key(),
        )
        .unwrap();
        let owner_state = RecoveryOwnerState {
            rotation_epoch: 1,
            threshold_m: 1,
            question_ids: [1, 2, 3],
            guardians: vec![GuardianAssignmentRecord {
                user_id: bob_did,
                display_name: "Bob".into(),
                share_index: 1,
                status: GuardianAssignmentStatus::Confirmed {
                    acked_at: 1_760_000_000,
                },
                assigned_at: 1_760_000_000,
                sealed_entry: humoco_market::GuardianVaultEntry {
                    owner_did,
                    owner_display_name: "Alice".into(),
                    rotation_epoch: 1,
                    threshold_m: 1,
                    total_n: 1,
                    share: humoco_market::ShamirShare {
                        index: 1,
                        y: [0x11; 32],
                    },
                    share_commitments: vec![[0x22; 16]],
                    r_enc: vec![0x44; 32],
                    kdf_params: humoco_market::RecoveryKdfParams {
                        m_kib: 1024,
                        t_cost: 1,
                        p_cost: 1,
                        salt: [0x55; 16],
                    },
                    question_ids: [1, 2, 3],
                    owner_sig: [0x66; 64],
                    backup_sync_descriptors: Vec::new(),
                    updated_at: 1_760_000_000,
                },
            }],
            ..Default::default()
        };
        let mut s = state.service.lock().unwrap();
        crate::state::save_store(
            &mut s,
            crate::state::STORE_RECOVERY_OWNER,
            &owner_state,
            Some(pw),
        )
        .unwrap();
        state
            .mutate_security_policy(&mut s, Some(pw), |p| {
                p.sync_backup_enabled = true;
                p.market_selected_syncs = vec![to_contact_desc(&f1), to_contact_desc(&f2)];
                p.public_syncs = vec![starter_stored.clone()];
            })
            .unwrap();
    }

    // Phase 1: f2 fails PUT backup with 507 => starter must NOT retire; starter receives backup
    f2.server
        .fail_put_channels
        .lock()
        .unwrap()
        .insert("backup".into(), 507);
    let r1 = super::sync_backup_with_standards_impl(Some(pw.into()), None, HashMap::new(), &state)
        .await
        .unwrap();
    assert_eq!(
        r1.uploaded_to, 1,
        "only f1 succeeded; errors: {:?}",
        r1.errors
    );
    assert!(
        state
            .get_or_load_security_policy(&mut state.service.lock().unwrap(), Some(pw))
            .unwrap()
            .public_syncs
            .len()
            == 1
    );

    // Phase 2: f2 recovers from 507; now both private mirrors upload cleanly and starter retires.
    f2.server.fail_put_channels.lock().unwrap().clear();
    state.update_sync_quota_exceeded(&f2.write_url, "backup", false);
    starter
        .server
        .slots
        .lock()
        .unwrap()
        .insert(format!("{starter_pk}.card"), b"starter-card".to_vec());
    let reqs_before = *starter.server.request_count.lock().unwrap();

    let r2 = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        super::sync_backup_with_standards_impl(Some(pw.into()), None, HashMap::new(), &state),
    )
    .await
    .expect("starter retirement with guardians must not deadlock")
    .unwrap();
    assert_eq!(
        r2.uploaded_to, 2,
        "both f1 and f2 must upload cleanly: {:?}",
        r2.errors
    );

    // Starter must have been skipped during backup probe/upload (only 1 DELETE ?account request!)
    let reqs_after = *starter.server.request_count.lock().unwrap();
    assert_eq!(
        reqs_after - reqs_before,
        1,
        "starter should only receive DELETE ?account, zero HEAD/PUT"
    );
    assert!(
        !starter
            .server
            .slots
            .lock()
            .unwrap()
            .contains_key(&format!("{starter_pk}.card")),
        "DELETE ?account must wipe starter slots"
    );

    let mut s = state.service.lock().unwrap();
    assert!(state
        .get_or_load_security_policy(&mut s, Some(pw))
        .unwrap()
        .public_syncs
        .is_empty());
    let ps = crate::services::post_service::load_post_state_with_service(&mut s, Some(pw)).unwrap();
    assert_eq!(
        ps.outbox_entries.len(),
        1,
        "guardian locator update must be enqueued after starter retirement"
    );
}

#[tokio::test]
async fn paket_b_offline_starter_still_retires_locally_and_pinned_or_community_stay() {
    let pw = "TestPassword123!";
    let (_dir, state, my_ed_sk, master_seed) = setup_paket_b_wallet("pb_offline_and_pinned", pw);
    let f1 = start_private_mock_sync("f1", 0x31, &my_ed_sk, None).await;
    let f2 = start_private_mock_sync("f2", 0x32, &my_ed_sk, None).await;
    let (mut offline_starter, offline_stored, _) =
        start_public_mock_sync("off_starter", 0x95, &master_seed, true).await;
    let (_pinned_starter, pinned_stored, _) =
        start_public_mock_sync("pin_starter", 0x96, &master_seed, true).await;
    let (_community, community_stored, _) =
        start_public_mock_sync("comm", 0x97, &master_seed, false).await;

    {
        let mut s = state.service.lock().unwrap();
        state
            .mutate_security_policy(&mut s, Some(pw), |p| {
                p.sync_backup_enabled = true;
                p.market_selected_syncs = vec![to_contact_desc(&f1), to_contact_desc(&f2)];
                p.public_syncs = vec![
                    offline_stored.clone(),
                    pinned_stored.clone(),
                    community_stored.clone(),
                ];
                p.sync_priority_urls = vec![pinned_stored.write_url.clone()];
            })
            .unwrap();
    }

    // Shut down offline starter before backup sync
    offline_starter
        .server
        ._shutdown_tx
        .take()
        .expect("starter shutdown channel must exist")
        .send(())
        .expect("shutdown signal must send");

    let res = super::sync_backup_with_standards_impl(Some(pw.into()), None, HashMap::new(), &state)
        .await
        .unwrap();
    assert!(res.uploaded_to >= 2, "errors: {:?}", res.errors);

    let policy = state
        .get_or_load_security_policy(&mut state.service.lock().unwrap(), Some(pw))
        .unwrap();
    let remaining_urls: Vec<&str> = policy
        .public_syncs
        .iter()
        .map(|d| d.write_url.as_str())
        .collect();
    assert!(
        !remaining_urls.contains(&offline_stored.write_url.as_str()),
        "offline unpinned starter must still be removed locally"
    );
    assert!(
        remaining_urls.contains(&pinned_stored.write_url.as_str()),
        "manually pinned starter must never be auto-deleted"
    );
    assert!(
        remaining_urls.contains(&community_stored.write_url.as_str()),
        "regular community public sync (is_starter_sync=false) must never be auto-deleted"
    );
}

#[tokio::test]
async fn paket_b_recovery_descriptors_cap_at_max_recovery_sync_descriptors() {
    let pw = "TestPassword123!";
    let (_dir, state, my_ed_sk, _) = setup_paket_b_wallet("pb_recovery_cap8", pw);
    let mut selected = Vec::new();
    let mut _servers = Vec::new();
    for i in 0..9u8 {
        let srv = start_private_mock_sync(&format!("r{i}"), 0x41 + i, &my_ed_sk, None).await;
        selected.push(to_contact_desc(&srv));
        _servers.push(srv);
    }

    {
        let mut s = state.service.lock().unwrap();
        state
            .mutate_security_policy(&mut s, Some(pw), |p| {
                p.market_selected_syncs = selected;
            })
            .unwrap();
    }

    let kit =
        crate::services::recovery_service::export_profile_mnemonic_impl(pw.to_string(), &state)
            .unwrap()
            .expect("kit must export");
    assert_eq!(
        kit.sync_urls.len(),
        humoco_market::MAX_RECOVERY_SYNC_DESCRIPTORS
    );
}

#[tokio::test]
async fn paket_b_does_not_retire_starter_when_mirror_fails_inspection() {
    let pw = "TestPassword123!";
    let (_dir, state, my_ed_sk, master_seed) = setup_paket_b_wallet("pb_inspect_skip_keep", pw);
    let f1 = start_private_mock_sync("f1_insp", 0x51, &my_ed_sk, None).await;
    let f2 = start_private_mock_sync("f2_insp", 0x52, &my_ed_sk, None).await;
    let (_starter, starter_stored, _starter_pk) =
        start_public_mock_sync("starter_insp", 0x97, &master_seed, true).await;

    {
        let mut s = state.service.lock().unwrap();
        state
            .mutate_security_policy(&mut s, Some(pw), |p| {
                p.sync_backup_enabled = true;
                p.market_selected_syncs = vec![to_contact_desc(&f1), to_contact_desc(&f2)];
                p.public_syncs = vec![starter_stored.clone()];
            })
            .unwrap();
    }

    // Run 1: f1 fails PUT 507 so f2 records matching (epoch, tx_nonce) while starter remains.
    f1.server
        .fail_put_channels
        .lock()
        .unwrap()
        .insert("backup".into(), 507);
    let r1 = super::sync_backup_with_standards_impl(Some(pw.into()), None, HashMap::new(), &state)
        .await
        .unwrap();
    assert_eq!(
        r1.uploaded_to, 1,
        "only f2 uploaded in Run 1; errors: {:?}",
        r1.errors
    );
    f1.server.fail_put_channels.lock().unwrap().clear();
    state.update_sync_quota_exceeded(&f1.write_url, "backup", false);

    // Force remote inspection on f2 without altering its local (epoch, tx_nonce) mirror entry,
    // and make GET backup fail with HTTP 500 so f2 lands in inspection.skip_urls.
    {
        let norm_f2 = crate::services::sync_endpoints::normalize_sync_url(&f2.write_url);
        let mut s = state.service.lock().unwrap();
        let mut st: crate::state::StoredBackupSyncState = crate::state::load_store_or_default(
            &mut s,
            crate::state::STORE_BACKUP_SYNC_STATE,
            Some(pw),
        )
        .unwrap();
        let entry = st.mirrors_by_write_url.get_mut(&norm_f2).unwrap();
        entry.base_slot_etag = Some("stale-mismatch-etag".to_string());
        crate::state::save_store(&mut s, crate::state::STORE_BACKUP_SYNC_STATE, &st, Some(pw))
            .unwrap();
    }
    f2.server
        .fail_get_channels
        .lock()
        .unwrap()
        .insert("backup".into(), 500);

    // Run 2: f1 uploads cleanly while f2 fails inspection; starter MUST NOT be retired.
    let r2 = super::sync_backup_with_standards_impl(Some(pw.into()), None, HashMap::new(), &state)
        .await
        .unwrap();
    assert_eq!(
        r2.uploaded_to, 1,
        "only f1 uploaded; errors: {:?}",
        r2.errors
    );
    assert!(
        r2.errors
            .iter()
            .any(|e| e.contains("Inspection skipped") && e.contains("500")),
        "expected f2 inspection failure in errors: {:?}",
        r2.errors
    );
    {
        let mut s = state.service.lock().unwrap();
        let pol = state.load_security_policy(&mut s, Some(pw)).unwrap();
        assert_eq!(
            pol.public_syncs.len(),
            1,
            "unpinned starter must NOT retire while second private mirror failed inspection"
        );
    }
}

#[tokio::test]
async fn paket_b_quota_exceeded_helper_rejects_empty_and_matches_case_insensitively() {
    let pw = "TestPassword123!";
    let (_dir, state, _my_ed_sk, _master_seed) = setup_paket_b_wallet("pb_quota_helper", pw);
    let url = "https://sync.example.org/sync.php";

    assert!(!state.is_sync_channel_quota_exceeded("", &["backup"]));
    assert!(!state.is_sync_channel_quota_exceeded(url, &[]));

    state.update_sync_quota_exceeded(url, "backup", true);
    assert!(state.is_sync_channel_quota_exceeded(url, &["wot", "  BACKUP "]));
    assert!(!state.is_sync_channel_quota_exceeded(url, &["wot", ""]));
}

#[tokio::test]
async fn plan08_delta_backup_survives_65_delta_cycles_and_256_seal_commits() {
    use crate::test_support::ALICE_PHRASE;
    use rand::{rngs::OsRng, RngCore};

    let password = "TestPassword123!";
    let h = setup_base_delta_mirror_harness("plan08_65_delta_cycles", password).await;
    {
        let mut limits = h.server.channel_max_bytes.lock().unwrap();
        limits.insert("backup".to_string(), 5 * 1024 * 1024);
        limits.insert("backup_delta".to_string(), 524_288);
    }
    h.state
        .service
        .lock()
        .unwrap()
        .unlock_session(password, 3600)
        .unwrap();

    let mut big_random = vec![0u8; 500 * 1024];
    OsRng.fill_bytes(&mut big_random);
    {
        let mut s = h.state.service.lock().unwrap();
        s.save_blob(
            crate::state::StorageTier::Sealed,
            "big_blob",
            &big_random,
            None,
        )
        .unwrap();
    }

    let res_base = super::sync_backup_with_standards_impl(None, None, HashMap::new(), &h.state)
        .await
        .unwrap();
    assert_eq!(res_base.uploaded_to, 1, "errors: {:?}", res_base.errors);
    assert!(
        res_base.padded_bytes >= 262_144,
        "base padded_bytes={}",
        res_base.padded_bytes
    );
    let base_etag_initial = h
        .server
        .etags
        .lock()
        .unwrap()
        .get(&h.base_slot_key)
        .cloned();
    let base_nonce = h
        .state
        .service
        .lock()
        .unwrap()
        .get_current_seal()
        .unwrap()
        .unwrap()
        .payload
        .tx_nonce;

    let mut base_rollover_count = 0u64;
    let mut prev_base_etag = base_etag_initial.clone();
    let mut last_rollover_nonce = base_nonce;
    for cycle in 0..66u64 {
        {
            let mut s = h.state.service.lock().unwrap();
            for step in 0..4u64 {
                let payload = format!("cycle-{cycle}-step-{step}");
                s.save_blob(
                    crate::state::StorageTier::Sealed,
                    "idle_ping_blob",
                    payload.as_bytes(),
                    None,
                )
                .unwrap();
            }
        }
        let cur_nonce = h
            .state
            .service
            .lock()
            .unwrap()
            .get_current_seal()
            .unwrap()
            .unwrap()
            .payload
            .tx_nonce;
        let res = super::sync_backup_with_standards_impl(None, None, HashMap::new(), &h.state)
            .await
            .unwrap_or_else(|e| panic!("cycle {cycle} failed (base_nonce={base_nonce}): {e:?}"));
        assert_eq!(res.uploaded_to, 1, "cycle {cycle} errors: {:?}", res.errors);
        let cur_base_etag = h
            .server
            .etags
            .lock()
            .unwrap()
            .get(&h.base_slot_key)
            .cloned();
        if cur_base_etag != prev_base_etag {
            base_rollover_count += 1;
            prev_base_etag = cur_base_etag;
            last_rollover_nonce = cur_nonce;
        } else {
            assert!(
                cur_nonce - last_rollover_nonce < super::sync_upload::BACKUP_DELTA_MAX_SEAL_GAP,
                "cycle {cycle} (gap={}) must have triggered base rollover before reaching 192",
                cur_nonce - last_rollover_nonce
            );
        }
    }
    assert_eq!(
        base_rollover_count, 1,
        "expected exactly 1 deterministic base rollover within 66 cycles (> 256 seal commits)"
    );

    let fetch_client = crate::sync_client::create_sync_http_client();
    let master_seed = {
        let s = h.state.service.lock().unwrap();
        s.with_wallet_and_identity(|_w, id| id.signing_key.to_bytes())
            .unwrap()
    };
    let merged_container = match super::fetch_and_merge_backup_slot_strict(
        &fetch_client,
        &h.read_url,
        &h.stealth_pk,
        &master_seed,
        None,
    )
    .await
    {
        super::RemoteBackupFetchOutcome::Ready(c) => c,
        other => panic!(
            "merged backup container must be fetched cleanly: {:?}",
            match other {
                super::RemoteBackupFetchOutcome::Ready(_) => "Ready".to_string(),
                super::RemoteBackupFetchOutcome::BaseReadyWithUnreadableDelta {
                    delta_error,
                    ..
                } => delta_error,
                super::RemoteBackupFetchOutcome::NotFound => "NotFound".to_string(),
                super::RemoteBackupFetchOutcome::UnsupportedFutureFormat(m)
                | super::RemoteBackupFetchOutcome::UnreadableLegacyOrCorrupt(m)
                | super::RemoteBackupFetchOutcome::TransientFailure(m) => m,
            }
        ),
    };
    let merged_bytes = serde_json::to_vec(&merged_container).unwrap();
    let staged_file = h.base_dir_path.join("plan08_merged_restore.hmcbackup");
    crate::services::fs_helpers::write_file_atomic(&staged_file, &merged_bytes).unwrap();

    let restored_wallet_dir = h.base_dir_path.join("restored_wallet");
    let mut restored_service = AppService::new(&restored_wallet_dir).unwrap();
    let restore_creds = BackupRestoreCredentials::Mnemonic {
        phrase: ALICE_PHRASE,
        passphrase: None,
        language: human_money_core::MnemonicLanguage::English,
    };
    let (outcome, _, _) = super::restore_backup_impl(
        &staged_file,
        restore_creds,
        password,
        "device-restored".to_string(),
        &mut restored_service,
    )
    .unwrap();
    let mut verify_service = AppService::new(&restored_wallet_dir).unwrap();
    verify_service
        .login(
            &outcome.folder_name,
            password,
            false,
            "device-restored".to_string(),
        )
        .unwrap();
    assert_eq!(
        verify_service
            .load_blob(
                crate::state::StorageTier::Sealed,
                "big_blob",
                Some(password)
            )
            .unwrap(),
        big_random
    );
    assert_eq!(
        verify_service
            .load_blob(
                crate::state::StorageTier::Sealed,
                "idle_ping_blob",
                Some(password)
            )
            .unwrap(),
        b"cycle-65-step-3"
    );
}

#[tokio::test]
async fn plan08_unauthorized_backup_target_reports_not_configured_and_resets_when_authorized() {
    use crate::test_support::{create_test_state, setup_test_app, MockSyncServer, ALICE_PHRASE};

    let password = "TestPassword123!";
    let base_dir = temp_test_dir("plan08_unauth_backup_status");
    let mut service = setup_test_app(&base_dir.join("wallet"), "Alice", ALICE_PHRASE, password);
    service.unlock_session(password, 3600).unwrap();
    let state = create_test_state(service);

    let (_admin_sk, admin_vk, _) = humoco_market::derive_drop_admin_keypair(&[0x42u8; 32], 0);
    let drop_pub = hex::encode(admin_vk.to_bytes());
    let server = MockSyncServer::start("alice_unauth".to_string(), drop_pub.clone()).await;

    let stealth_pk = {
        let s = state.service.lock().unwrap();
        let my_ed_sk = s
            .with_wallet_and_identity(|_w, id| id.signing_key.clone())
            .unwrap();
        humoco_market::derive_member_stealth_pubkey(&my_ed_sk, &drop_pub).unwrap()
    };
    // Member is authorized for "card" ONLY, NOT for "backup".
    server
        .channel_members
        .lock()
        .unwrap()
        .insert("card".to_string(), vec![stealth_pk.clone()]);
    server
        .channel_members
        .lock()
        .unwrap()
        .insert("backup".to_string(), vec![]);

    let write_url = format!("{}/sync.php", server.base_url);
    let read_url = format!("{}/alice_unauth", server.base_url);
    {
        let mut s = state.service.lock().unwrap();
        state
            .mutate_security_policy(&mut s, Some(password), |policy| {
                policy.sync_backup_enabled = true;
                policy.market_selected_syncs = vec![crate::models::FrontendSyncDescriptor {
                    write_url,
                    read_url,
                    drop_pub,
                    status: "active".to_string(),
                    ..Default::default()
                }];
            })
            .unwrap();
    }

    let res_unauth = super::sync_backup_with_standards_impl(
        Some(password.to_string()),
        None,
        HashMap::new(),
        &state,
    )
    .await
    .unwrap();
    assert_eq!(res_unauth.authorized_targets, 0);
    assert!(res_unauth.errors.is_empty());
    assert!(state.is_sync_backup_all_targets_unauthorized());
    let dto_unauth = super::get_backup_status_impl(&state).unwrap();
    assert!(!dto_unauth.has_authorized_sync_backup_target);
    assert_eq!(dto_unauth.status, "notConfigured");

    // Once the sync operator enables Hop-2 backup (adds stealth_pk to "backup"), next run resets flag to "ok".
    server
        .channel_members
        .lock()
        .unwrap()
        .insert("backup".to_string(), vec![stealth_pk]);
    let res_auth = super::sync_backup_with_standards_impl(
        Some(password.to_string()),
        None,
        HashMap::new(),
        &state,
    )
    .await
    .unwrap();
    assert_eq!(
        res_auth.authorized_targets, 1,
        "errors: {:?}",
        res_auth.errors
    );
    assert_eq!(res_auth.uploaded_to, 1, "errors: {:?}", res_auth.errors);
    assert!(!state.is_sync_backup_all_targets_unauthorized());
    let dto_ok = super::get_backup_status_impl(&state).unwrap();
    assert!(dto_ok.has_authorized_sync_backup_target);
    assert_eq!(dto_ok.status, "ok");
}

#[tokio::test]
async fn plan08_fast_path_rejects_local_disk_rollback_despite_matching_server_etags() {
    use crate::test_support::{create_test_state, setup_test_app, ALICE_PHRASE};

    let password = "TestPassword123!";
    let base_dir = temp_test_dir("plan08_fast_path_rollback");
    let wallet_a_dir = base_dir.join("wallet_a");
    let wallet_rollback_dir = base_dir.join("wallet_rollback");

    let service_a = setup_test_app(&wallet_a_dir, "Alice", ALICE_PHRASE, password);
    let state_a = create_test_state(service_a);
    let server = setup_authorized_backup_mirror(&state_a, password).await;

    let res1 = super::sync_backup_with_standards_impl(
        Some(password.to_string()),
        None,
        HashMap::new(),
        &state_a,
    )
    .await
    .unwrap();
    assert_eq!(res1.uploaded_to, 1);

    // Snapshot wallet_a at lower tx_nonce BEFORE advancing
    copy_dir_recursive_for_test(&wallet_a_dir, &wallet_rollback_dir);

    {
        let mut s = state_a.service.lock().unwrap();
        s.save_blob(
            crate::state::StorageTier::Sealed,
            "step_after_snapshot",
            b"newer-data",
            Some(password),
        )
        .unwrap();
    }
    let res2 = super::sync_backup_with_standards_impl(
        Some(password.to_string()),
        None,
        HashMap::new(),
        &state_a,
    )
    .await
    .unwrap();
    assert_eq!(res2.uploaded_to, 1);
    let server_slots_before = server.slots.lock().unwrap().clone();
    let server_etags_before = server.etags.lock().unwrap().clone();

    // Simulate a partial disk rollback where DeviceState backup_sync_state STILL holds the newer
    // ETags & last_synced_tx_nonce, while L1/seal on disk was rolled back to the earlier snapshot.
    let newer_backup_sync_state = {
        let mut s = state_a.service.lock().unwrap();
        crate::state::load_store_or_default::<crate::state::StoredBackupSyncState>(
            &mut s,
            crate::state::STORE_BACKUP_SYNC_STATE,
            Some(password),
        )
        .unwrap()
    };

    let mut svc_rb = AppService::new(&wallet_rollback_dir).unwrap();
    let profiles_rb = svc_rb.list_profiles().unwrap();
    svc_rb
        .login(
            &profiles_rb[0].folder_name,
            password,
            false,
            "device-drops-test".to_string(),
        )
        .unwrap();
    let state_rb = create_test_state(svc_rb);
    {
        let mut s = state_rb.service.lock().unwrap();
        crate::state::save_store(
            &mut s,
            crate::state::STORE_BACKUP_SYNC_STATE,
            &newer_backup_sync_state,
            Some(password),
        )
        .unwrap();
    }

    let res_rb = super::sync_backup_with_standards_impl(
        Some(password.to_string()),
        None,
        HashMap::new(),
        &state_rb,
    )
    .await
    .unwrap();
    assert_eq!(res_rb.uploaded_to, 0);
    assert_eq!(*server.slots.lock().unwrap(), server_slots_before);
    assert_eq!(*server.etags.lock().unwrap(), server_etags_before);
    let lc_rb = state_rb
        .get_or_load_internal_lifecycle_locked(Some(password))
        .unwrap();
    assert_eq!(
        lc_rb.wallet_sync_alert.as_ref().map(|a| a.kind.as_str()),
        Some("stale_local_backup"),
        "rolled-back local seal with matching server ETags must bypass fast-path and flag stale_local_backup"
    );
}

#[tokio::test]
async fn plan08_legacy_backup_state_without_base_seal_coords_self_heals_with_fresh_base() {
    use rand::{rngs::OsRng, RngCore};

    let password = "TestPassword123!";
    let h = setup_base_delta_mirror_harness("plan08_self_heal_legacy", password).await;
    {
        let mut limits = h.server.channel_max_bytes.lock().unwrap();
        limits.insert("backup".to_string(), 5 * 1024 * 1024);
        limits.insert("backup_delta".to_string(), 524_288);
    }
    h.state
        .service
        .lock()
        .unwrap()
        .unlock_session(password, 3600)
        .unwrap();

    let mut big_random = vec![0u8; 300 * 1024];
    OsRng.fill_bytes(&mut big_random);
    {
        let mut s = h.state.service.lock().unwrap();
        s.save_blob(
            crate::state::StorageTier::Sealed,
            "big_blob",
            &big_random,
            None,
        )
        .unwrap();
    }
    let res1 = super::sync_backup_with_standards_impl(None, None, HashMap::new(), &h.state)
        .await
        .unwrap();
    assert_eq!(res1.uploaded_to, 1);
    let etag1 = h
        .server
        .etags
        .lock()
        .unwrap()
        .get(&h.base_slot_key)
        .cloned();

    // Simulate a pre-PLAN-08 StoredBackupSyncState missing base_seal_epoch/base_seal_tx_nonce
    // plus an ancient base_manifest_bytes that would fail monotonicity if delta were attempted.
    {
        let mut s = h.state.service.lock().unwrap();
        let mut st: crate::state::StoredBackupSyncState = crate::state::load_store_or_default(
            &mut s,
            crate::state::STORE_BACKUP_SYNC_STATE,
            None,
        )
        .unwrap();
        st.base_seal_epoch = None;
        st.base_seal_tx_nonce = None;
        crate::state::save_store(&mut s, crate::state::STORE_BACKUP_SYNC_STATE, &st, None).unwrap();
        s.save_blob(
            crate::state::StorageTier::Sealed,
            "after_legacy",
            b"v2",
            None,
        )
        .unwrap();
    }

    let res2 = super::sync_backup_with_standards_impl(None, None, HashMap::new(), &h.state)
        .await
        .expect("legacy state with None base_seal_* must heal via fresh base without monotonicity error");
    assert_eq!(res2.uploaded_to, 1, "errors: {:?}", res2.errors);
    let etag2 = h
        .server
        .etags
        .lock()
        .unwrap()
        .get(&h.base_slot_key)
        .cloned();
    assert_ne!(etag2, etag1, "self-heal must upload a fresh base backup");

    let repaired_state = {
        let mut s = h.state.service.lock().unwrap();
        crate::state::load_store_or_default::<crate::state::StoredBackupSyncState>(
            &mut s,
            crate::state::STORE_BACKUP_SYNC_STATE,
            None,
        )
        .unwrap()
    };
    let cur_seal = {
        let s = h.state.service.lock().unwrap();
        s.get_current_seal().unwrap().unwrap()
    };
    assert_eq!(repaired_state.base_seal_epoch, Some(cur_seal.payload.epoch));
    assert_eq!(
        repaired_state.base_seal_tx_nonce,
        Some(cur_seal.payload.tx_nonce)
    );
}

async fn spawn_mock_info_server(
    drop_pub: String,
    delegation: Option<crate::sync_client::SyncLockDelegationDto>,
) -> (String, String, tokio::task::JoinHandle<()>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let write_url = format!("http://127.0.0.1:{port}/sync.php");
    let read_url = format!("http://127.0.0.1:{port}/d");
    let lock_json = delegation.map(|del| {
        serde_json::json!({
            "lock_pub": del.lock_pub,
            "delegation": del,
            "max_retention_quarter": 8200,
            "max_inodes": 50000,
            "used_inodes": 0,
            "inode_warning": false,
            "pow_base_bits": 0,
            "allow_pow_tickets": false,
            "ticket_pow_bits": 0,
        })
    });
    let body = serde_json::json!({
        "drop_pub": drop_pub,
        "read_url": read_url,
        "channels": ["card", "wot", "backup", "post"],
        "lock": lock_json,
    })
    .to_string();
    let srv = tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).await.unwrap_or(0);
            if n == 0 {
                continue;
            }
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",
                body.len(),
                body
            );
            stream
                .write_all(resp.as_bytes())
                .await
                .expect("write mock info response");
        }
    });
    (write_url, read_url, srv)
}

#[tokio::test]
async fn restore_resolved_sync_targets_rejects_unauthenticated_info_only_target() {
    let dir = temp_test_dir("restore_unauth_target");
    let pw = "TestPassword123!";
    let svc = setup_test_app(&dir, "Alice", pw);
    let state = crate::test_support::create_test_state(svc);
    let admin_sk = ed25519_dalek::SigningKey::from_bytes(&[0x61; 32]);
    let dp = hex::encode(admin_sk.verifying_key().as_bytes());
    let (new_w, new_r, srv) = spawn_mock_info_server(dp.clone(), None).await;
    let old_w = "http://127.0.0.1:1/old/sync.php".to_string();
    let old_r = "http://127.0.0.1:1/old/d".to_string();
    let session = {
        let mut s = state.lock_service().unwrap();
        let pol = crate::settings::SecurityPolicy {
            market_selected_syncs: vec![crate::models::FrontendSyncDescriptor {
                write_url: old_w.clone(),
                read_url: old_r,
                drop_pub: dp.clone(),
                status: "active".to_string(),
                ..Default::default()
            }],
            ..Default::default()
        };
        state.save_security_policy(&mut s, pol, Some(pw)).unwrap();
        state.session_token_for_service(&s).unwrap()
    };
    super::restore::apply_verified_resolved_sync_targets_before_reconcile(
        &state,
        &session,
        pw,
        &[crate::models::ResolvedSyncTargetDto {
            drop_pub: dp,
            write_url: new_w,
            read_url: new_r,
            register_url: None,
        }],
    )
    .await;
    let mut s = state.lock_service().unwrap();
    let after = state.get_or_load_security_policy(&mut s, Some(pw)).unwrap();
    assert_eq!(after.market_selected_syncs[0].write_url, old_w);
    srv.abort();
}

#[tokio::test]
async fn restore_resolved_sync_targets_applies_batch_with_signed_lock_delegation() {
    let dir = temp_test_dir("restore_signed_batch");
    let pw = "TestPassword123!";
    let svc = setup_test_app(&dir, "Alice", pw);
    let state = crate::test_support::create_test_state(svc);
    let admin1 = ed25519_dalek::SigningKey::from_bytes(&[0x62; 32]);
    let admin2 = ed25519_dalek::SigningKey::from_bytes(&[0x63; 32]);
    let lock1 = ed25519_dalek::SigningKey::from_bytes(&[0x64; 32])
        .verifying_key()
        .to_bytes();
    let lock2 = ed25519_dalek::SigningKey::from_bytes(&[0x65; 32])
        .verifying_key()
        .to_bytes();
    let dp1 = hex::encode(admin1.verifying_key().as_bytes());
    let dp2 = hex::encode(admin2.verifying_key().as_bytes());
    let l1 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let l2 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let p1 = l1.local_addr().unwrap().port();
    let p2 = l2.local_addr().unwrap().port();
    drop((l1, l2));
    let w1 = format!("http://127.0.0.1:{p1}/sync.php");
    let r1 = format!("http://127.0.0.1:{p1}/d");
    let w2 = format!("http://127.0.0.1:{p2}/sync.php");
    let r2 = format!("http://127.0.0.1:{p2}/d");
    let del1 = crate::sync_client::signed_lock_delegation_dto_for_test(
        &admin1,
        lock1,
        &w1,
        &r1,
        1_760_000_000,
    );
    let del2 = crate::sync_client::signed_lock_delegation_dto_for_test(
        &admin2,
        lock2,
        &w2,
        &r2,
        1_760_000_000,
    );
    let (new_w1, new_r1, srv1) = spawn_mock_info_server_bound(p1, dp1.clone(), Some(del1)).await;
    let (new_w2, new_r2, srv2) = spawn_mock_info_server_bound(p2, dp2.clone(), Some(del2)).await;
    let session = {
        let mut s = state.lock_service().unwrap();
        let pol = crate::settings::SecurityPolicy {
            market_selected_syncs: vec![
                crate::models::FrontendSyncDescriptor {
                    write_url: "https://old1.example/sync.php".to_string(),
                    read_url: "https://old1.example/d".to_string(),
                    drop_pub: dp1.clone(),
                    status: "active".to_string(),
                    ..Default::default()
                },
                crate::models::FrontendSyncDescriptor {
                    write_url: "https://old2.example/sync.php".to_string(),
                    read_url: "https://old2.example/d".to_string(),
                    drop_pub: dp2.clone(),
                    status: "active".to_string(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        state.save_security_policy(&mut s, pol, Some(pw)).unwrap();
        state.session_token_for_service(&s).unwrap()
    };
    super::restore::apply_verified_resolved_sync_targets_before_reconcile(
        &state,
        &session,
        pw,
        &[
            crate::models::ResolvedSyncTargetDto {
                drop_pub: dp1,
                write_url: new_w1.clone(),
                read_url: new_r1,
                register_url: None,
            },
            crate::models::ResolvedSyncTargetDto {
                drop_pub: dp2,
                write_url: new_w2.clone(),
                read_url: new_r2,
                register_url: None,
            },
        ],
    )
    .await;
    let mut s = state.lock_service().unwrap();
    let after = state.get_or_load_security_policy(&mut s, Some(pw)).unwrap();
    assert_eq!(after.market_selected_syncs[0].write_url, new_w1);
    assert_eq!(after.market_selected_syncs[1].write_url, new_w2);
    srv1.abort();
    srv2.abort();
}

async fn spawn_mock_info_server_bound(
    port: u16,
    drop_pub: String,
    delegation: Option<crate::sync_client::SyncLockDelegationDto>,
) -> (String, String, tokio::task::JoinHandle<()>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port))
        .await
        .unwrap();
    let write_url = format!("http://127.0.0.1:{port}/sync.php");
    let read_url = format!("http://127.0.0.1:{port}/d");
    let lock_json = delegation.map(|del| {
        serde_json::json!({
            "lock_pub": del.lock_pub,
            "delegation": del,
            "max_retention_quarter": 8200,
            "max_inodes": 50000,
            "used_inodes": 0,
            "inode_warning": false,
            "pow_base_bits": 0,
            "allow_pow_tickets": false,
            "ticket_pow_bits": 0,
        })
    });
    let body = serde_json::json!({
        "drop_pub": drop_pub,
        "read_url": read_url,
        "channels": ["card", "wot", "backup", "post"],
        "lock": lock_json,
    })
    .to_string();
    let srv = tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).await.unwrap_or(0);
            if n == 0 {
                continue;
            }
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",
                body.len(),
                body
            );
            stream
                .write_all(resp.as_bytes())
                .await
                .expect("write mock info response");
        }
    });
    (write_url, read_url, srv)
}

#[tokio::test]
async fn probe_sync_backup_returns_unreachable_on_partial_outage_instead_of_not_found() {
    use crate::test_support::{
        create_test_state, setup_test_app as setup_sync_test_app, MockSyncServer, ALICE_PHRASE,
    };

    let base_dir = temp_test_dir("probe_partial_outage");
    let wallet_dir = base_dir.join("wallet");
    let tmp_restore_dir = base_dir.join("tmp_restore");
    let password = "TestPassword123!";
    let service = setup_sync_test_app(&wallet_dir, "Alice", ALICE_PHRASE, password);
    let state = create_test_state(service);

    let (_admin_sk, admin_vk, _) = humoco_market::derive_drop_admin_keypair(&[0x44u8; 32], 0);
    let drop_pub = hex::encode(admin_vk.to_bytes());
    let empty_server = MockSyncServer::start("empty_srv".to_string(), drop_pub).await;
    let empty_write_url = format!("{}/sync.php", empty_server.base_url);

    // Reserve an unused loopback port by binding and dropping immediately.
    let dead_port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let dead_write_url = format!("http://127.0.0.1:{}/sync.php", dead_port);

    // Positive control: single reachable empty server alone reports "not_found"
    let single_res = super::probe_sync_backup_impl(
        vec![empty_write_url.clone()],
        ALICE_PHRASE.to_string(),
        None,
        Some(MnemonicLanguage::English),
        &wallet_dir,
        &tmp_restore_dir,
        &state,
    )
    .await
    .unwrap();
    assert_eq!(single_res.status, "not_found");

    // Partial outage: one empty reachable + one unreachable must report "unreachable"
    let partial_res = super::probe_sync_backup_impl(
        vec![empty_write_url, dead_write_url.clone()],
        ALICE_PHRASE.to_string(),
        None,
        Some(MnemonicLanguage::English),
        &wallet_dir,
        &tmp_restore_dir,
        &state,
    )
    .await
    .unwrap();
    assert_eq!(partial_res.status, "unreachable");
    let err = partial_res
        .error
        .expect("unreachable partial outage must carry error details");
    assert!(
        err.contains(&dead_write_url),
        "error must identify unreachable endpoint, got: {}",
        err
    );
}

#[tokio::test]
async fn probe_sync_backup_expands_json_sync_list_and_finds_backup() {
    use crate::test_support::{
        create_test_state, setup_test_app as setup_sync_test_app, MockSyncServer, ALICE_PHRASE,
    };
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let base_dir = temp_test_dir("probe_json_list_expand");
    let wallet_dir = base_dir.join("wallet");
    let tmp_restore_dir = base_dir.join("tmp_restore");
    let password = "TestPassword123!";
    let service = setup_sync_test_app(&wallet_dir, "Alice", ALICE_PHRASE, password);
    let state = create_test_state(service);

    let (_admin_sk, admin_vk, _) = humoco_market::derive_drop_admin_keypair(&[0x66u8; 32], 0);
    let drop_pub = hex::encode(admin_vk.to_bytes());
    let server = MockSyncServer::start("alice_list_probe".to_string(), drop_pub.clone()).await;

    let stealth_pk = {
        let s = state.service.lock().unwrap();
        let my_ed_sk = s
            .with_wallet_and_identity(|_w, id| id.signing_key.clone())
            .unwrap();
        humoco_market::derive_member_stealth_pubkey(&my_ed_sk, &drop_pub).unwrap()
    };
    server.members.lock().unwrap().push(stealth_pk);

    let write_url = format!("{}/sync.php", server.base_url);
    let read_url = format!("{}/alice_list_probe", server.base_url);
    {
        let mut s = state.service.lock().unwrap();
        state
            .mutate_security_policy(&mut s, Some(password), |policy| {
                policy.sync_backup_enabled = true;
                policy.market_selected_syncs = vec![crate::models::FrontendSyncDescriptor {
                    write_url: write_url.clone(),
                    read_url: read_url.clone(),
                    drop_pub: drop_pub.clone(),
                    ..Default::default()
                }];
            })
            .unwrap();
    }
    let sync_res = super::sync_backup_with_standards_impl(
        Some(password.to_string()),
        None,
        HashMap::new(),
        &state,
    )
    .await
    .unwrap();
    assert_eq!(sync_res.uploaded_to, 1);

    // Serve a humoco-sync-list-v1 JSON file over loopback HTTP
    let list_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let list_addr = list_listener.local_addr().unwrap();
    let list_url = format!("http://{}/sync-list.json", list_addr);
    let list_body = serde_json::json!({
        "schema": "humoco-sync-list-v1",
        "title": "Test Verein",
        "servers": [write_url],
    })
    .to_string();
    let list_srv = tokio::spawn(async move {
        let (mut stream, _) = list_listener
            .accept()
            .await
            .expect("accept mock sync list request");
        let mut buf = [0u8; 2048];
        let n = stream
            .read(&mut buf)
            .await
            .expect("read mock sync list request");
        assert!(n > 0, "mock sync list request must not be empty");
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",
            list_body.len(),
            list_body
        );
        stream
            .write_all(resp.as_bytes())
            .await
            .expect("write mock sync list response");
    });

    let found_res = super::probe_sync_backup_impl(
        vec![list_url],
        ALICE_PHRASE.to_string(),
        None,
        Some(MnemonicLanguage::English),
        &wallet_dir,
        &tmp_restore_dir,
        &state,
    )
    .await
    .unwrap();
    list_srv
        .await
        .expect("mock sync list server task must succeed");

    assert_eq!(found_res.status, "found");
    assert_eq!(found_res.matched_key_kind.as_deref(), Some("stealth"));
    assert_eq!(
        found_res
            .inspection
            .expect("inspection expected")
            .profile_name,
        "Alice"
    );
}

#[test]
fn compute_backup_status_online_postbox_without_first_backup_is_warning_not_pending() {
    let policy = crate::settings::SecurityPolicy {
        backup_sync_folder: None,
        sync_backup_enabled: true,
        ..Default::default()
    };
    let mut lifecycle = crate::settings::InternalLifecycleState {
        last_sync_backup_at: None,
        backup_dirty: false,
        ..Default::default()
    };

    // Fresh onlinePostbox profile with pending seal upload and NO baseline backup yet MUST warn (orange), never green "pending".
    let dto_no_baseline =
        super::compute_backup_status_dto(&policy, &lifecycle, true, true, false, Some("h1"), None);
    assert_eq!(dto_no_baseline.backup_mode, "onlinePostbox");
    assert_eq!(
        dto_no_baseline.status, "warning",
        "onlinePostbox without any completed backup must be 'warning', not 'pending'"
    );

    // Positive baseline: once at least one online backup exists, pending seal upload stays calm "pending".
    lifecycle.last_sync_backup_at = Some(chrono::Utc::now().to_rfc3339());
    let dto_with_baseline =
        super::compute_backup_status_dto(&policy, &lifecycle, true, true, false, Some("h1"), None);
    assert_eq!(dto_with_baseline.status, "pending");
    assert!(dto_with_baseline.has_unsaved_changes);
}

/// Builds a sealed, valid `backup` slot blob for Alice's public drop slot on `drop_pub`.
fn build_sealed_backup_slot_for_test(
    dir: &Path,
    profile_name: &str,
    phrase: &str,
    password: &str,
    instance_id: &str,
    origin: human_money_core::ProfileCreationOrigin,
) -> (Vec<u8>, [u8; 32], ed25519_dalek::SigningKey) {
    let mut svc = AppService::new(dir).unwrap();
    svc.create_profile(
        profile_name,
        phrase,
        None,
        password,
        human_money_core::MnemonicLanguage::English,
        instance_id.to_string(),
        true,
        origin,
    )
    .unwrap();
    let exported = build_portable_backup_container_impl(
        BackupProtection::MnemonicOnly,
        Some(password),
        &mut svc,
        HashMap::new(),
    )
    .unwrap();
    let seed = svc
        .with_authorized_identity(
            human_money_core::AccessMode::DailyPay,
            Some(password),
            |_w, id| id.signing_key.clone(),
        )
        .unwrap();
    let master_seed = seed.to_bytes();
    let sealed = humoco_market::seal_backup_slot_bytes(
        exported.container_json.as_bytes(),
        humoco_market::DROP_BACKUP_MAX_BYTES,
        &master_seed,
        "backup",
    )
    .unwrap();
    (sealed, master_seed, seed)
}

/// Spawns a raw loopback HTTP mock postbox with configurable concurrency limit,
/// chunked streaming delay, mid-stream TCP drop + HTTP Range 206, delta failure,
/// and optional `seal` slot bytes.
struct RestoreTestServer {
    write_url: String,
    read_url: String,
    max_in_flight: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    range_headers_seen: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    if_none_match_seen: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    full_backup_sent_count: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    handle: tokio::task::JoinHandle<()>,
}

impl Drop for RestoreTestServer {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

#[derive(Clone)]
struct RestoreServerBehavior {
    drop_pub: String,
    data_dir: String,
    backup_slot: Option<(String, Vec<u8>)>, // (pubkey_hex, bytes)
    delta_status: u16,
    delta_bytes: Option<Vec<u8>>,
    seal_slot: Option<(String, Vec<u8>)>,
    fail_backup_status: Option<u16>,
    rate_limit_if_concurrency_gt: Option<usize>,
    chunk_delay: Option<std::time::Duration>,
    chunk_count: usize,
    drop_first_backup_midstream: bool,
    ignore_range_header: bool,
    change_etag_on_resume: bool,
    strong_etag: String,
}

async fn spawn_restore_test_server(behavior: RestoreServerBehavior) -> RestoreTestServer {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let base_url = format!("http://{}", addr);
    let write_url = format!("{}/sync.php", base_url);
    let read_url = format!("{}/{}", base_url, behavior.data_dir);

    let in_flight = Arc::new(AtomicUsize::new(0));
    let max_in_flight = Arc::new(AtomicUsize::new(0));
    let dropped_once = Arc::new(AtomicBool::new(false));
    let range_headers_seen = Arc::new(Mutex::new(Vec::<String>::new()));
    let if_none_match_seen = Arc::new(Mutex::new(Vec::<String>::new()));
    let full_backup_sent_count = Arc::new(AtomicUsize::new(0));

    let behavior = Arc::new(behavior);
    let max_in_flight_ret = Arc::clone(&max_in_flight);
    let range_seen_ret = Arc::clone(&range_headers_seen);
    let inm_seen_ret = Arc::clone(&if_none_match_seen);
    let full_count_ret = Arc::clone(&full_backup_sent_count);
    let read_url_srv = read_url.clone();

    let handle = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let b = Arc::clone(&behavior);
            let in_flight = Arc::clone(&in_flight);
            let max_in_flight = Arc::clone(&max_in_flight);
            let dropped_once = Arc::clone(&dropped_once);
            let range_headers_seen = Arc::clone(&range_headers_seen);
            let if_none_match_seen = Arc::clone(&if_none_match_seen);
            let full_backup_sent_count = Arc::clone(&full_backup_sent_count);
            let read_url_srv = read_url_srv.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let Ok(n) = stream.read(&mut buf).await else {
                    return;
                };
                if n == 0 {
                    return;
                }
                let req = String::from_utf8_lossy(&buf[..n]);
                let mut lines = req.lines();
                let first_line = lines.next().unwrap_or("");
                let path = first_line.split_whitespace().nth(1).unwrap_or("");
                let mut range_hdr: Option<String> = None;
                let mut if_range_hdr: Option<String> = None;
                let mut inm_hdr: Option<String> = None;
                for line in lines {
                    if let Some((k, v)) = line.split_once(':') {
                        if k.eq_ignore_ascii_case("range") {
                            range_hdr = Some(v.trim().to_string());
                        } else if k.eq_ignore_ascii_case("if-range") {
                            if_range_hdr = Some(v.trim().to_string());
                        } else if k.eq_ignore_ascii_case("if-none-match") {
                            inm_hdr = Some(v.trim().to_string());
                        }
                    }
                }

                if path.contains("?info") {
                    let body = serde_json::json!({
                        "protocol_version": 1,
                        "drop_pub": b.drop_pub,
                        "read_url": read_url_srv,
                    })
                    .to_string();
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = stream.write_all(resp.as_bytes()).await;
                    return;
                }

                let cur = in_flight.fetch_add(1, Ordering::SeqCst) + 1;
                max_in_flight.fetch_max(cur, Ordering::SeqCst);
                struct InFlightGuard(Arc<AtomicUsize>);
                impl Drop for InFlightGuard {
                    fn drop(&mut self) {
                        self.0.fetch_sub(1, Ordering::SeqCst);
                    }
                }
                let _guard = InFlightGuard(Arc::clone(&in_flight));

                if let Some(limit) = b.rate_limit_if_concurrency_gt {
                    if cur > limit {
                        let resp = "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 1\r\nConnection: close\r\nContent-Length: 0\r\n\r\n";
                        let _ = stream.write_all(resp.as_bytes()).await;
                        return;
                    }
                }

                // Route static slot files: /<data_dir>/<pk>.<channel>.bin
                if path.ends_with(".seal.bin") {
                    if let Some((ref pk, ref bytes)) = b.seal_slot {
                        if path.contains(pk) {
                            let resp = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
                                bytes.len()
                            );
                            let _ = stream.write_all(resp.as_bytes()).await;
                            let _ = stream.write_all(bytes).await;
                            return;
                        }
                    }
                    let _ = stream
                        .write_all(b"HTTP/1.1 404 Not Found\r\nConnection: close\r\nContent-Length: 0\r\n\r\n")
                        .await;
                    return;
                }

                if path.ends_with(".backup_delta.bin") {
                    if b.delta_status == 200 {
                        if let Some(ref bytes) = b.delta_bytes {
                            let resp = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
                                bytes.len()
                            );
                            let _ = stream.write_all(resp.as_bytes()).await;
                            let _ = stream.write_all(bytes).await;
                            return;
                        }
                    }
                    let status_line = match b.delta_status {
                        503 => "503 Service Unavailable",
                        429 => "429 Too Many Requests",
                        _ => "404 Not Found",
                    };
                    let resp = format!(
                        "HTTP/1.1 {}\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
                        status_line
                    );
                    let _ = stream.write_all(resp.as_bytes()).await;
                    return;
                }

                if path.ends_with(".backup.bin") {
                    if let Some(code) = b.fail_backup_status {
                        let status_line = match code {
                            429 => "429 Too Many Requests",
                            503 => "503 Service Unavailable",
                            _ => "500 Internal Server Error",
                        };
                        let resp = format!(
                            "HTTP/1.1 {}\r\nRetry-After: 5\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
                            status_line
                        );
                        let _ = stream.write_all(resp.as_bytes()).await;
                        return;
                    }
                    if let Some((ref pk, ref bytes)) = b.backup_slot {
                        if path.contains(pk) {
                            if let Some(ref inm) = inm_hdr {
                                inm_seen_ret_push(&if_none_match_seen, inm);
                                let clean = inm.trim().trim_matches('"');
                                if clean == b.strong_etag {
                                    let resp = format!(
                                        "HTTP/1.1 304 Not Modified\r\nETag: \"{}\"\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
                                        b.strong_etag
                                    );
                                    let _ = stream.write_all(resp.as_bytes()).await;
                                    return;
                                }
                            }
                            if let Some(ref rh) = range_hdr {
                                range_headers_seen
                                    .lock()
                                    .unwrap()
                                    .push(format!("{} | if-range={:?}", rh, if_range_hdr));
                                if !b.ignore_range_header {
                                    let expected_ir = format!("\"{}\"", b.strong_etag);
                                    let ir_ok = if_range_hdr.as_deref()
                                        == Some(expected_ir.as_str())
                                        && !b.change_etag_on_resume;
                                    if ir_ok {
                                        if let Some(start_s) = rh
                                            .strip_prefix("bytes=")
                                            .and_then(|s| s.strip_suffix('-'))
                                        {
                                            if let Ok(start) = start_s.parse::<usize>() {
                                                if start < bytes.len() {
                                                    let slice = &bytes[start..];
                                                    let resp = format!(
                                                        "HTTP/1.1 206 Partial Content\r\nContent-Type: application/octet-stream\r\nAccept-Ranges: bytes\r\nETag: \"{}\"\r\nContent-Range: bytes {}-{}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                                        b.strong_etag,
                                                        start,
                                                        bytes.len() - 1,
                                                        bytes.len(),
                                                        slice.len()
                                                    );
                                                    let _ = stream.write_all(resp.as_bytes()).await;
                                                    let _ = stream.write_all(slice).await;
                                                    return;
                                                }
                                            }
                                        }
                                    }
                                }
                            }

                            full_backup_sent_count.fetch_add(1, Ordering::SeqCst);
                            let etag =
                                if b.change_etag_on_resume && dropped_once.load(Ordering::SeqCst) {
                                    "rotated-new-etag"
                                } else {
                                    b.strong_etag.as_str()
                                };
                            let resp = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nAccept-Ranges: bytes\r\nETag: \"{}\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                etag,
                                bytes.len()
                            );
                            if stream.write_all(resp.as_bytes()).await.is_err() {
                                return;
                            }

                            if b.drop_first_backup_midstream
                                && !dropped_once.swap(true, Ordering::SeqCst)
                            {
                                let half = bytes.len() / 2;
                                let _ = stream.write_all(&bytes[..half]).await;
                                let _ = stream.flush().await;
                                // Abruptly close TCP mid-stream.
                                drop(stream);
                                return;
                            }

                            let chunks = b.chunk_count.max(1);
                            let chunk_size = bytes.len().div_ceil(chunks);
                            for chunk in bytes.chunks(chunk_size) {
                                if let Some(d) = b.chunk_delay {
                                    tokio::time::sleep(d).await;
                                }
                                if stream.write_all(chunk).await.is_err() {
                                    return;
                                }
                                let _ = stream.flush().await;
                            }
                            return;
                        }
                    }
                }

                let _ = stream
                    .write_all(
                        b"HTTP/1.1 404 Not Found\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
                    )
                    .await;
            });
        }
    });

    RestoreTestServer {
        write_url,
        read_url,
        max_in_flight: max_in_flight_ret,
        range_headers_seen: range_seen_ret,
        if_none_match_seen: inm_seen_ret,
        full_backup_sent_count: full_count_ret,
        handle,
    }
}

fn inm_seen_ret_push(store: &std::sync::Mutex<Vec<String>>, value: &str) {
    store.lock().unwrap().push(value.to_string());
}

#[tokio::test]
async fn probe_sync_backup_rate_limit_sequential_and_slow_stream_succeeds() {
    use crate::test_support::{
        create_test_state, setup_test_app as setup_sync_test_app, ALICE_PHRASE,
    };

    let base_dir = temp_test_dir("probe_seq_slow");
    let src_dir = base_dir.join("src_wallet");
    let wallet_dir = base_dir.join("wallet");
    let tmp_restore_dir = base_dir.join("tmp_restore");
    let password = "TestPassword123!";
    let (sealed, master_seed, _sk) = build_sealed_backup_slot_for_test(
        &src_dir,
        "Alice Slow",
        ALICE_PHRASE,
        password,
        "dev-a",
        human_money_core::ProfileCreationOrigin::Fresh,
    );
    let (_adm_sk, adm_vk, _) = humoco_market::derive_drop_admin_keypair(&[0x51u8; 32], 0);
    let drop_pub = hex::encode(adm_vk.to_bytes());
    let (_, _, public_pk) =
        humoco_market::derive_public_drop_keypair(&master_seed, &drop_pub).unwrap();
    let etag = sha256_hex(&sealed);

    let srv = spawn_restore_test_server(RestoreServerBehavior {
        drop_pub: drop_pub.clone(),
        data_dir: "postbox_data".to_string(),
        backup_slot: Some((public_pk, sealed)),
        delta_status: 404,
        delta_bytes: None,
        seal_slot: None,
        fail_backup_status: None,
        // Returns 429 if > 2 requests are in flight simultaneously (proves sequential probe!).
        rate_limit_if_concurrency_gt: Some(2),
        // 6 chunks × 950 ms = ~5.7 s total stream duration (> old 5.0 s hardcoded timeout!).
        chunk_delay: Some(std::time::Duration::from_millis(950)),
        chunk_count: 6,
        drop_first_backup_midstream: false,
        ignore_range_header: false,
        change_etag_on_resume: false,
        strong_etag: etag,
    })
    .await;

    let state = create_test_state(setup_sync_test_app(
        &wallet_dir,
        "Probe",
        ALICE_PHRASE,
        password,
    ));
    let res = super::probe_sync_backup_from_inputs(
        vec![super::PastedSyncInput {
            write_url: Some(srv.write_url.clone()),
            read_url: Some(srv.read_url.clone()),
            drop_pub: Some(drop_pub),
            slot_id: None,
            register_url: None,
            is_public_slot: Some(true),
        }],
        ALICE_PHRASE.to_string(),
        None,
        Some(MnemonicLanguage::English),
        &wallet_dir,
        &tmp_restore_dir,
        &state,
    )
    .await
    .unwrap();

    assert_eq!(
        res.status, "found",
        "slow sequential stream must succeed: {:?}",
        res.error
    );
    assert_eq!(res.matched_key_kind.as_deref(), Some("public"));
    assert!(
        srv.max_in_flight.load(std::sync::atomic::Ordering::SeqCst) <= 1,
        "probe must stay sequential (max in-flight <= 1), got {}",
        srv.max_in_flight.load(std::sync::atomic::Ordering::SeqCst)
    );
}

#[tokio::test]
async fn probe_sync_backup_resumes_midstream_drop_via_range_and_falls_back_on_200() {
    use crate::test_support::{
        create_test_state, setup_test_app as setup_sync_test_app, ALICE_PHRASE,
    };

    let base_dir = temp_test_dir("probe_resume_206");
    let src_dir = base_dir.join("src_wallet");
    let wallet_dir = base_dir.join("wallet");
    let tmp_restore_dir = base_dir.join("tmp_restore");
    let password = "TestPassword123!";
    let (sealed, master_seed, _sk) = build_sealed_backup_slot_for_test(
        &src_dir,
        "Alice Resume",
        ALICE_PHRASE,
        password,
        "dev-a",
        human_money_core::ProfileCreationOrigin::Fresh,
    );
    let (_adm_sk, adm_vk, _) = humoco_market::derive_drop_admin_keypair(&[0x52u8; 32], 0);
    let drop_pub = hex::encode(adm_vk.to_bytes());
    let (_, _, public_pk) =
        humoco_market::derive_public_drop_keypair(&master_seed, &drop_pub).unwrap();
    let etag = sha256_hex(&sealed);
    let state = create_test_state(setup_sync_test_app(
        &wallet_dir,
        "Probe",
        ALICE_PHRASE,
        password,
    ));

    // Case 1: Server supports Range 206 + strong If-Range.
    let srv_206 = spawn_restore_test_server(RestoreServerBehavior {
        drop_pub: drop_pub.clone(),
        data_dir: "postbox_data".to_string(),
        backup_slot: Some((public_pk.clone(), sealed.clone())),
        delta_status: 404,
        delta_bytes: None,
        seal_slot: None,
        fail_backup_status: None,
        rate_limit_if_concurrency_gt: Some(1),
        chunk_delay: None,
        chunk_count: 1,
        drop_first_backup_midstream: true,
        ignore_range_header: false,
        change_etag_on_resume: false,
        strong_etag: etag.clone(),
    })
    .await;
    let res_206 = super::probe_sync_backup_from_inputs(
        vec![super::PastedSyncInput {
            write_url: Some(srv_206.write_url.clone()),
            read_url: Some(srv_206.read_url.clone()),
            drop_pub: Some(drop_pub.clone()),
            slot_id: None,
            register_url: None,
            is_public_slot: Some(true),
        }],
        ALICE_PHRASE.to_string(),
        None,
        Some(MnemonicLanguage::English),
        &wallet_dir,
        &tmp_restore_dir,
        &state,
    )
    .await
    .unwrap();
    assert_eq!(
        res_206.status, "found",
        "206 resume must succeed: {:?}",
        res_206.error
    );
    let seen = srv_206.range_headers_seen.lock().unwrap().clone();
    assert!(
        seen.iter()
            .any(|h| h.starts_with("bytes=") && h.contains(&etag)),
        "expected Range + strong If-Range header on resume, got {:?}",
        seen
    );

    // Case 2: Server ignores Range and replies full 200 OK -> clean restart from byte 0.
    let srv_200 = spawn_restore_test_server(RestoreServerBehavior {
        drop_pub: drop_pub.clone(),
        data_dir: "postbox_data".to_string(),
        backup_slot: Some((public_pk, sealed)),
        delta_status: 404,
        delta_bytes: None,
        seal_slot: None,
        fail_backup_status: None,
        rate_limit_if_concurrency_gt: Some(1),
        chunk_delay: None,
        chunk_count: 1,
        drop_first_backup_midstream: true,
        ignore_range_header: true,
        change_etag_on_resume: false,
        strong_etag: etag,
    })
    .await;
    let res_200 = super::probe_sync_backup_from_inputs(
        vec![super::PastedSyncInput {
            write_url: Some(srv_200.write_url.clone()),
            read_url: Some(srv_200.read_url.clone()),
            drop_pub: Some(drop_pub),
            slot_id: None,
            register_url: None,
            is_public_slot: Some(true),
        }],
        ALICE_PHRASE.to_string(),
        None,
        Some(MnemonicLanguage::English),
        &wallet_dir,
        &tmp_restore_dir,
        &state,
    )
    .await
    .unwrap();
    assert_eq!(
        res_200.status, "found",
        "200 full-restart fallback must succeed: {:?}",
        res_200.error
    );
}

#[tokio::test]
async fn probe_sync_backup_reports_unreachable_on_429_and_transient_delta_error() {
    use crate::test_support::{
        create_test_state, setup_test_app as setup_sync_test_app, ALICE_PHRASE,
    };

    let base_dir = temp_test_dir("probe_honest_errors");
    let src_dir = base_dir.join("src_wallet");
    let wallet_dir = base_dir.join("wallet");
    let tmp_restore_dir = base_dir.join("tmp_restore");
    let password = "TestPassword123!";
    let (sealed, master_seed, _sk) = build_sealed_backup_slot_for_test(
        &src_dir,
        "Alice Errors",
        ALICE_PHRASE,
        password,
        "dev-a",
        human_money_core::ProfileCreationOrigin::Fresh,
    );
    let (_adm_sk, adm_vk, _) = humoco_market::derive_drop_admin_keypair(&[0x53u8; 32], 0);
    let drop_pub = hex::encode(adm_vk.to_bytes());
    let (_, _, public_pk) =
        humoco_market::derive_public_drop_keypair(&master_seed, &drop_pub).unwrap();
    let etag = sha256_hex(&sealed);
    let state = create_test_state(setup_sync_test_app(
        &wallet_dir,
        "Probe",
        ALICE_PHRASE,
        password,
    ));

    // 1. ?info = 200, GET backup = 429 -> MUST report "unreachable", NEVER "not_found".
    let srv_429 = spawn_restore_test_server(RestoreServerBehavior {
        drop_pub: drop_pub.clone(),
        data_dir: "postbox_data".to_string(),
        backup_slot: None,
        delta_status: 404,
        delta_bytes: None,
        seal_slot: None,
        fail_backup_status: Some(429),
        rate_limit_if_concurrency_gt: None,
        chunk_delay: None,
        chunk_count: 1,
        drop_first_backup_midstream: false,
        ignore_range_header: false,
        change_etag_on_resume: false,
        strong_etag: etag.clone(),
    })
    .await;
    let res_429 = super::probe_sync_backup_from_inputs(
        vec![super::PastedSyncInput {
            write_url: Some(srv_429.write_url.clone()),
            read_url: Some(srv_429.read_url.clone()),
            drop_pub: Some(drop_pub.clone()),
            slot_id: None,
            register_url: None,
            is_public_slot: Some(true),
        }],
        ALICE_PHRASE.to_string(),
        None,
        Some(MnemonicLanguage::English),
        &wallet_dir,
        &tmp_restore_dir,
        &state,
    )
    .await
    .unwrap();
    assert_eq!(
        res_429.status, "unreachable",
        "HTTP 429 must never be reported as not_found"
    );

    // 2. backup = 200, backup_delta = 503 -> MUST report "unreachable" (never silently restore stale base!).
    let srv_delta_503 = spawn_restore_test_server(RestoreServerBehavior {
        drop_pub: drop_pub.clone(),
        data_dir: "postbox_data".to_string(),
        backup_slot: Some((public_pk, sealed)),
        delta_status: 503,
        delta_bytes: None,
        seal_slot: None,
        fail_backup_status: None,
        rate_limit_if_concurrency_gt: None,
        chunk_delay: None,
        chunk_count: 1,
        drop_first_backup_midstream: false,
        ignore_range_header: false,
        change_etag_on_resume: false,
        strong_etag: etag,
    })
    .await;
    let res_delta = super::probe_sync_backup_from_inputs(
        vec![super::PastedSyncInput {
            write_url: Some(srv_delta_503.write_url.clone()),
            read_url: Some(srv_delta_503.read_url.clone()),
            drop_pub: Some(drop_pub),
            slot_id: None,
            register_url: None,
            is_public_slot: Some(true),
        }],
        ALICE_PHRASE.to_string(),
        None,
        Some(MnemonicLanguage::English),
        &wallet_dir,
        &tmp_restore_dir,
        &state,
    )
    .await
    .unwrap();
    assert_eq!(
        res_delta.status, "unreachable",
        "transient backup_delta 503 must fail as unreachable, not silently return stale base"
    );
}

#[tokio::test]
async fn probe_sync_backup_deduplicates_mirrors_via_if_none_match_and_detects_active_seal() {
    use crate::test_support::{
        create_test_state, setup_test_app as setup_sync_test_app, ALICE_PHRASE,
    };

    let base_dir = temp_test_dir("probe_dedup_seal");
    let src_dir = base_dir.join("src_wallet");
    let wallet_dir = base_dir.join("wallet");
    let tmp_restore_dir = base_dir.join("tmp_restore");
    let password = "TestPassword123!";
    let (sealed, master_seed, _sk) = build_sealed_backup_slot_for_test(
        &src_dir,
        "Alice Dedup",
        ALICE_PHRASE,
        password,
        "dev-a",
        human_money_core::ProfileCreationOrigin::Fresh,
    );
    let (_adm_sk, adm_vk, _) = humoco_market::derive_drop_admin_keypair(&[0x54u8; 32], 0);
    let drop_pub = hex::encode(adm_vk.to_bytes());
    let (_, _, public_pk) =
        humoco_market::derive_public_drop_keypair(&master_seed, &drop_pub).unwrap();
    let etag = sha256_hex(&sealed);
    let state = create_test_state(setup_sync_test_app(
        &wallet_dir,
        "Probe",
        ALICE_PHRASE,
        password,
    ));

    let behavior = RestoreServerBehavior {
        drop_pub: drop_pub.clone(),
        data_dir: "postbox_data".to_string(),
        backup_slot: Some((public_pk.clone(), sealed)),
        delta_status: 404,
        delta_bytes: None,
        seal_slot: None,
        fail_backup_status: None,
        rate_limit_if_concurrency_gt: None,
        chunk_delay: None,
        chunk_count: 1,
        drop_first_backup_midstream: false,
        ignore_range_header: false,
        change_etag_on_resume: false,
        strong_etag: etag.clone(),
    };
    // Mirror 1 returns an opaque Apache/Nginx-style ETag; seen_bases MUST still key by SHA-256
    // so Mirror 2 receives the content SHA-256 (never "65f1-10000") and deduplicates via 304.
    let mut b1 = behavior.clone();
    b1.strong_etag = "65f1-10000".to_string();
    let srv1 = spawn_restore_test_server(b1).await;
    let srv2 = spawn_restore_test_server(behavior).await;

    let res_dedup = super::probe_sync_backup_from_inputs(
        vec![
            super::PastedSyncInput {
                write_url: Some(srv1.write_url.clone()),
                read_url: Some(srv1.read_url.clone()),
                drop_pub: Some(drop_pub.clone()),
                slot_id: None,
                register_url: None,
                is_public_slot: Some(true),
            },
            super::PastedSyncInput {
                write_url: Some(srv2.write_url.clone()),
                read_url: Some(srv2.read_url.clone()),
                drop_pub: Some(drop_pub.clone()),
                slot_id: None,
                register_url: None,
                is_public_slot: Some(true),
            },
        ],
        ALICE_PHRASE.to_string(),
        None,
        Some(MnemonicLanguage::English),
        &wallet_dir,
        &tmp_restore_dir,
        &state,
    )
    .await
    .unwrap();
    assert_eq!(res_dedup.status, "found");
    let total_full = srv1
        .full_backup_sent_count
        .load(std::sync::atomic::Ordering::SeqCst)
        + srv2
            .full_backup_sent_count
            .load(std::sync::atomic::Ordering::SeqCst);
    assert_eq!(
        total_full, 1,
        "second identical mirror must short-circuit via 304 Not Modified"
    );
    assert!(
        srv2.if_none_match_seen
            .lock()
            .unwrap()
            .iter()
            .any(|h| h.contains(&etag) && !h.contains("65f1-10000")),
        "expected SHA-256 content ETag (never opaque HTTP ETag) in If-None-Match on second mirror"
    );
}

#[tokio::test]
async fn probe_sync_backup_active_seal_accepts_valid_envelope_and_rejects_garbage() {
    use crate::test_support::{
        create_test_state, setup_test_app as setup_sync_test_app, ALICE_PHRASE,
    };

    let base_dir = temp_test_dir("probe_active_seal_check");
    let wallet_dir = base_dir.join("wallet");
    let tmp_restore_dir = base_dir.join("tmp_restore");
    let password = "TestPassword123!";
    let (_adm_sk, adm_vk, _) = humoco_market::derive_drop_admin_keypair(&[0x55u8; 32], 0);
    let drop_pub = hex::encode(adm_vk.to_bytes());
    let state = create_test_state(setup_sync_test_app(
        &wallet_dir,
        "ProbeSeal",
        ALICE_PHRASE,
        password,
    ));
    let master_seed = state
        .service
        .lock()
        .unwrap()
        .with_authorized_identity(
            human_money_core::AccessMode::DailyPay,
            Some(password),
            |_w, id| id.signing_key.to_bytes(),
        )
        .unwrap();
    let (_, _, public_pk) =
        humoco_market::derive_public_drop_keypair(&master_seed, &drop_pub).unwrap();

    // Garbage non-seal bytes at .seal.bin must NOT trigger active_remote_seal.
    let srv_garbage_seal = spawn_restore_test_server(RestoreServerBehavior {
        drop_pub: drop_pub.clone(),
        data_dir: "postbox_data".to_string(),
        backup_slot: None,
        delta_status: 404,
        delta_bytes: None,
        seal_slot: Some((public_pk.clone(), b"mock-seal-envelope".to_vec())),
        fail_backup_status: None,
        rate_limit_if_concurrency_gt: None,
        chunk_delay: None,
        chunk_count: 1,
        drop_first_backup_midstream: false,
        ignore_range_header: false,
        change_etag_on_resume: false,
        strong_etag: "unused".to_string(),
    })
    .await;
    let res_garbage = super::probe_sync_backup_from_inputs(
        vec![super::PastedSyncInput {
            write_url: Some(srv_garbage_seal.write_url.clone()),
            read_url: Some(srv_garbage_seal.read_url.clone()),
            drop_pub: Some(drop_pub.clone()),
            slot_id: None,
            register_url: None,
            is_public_slot: Some(true),
        }],
        ALICE_PHRASE.to_string(),
        None,
        Some(MnemonicLanguage::English),
        &wallet_dir,
        &tmp_restore_dir,
        &state,
    )
    .await
    .unwrap();
    assert_eq!(res_garbage.status, "not_found");
    assert!(
        !res_garbage.active_remote_seal,
        "arbitrary non-seal 200 bytes must NOT set active_remote_seal = true"
    );

    // Genuine 404 on backup WITH a valid encrypted SealSyncEnvelope must report active_remote_seal == true.
    let valid_seal_blob = {
        let s = state.service.lock().unwrap();
        s.export_encrypted_seal_envelope(Some(password)).unwrap().0
    };
    let srv_seal = spawn_restore_test_server(RestoreServerBehavior {
        drop_pub: drop_pub.clone(),
        data_dir: "postbox_data".to_string(),
        backup_slot: None,
        delta_status: 404,
        delta_bytes: None,
        seal_slot: Some((public_pk, valid_seal_blob)),
        fail_backup_status: None,
        rate_limit_if_concurrency_gt: None,
        chunk_delay: None,
        chunk_count: 1,
        drop_first_backup_midstream: false,
        ignore_range_header: false,
        change_etag_on_resume: false,
        strong_etag: "unused".to_string(),
    })
    .await;
    let res_seal = super::probe_sync_backup_from_inputs(
        vec![super::PastedSyncInput {
            write_url: Some(srv_seal.write_url.clone()),
            read_url: Some(srv_seal.read_url.clone()),
            drop_pub: Some(drop_pub),
            slot_id: None,
            register_url: None,
            is_public_slot: Some(true),
        }],
        ALICE_PHRASE.to_string(),
        None,
        Some(MnemonicLanguage::English),
        &wallet_dir,
        &tmp_restore_dir,
        &state,
    )
    .await
    .unwrap();
    assert_eq!(res_seal.status, "not_found");
    assert!(
        res_seal.active_remote_seal,
        "genuine 404 with valid encrypted seal envelope must set active_remote_seal = true"
    );
}

#[tokio::test]
async fn seed_recovery_empty_profile_never_overwrites_existing_epoch_0_remote_backup() {
    use crate::test_support::{create_test_state, MockSyncServer, ALICE_PHRASE};

    let base_dir = temp_test_dir("seed_recovery_overwrite_guard");
    let dir_a = base_dir.join("dev_a");
    let dir_b = base_dir.join("dev_b");
    let password = "TestPassword123!";

    // Device A (epoch 0, Fresh) uploads a real backup to the postbox.
    let (sealed_a, master_seed, my_ed_sk) = build_sealed_backup_slot_for_test(
        &dir_a,
        "Alice Real",
        ALICE_PHRASE,
        password,
        "device-a-real",
        human_money_core::ProfileCreationOrigin::Fresh,
    );
    let (_adm_sk, adm_vk, _) = humoco_market::derive_drop_admin_keypair(&[0x55u8; 32], 0);
    let drop_pub = hex::encode(adm_vk.to_bytes());
    let server = MockSyncServer::start("guard_srv".to_string(), drop_pub.clone()).await;
    let stealth_pk = humoco_market::derive_member_stealth_pubkey(&my_ed_sk, &drop_pub).unwrap();
    server.members.lock().unwrap().push(stealth_pk.clone());
    let slot_key = format!("{}.backup", stealth_pk);
    let orig_etag = sha256_hex(&sealed_a);
    server
        .slots
        .lock()
        .unwrap()
        .insert(slot_key.clone(), sealed_a.clone());
    server
        .etags
        .lock()
        .unwrap()
        .insert(slot_key.clone(), orig_etag.clone());

    // Device B (epoch 1, SeedOnlyRecovery, empty wallet, different instance_id, zero known mirrors).
    let mut svc_b = AppService::new(&dir_b).unwrap();
    svc_b
        .create_profile(
            "Alice Empty",
            ALICE_PHRASE,
            None,
            password,
            human_money_core::MnemonicLanguage::English,
            "device-b-empty-recovery".to_string(),
            true,
            human_money_core::ProfileCreationOrigin::SeedOnlyRecovery,
        )
        .unwrap();
    svc_b.unlock_session(password, 600).unwrap();
    let state_b = create_test_state(svc_b);
    let write_url = format!("{}/sync.php", server.base_url);
    let read_url = format!("{}/guard_srv", server.base_url);
    {
        let mut s = state_b.service.lock().unwrap();
        state_b
            .mutate_security_policy(&mut s, Some(password), |policy| {
                policy.sync_backup_enabled = true;
                policy.market_selected_syncs = vec![crate::models::FrontendSyncDescriptor {
                    write_url: write_url.clone(),
                    read_url: read_url.clone(),
                    drop_pub: drop_pub.clone(),
                    status: "active".to_string(),
                    ..Default::default()
                }];
            })
            .unwrap();
    }

    let sync_res = super::sync_backup_with_standards_impl(
        Some(password.to_string()),
        None,
        HashMap::new(),
        &state_b,
    )
    .await
    .unwrap();

    assert_eq!(
        sync_res.uploaded_to, 0,
        "empty SeedOnlyRecovery profile must NEVER overwrite Device A's existing Epoch-0 backup"
    );
    assert!(
        sync_res
            .errors
            .iter()
            .any(|e| e.contains("SEED_RECOVERY_EXISTING_BACKUP_GUARD")),
        "expected SEED_RECOVERY_EXISTING_BACKUP_GUARD error, got {:?}",
        sync_res.errors
    );
    let stored_after = server
        .slots
        .lock()
        .unwrap()
        .get(&slot_key)
        .cloned()
        .unwrap();
    assert_eq!(
        stored_after, sealed_a,
        "remote Epoch-0 backup bytes must remain bit-for-bit untouched"
    );
    let _ = master_seed;
}

#[tokio::test]
async fn seed_recovery_multi_mirror_guard_blocks_overwrite_after_empty_mirror_upload() {
    use crate::test_support::{create_test_state, MockSyncServer, ALICE_PHRASE};

    let base_dir = temp_test_dir("seed_recovery_multi_mirror_guard");
    let dir_a = base_dir.join("dev_a");
    let dir_b = base_dir.join("dev_b");
    let password = "TestPassword123!";

    // Device A (Epoch 0) created backup stored on Mirror 2 ONLY.
    let (sealed_a, _master_seed, my_ed_sk) = build_sealed_backup_slot_for_test(
        &dir_a,
        "Alice Original",
        ALICE_PHRASE,
        password,
        "device-a-original",
        human_money_core::ProfileCreationOrigin::Fresh,
    );

    let (_adm1_sk, adm1_vk, _) = humoco_market::derive_drop_admin_keypair(&[0x61u8; 32], 0);
    let (_adm2_sk, adm2_vk, _) = humoco_market::derive_drop_admin_keypair(&[0x62u8; 32], 0);
    let drop_pub_1 = hex::encode(adm1_vk.to_bytes());
    let drop_pub_2 = hex::encode(adm2_vk.to_bytes());
    let m1 = MockSyncServer::start("m1".to_string(), drop_pub_1.clone()).await;
    let m2 = MockSyncServer::start("m2".to_string(), drop_pub_2.clone()).await;
    let pk_1 = humoco_market::derive_member_stealth_pubkey(&my_ed_sk, &drop_pub_1).unwrap();
    let pk_2 = humoco_market::derive_member_stealth_pubkey(&my_ed_sk, &drop_pub_2).unwrap();
    m1.members.lock().unwrap().push(pk_1);
    m2.members.lock().unwrap().push(pk_2.clone());
    let slot_key_2 = format!("{}.backup", pk_2);
    m2.slots
        .lock()
        .unwrap()
        .insert(slot_key_2.clone(), sealed_a.clone());
    m2.etags
        .lock()
        .unwrap()
        .insert(slot_key_2.clone(), sha256_hex(&sealed_a));

    // Device B (SeedOnlyRecovery) first uploads to empty Mirror 1 (so mirrors_by_write_url is non-empty!).
    let mut svc_b = AppService::new(&dir_b).unwrap();
    svc_b
        .create_profile(
            "Alice Empty Multi",
            ALICE_PHRASE,
            None,
            password,
            human_money_core::MnemonicLanguage::English,
            "device-b-empty-multi".to_string(),
            true,
            human_money_core::ProfileCreationOrigin::SeedOnlyRecovery,
        )
        .unwrap();
    svc_b.unlock_session(password, 600).unwrap();
    let state_b = create_test_state(svc_b);
    let m1_desc = crate::models::FrontendSyncDescriptor {
        write_url: format!("{}/sync.php", m1.base_url),
        read_url: format!("{}/m1", m1.base_url),
        drop_pub: drop_pub_1,
        status: "active".to_string(),
        ..Default::default()
    };
    let m2_desc = crate::models::FrontendSyncDescriptor {
        write_url: format!("{}/sync.php", m2.base_url),
        read_url: format!("{}/m2", m2.base_url),
        drop_pub: drop_pub_2,
        status: "active".to_string(),
        ..Default::default()
    };
    {
        let mut s = state_b.service.lock().unwrap();
        state_b
            .mutate_security_policy(&mut s, Some(password), |p| {
                p.sync_backup_enabled = true;
                p.market_selected_syncs = vec![m1_desc.clone()];
            })
            .unwrap();
    }
    let pass_1 = super::sync_backup_with_standards_impl(
        Some(password.to_string()),
        None,
        HashMap::new(),
        &state_b,
    )
    .await
    .unwrap();
    assert_eq!(
        pass_1.uploaded_to, 1,
        "Pass 1 must succeed on empty Mirror 1 (errors: {:?})",
        pass_1.errors
    );

    // Now add Mirror 2 (holding Device A's Epoch-0 backup) -> per-mirror guard MUST still block overwrite!
    {
        let mut s = state_b.service.lock().unwrap();
        state_b
            .mutate_security_policy(&mut s, Some(password), |p| {
                p.market_selected_syncs = vec![m1_desc, m2_desc];
            })
            .unwrap();
    }
    let pass_2 = super::sync_backup_with_standards_impl(
        Some(password.to_string()),
        None,
        HashMap::new(),
        &state_b,
    )
    .await
    .unwrap();
    assert!(
        pass_2
            .errors
            .iter()
            .any(|e| e.contains("SEED_RECOVERY_EXISTING_BACKUP_GUARD")),
        "Pass 2 must trigger SEED_RECOVERY_EXISTING_BACKUP_GUARD even after Mirror 1 upload, got {:?}",
        pass_2.errors
    );
    assert_eq!(
        m2.slots.lock().unwrap().get(&slot_key_2).cloned().unwrap(),
        sealed_a,
        "Device A's Epoch-0 backup on Mirror 2 must remain bit-for-bit untouched"
    );
}

#[tokio::test]
async fn get_slot_resumable_restarts_cleanly_on_206_mismatched_etag() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let payload: Vec<u8> = (0..128u8).collect();
    let mut wrong_tail = vec![0xFFu8; 64];
    wrong_tail.extend_from_slice(&payload[64..]);
    let requests = Arc::new(AtomicUsize::new(0));
    let req_clone = Arc::clone(&requests);
    let payload_srv = payload.clone();

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let srv = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let req_num = req_clone.fetch_add(1, Ordering::SeqCst);
            let p = payload_srv.clone();
            let wt = wrong_tail.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 2048];
                let _ = stream.read(&mut buf).await;
                if req_num == 0 {
                    // First attempt: send half and drop TCP midstream with strong ETag "v1".
                    let hdr = format!(
                        "HTTP/1.1 200 OK\r\nETag: \"v1\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        p.len()
                    );
                    let _ = stream.write_all(hdr.as_bytes()).await;
                    let _ = stream.write_all(&p[..64]).await;
                    let _ = stream.flush().await;
                    drop(stream);
                } else if req_num == 1 {
                    // Second attempt: broken proxy returns 206 with mismatched ETag "v2" and corrupted tail.
                    let hdr = format!(
                        "HTTP/1.1 206 Partial Content\r\nETag: \"v2\"\r\nContent-Range: bytes 64-127/{}\r\nContent-Length: 64\r\nConnection: close\r\n\r\n",
                        p.len()
                    );
                    let _ = stream.write_all(hdr.as_bytes()).await;
                    let _ = stream.write_all(&wt[64..]).await;
                    let _ = stream.flush().await;
                } else {
                    // Third attempt: clean restart from byte 0 returns full intact payload.
                    let hdr = format!(
                        "HTTP/1.1 200 OK\r\nETag: \"v2\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        p.len()
                    );
                    let _ = stream.write_all(hdr.as_bytes()).await;
                    let _ = stream.write_all(&p).await;
                    let _ = stream.flush().await;
                }
            });
        }
    });

    let client = crate::sync_client::create_sync_download_client();
    let slot_id = "ab".repeat(32);
    let mut progress_log = Vec::new();
    let res = crate::sync_client::get_slot_resumable(
        &client,
        &format!("http://{}", addr),
        &slot_id,
        "backup",
        4096,
        None,
        |p| progress_log.push(p),
    )
    .await
    .unwrap();
    srv.abort();

    assert_eq!(requests.load(Ordering::SeqCst), 3);
    assert!(matches!(
        res,
        crate::sync_client::DownloadSlotResult::Found { ref bytes, .. } if bytes == &payload
    ));
    assert!(
        !progress_log.last().unwrap().resumed,
        "final completion after 200 full restart must report resumed == false"
    );
}

#[tokio::test]
async fn seed_recovery_empty_profile_same_instance_id_blocks_remote_backup_overwrite() {
    use crate::test_support::{create_test_state, MockSyncServer, ALICE_PHRASE};

    let base_dir = temp_test_dir("seed_recovery_same_pc_guard");
    let dir_a = base_dir.join("dev_a");
    let dir_b = base_dir.join("dev_b");
    let password = "TestPassword123!";
    let same_pc_id = "same-windows-pc-guid";

    let (sealed_a, _master_seed, my_ed_sk) = build_sealed_backup_slot_for_test(
        &dir_a,
        "Alice Original",
        ALICE_PHRASE,
        password,
        same_pc_id,
        human_money_core::ProfileCreationOrigin::Fresh,
    );
    let (_adm_sk, adm_vk, _) = humoco_market::derive_drop_admin_keypair(&[0x59u8; 32], 0);
    let drop_pub = hex::encode(adm_vk.to_bytes());
    let server = MockSyncServer::start("guard_same_pc".to_string(), drop_pub.clone()).await;
    let stealth_pk = humoco_market::derive_member_stealth_pubkey(&my_ed_sk, &drop_pub).unwrap();
    server.members.lock().unwrap().push(stealth_pk.clone());
    let slot_key = format!("{stealth_pk}.backup");
    let orig_etag = sha256_hex(&sealed_a);
    server
        .slots
        .lock()
        .unwrap()
        .insert(slot_key.clone(), sealed_a.clone());
    server
        .etags
        .lock()
        .unwrap()
        .insert(slot_key.clone(), orig_etag);

    // Same PC (same instance_id!), fresh SeedOnlyRecovery without takeover confirmation.
    let mut svc_b = AppService::new(&dir_b).unwrap();
    svc_b
        .create_profile(
            "Alice Reinstalled",
            ALICE_PHRASE,
            None,
            password,
            human_money_core::MnemonicLanguage::English,
            same_pc_id.to_string(),
            true,
            human_money_core::ProfileCreationOrigin::SeedOnlyRecovery,
        )
        .unwrap();
    svc_b.unlock_session(password, 600).unwrap();
    let state_b = create_test_state(svc_b);
    {
        let mut s = state_b.service.lock().unwrap();
        state_b
            .mutate_security_policy(&mut s, Some(password), |policy| {
                policy.sync_backup_enabled = true;
                policy.market_selected_syncs = vec![crate::models::FrontendSyncDescriptor {
                    write_url: format!("{}/sync.php", server.base_url),
                    read_url: format!("{}/guard_same_pc", server.base_url),
                    drop_pub: drop_pub.clone(),
                    status: "active".to_string(),
                    ..Default::default()
                }];
            })
            .unwrap();
    }

    let sync_res = super::sync_backup_with_standards_impl(
        Some(password.to_string()),
        None,
        HashMap::new(),
        &state_b,
    )
    .await
    .unwrap();
    assert_eq!(sync_res.uploaded_to, 0);
    assert!(
        sync_res
            .errors
            .iter()
            .any(|e| e.contains("SEED_RECOVERY_EXISTING_BACKUP_GUARD")),
        "same-device unconfirmed SeedOnlyRecovery must not overwrite existing remote backup, got {:?}",
        sync_res.errors
    );
    assert_eq!(
        server.slots.lock().unwrap().get(&slot_key).cloned().unwrap(),
        sealed_a
    );
}
