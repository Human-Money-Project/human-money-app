use super::offenders::*;
use super::relocation::try_apply_relocation_from_notice;
use super::*;
use crate::services::common::{
    max_pow_base_bits_for_servers, resolve_server_locator, upsert_verified_lock_probe,
};
use crate::settings::InternalLifecycleState;
use crate::state::{
    load_blob_opt, save_blob_bytes, AppState, StorageTier, STORE_L2_LIFECYCLE,
    STORE_SERVER_OFFENDERS,
};
use crate::sync_client::{self, FrontendLockServerProbeResult};
use ed25519_dalek::{Signer, SigningKey};
use human_money_core::{
    humoco_proto::{
        self, encode_quarter,
        types::{EquivocationProof, LockReceipt, LockReceiptKind},
    },
    test_utils::{self, ACTORS},
};
use std::collections::BTreeMap;

struct TestDir(crate::services::fs_helpers::TempDirGuard);

impl TestDir {
    fn new(prefix: &str) -> Self {
        Self(crate::services::fs_helpers::TempDirGuard(
            crate::test_support::temp_test_dir(prefix),
        ))
    }

    fn path(&self) -> &std::path::Path {
        &self.0 .0
    }
}

fn make_signed_probe_result(
    admin_sk: &SigningKey,
    lock_sk: &SigningKey,
    write_url: &str,
    read_url: &str,
    issued_at: u64,
    max_retention_quarter: u16,
) -> FrontendLockServerProbeResult {
    let admin_hex = hex::encode(admin_sk.verifying_key().as_bytes());
    let lock_hex = hex::encode(lock_sk.verifying_key().as_bytes());
    let del_msg = humoco_market::format_lock_delegate_signature_message(
        &admin_hex, &lock_hex, write_url, read_url, issued_at,
    );
    let del = sync_client::SyncLockDelegationDto {
        admin_pub: admin_hex.clone(),
        lock_pub: lock_hex.clone(),
        write_url: write_url.to_string(),
        read_url: read_url.to_string(),
        issued_at,
        sig: hex::encode(admin_sk.sign(del_msg.as_bytes()).to_bytes()),
    };
    FrontendLockServerProbeResult {
        write_url: write_url.to_string(),
        read_url: read_url.to_string(),
        drop_pub: admin_hex.clone(),
        admin_pub: admin_hex,
        lock_pub: lock_hex,
        delegation_valid: true,
        waf_probe_passed: true,
        selftest_passed: true,
        key_leak_safe: true,
        passed: true,
        latency_ms: 5,
        max_retention_quarter,
        pow_base_bits: 16,
        allow_pow_tickets: false,
        ticket_pow_bits: 16,
        inode_warning: false,
        used_inodes: 0,
        max_inodes: 50_000,
        probed_at_secs: issued_at,
        last_passed_at_secs: issued_at,
        delegation: Some(del),
        sunset_at: None,
        error: None,
        max_entries_per_bucket: None,
        max_entries_per_bound_bucket: None,
    }
}

#[test]
fn test_server_offender_list_blocks_equivocating_lock_key() {
    let dir = TestDir::new("l2_lifecycle");
    let pw = "pw";
    let (mut svc, _) =
        test_utils::setup_service_with_profile(dir.path(), &ACTORS.alice, "Alice", pw);
    svc.unlock_session(pw, 600).unwrap();

    let bad_sk = SigningKey::from_bytes(&[77u8; 32]);
    let bad_pub = bad_sk.verifying_key().to_bytes();
    let make_rcpt = |child: [u8; 32], eh: [u8; 32]| {
        let mut r = LockReceipt {
            kind: LockReceiptKind::FirstWrite,
            lock_pub: bad_pub,
            bucket: [1u8; 32],
            slot: [2u8; 32],
            child_lock: child,
            entry_hash: eh,
            retain_until_quarter: 8159,
            write_seq: 1,
            bucket_head: [3u8; 32],
            recipient_nonce: [4u8; 32],
            sig: [0u8; 64],
        };
        r.sig = bad_sk.sign(&r.digest()).to_bytes();
        r
    };
    let eq = EquivocationProof {
        receipt_a: make_rcpt([10u8; 32], [20u8; 32]),
        receipt_b: make_rcpt([11u8; 32], [21u8; 32]),
    };

    let newly = record_equivocation_proof(&mut svc, None, &eq, 1_760_000_000, Some(pw))
        .expect("record equivocation");
    assert!(newly);

    let loaded = load_server_offender_list(&mut svc, Some(pw)).unwrap();
    assert!(loaded.is_lock_pub_revoked(&bad_pub));

    save_blob_bytes(
        &mut svc,
        StorageTier::Sealed,
        STORE_SERVER_OFFENDERS.key,
        b"{corrupt-offenders",
        Some(pw),
    )
    .unwrap();
    let load_err = load_server_offender_list(&mut svc, Some(pw)).unwrap_err();
    assert!(
        load_err
            .message
            .contains("Failed to parse l2_server_offenders"),
        "expected offender parse error, got: {:?}",
        load_err
    );
    let rec_err =
        record_equivocation_proof(&mut svc, None, &eq, 1_760_000_000, Some(pw)).unwrap_err();
    assert!(
        rec_err
            .message
            .contains("Failed to parse l2_server_offenders"),
        "expected offender parse error on record, got: {:?}",
        rec_err
    );
    assert_eq!(
        load_blob_opt(
            &mut svc,
            StorageTier::Sealed,
            STORE_SERVER_OFFENDERS.key,
            Some(pw)
        )
        .unwrap()
        .unwrap(),
        b"{corrupt-offenders"
    );

    save_blob_bytes(
        &mut svc,
        StorageTier::Sealed,
        STORE_L2_LIFECYCLE.key,
        b"{corrupt-lifecycle",
        Some(pw),
    )
    .unwrap();
    let lc_err = load_lifecycle_state(&mut svc, Some(pw)).unwrap_err();
    assert!(
        lc_err
            .message
            .contains("Failed to parse l2_lifecycle_state"),
        "expected lifecycle parse error, got: {:?}",
        lc_err
    );
}

#[test]
fn test_guarantor_claim_bundle_roundtrip() {
    let dir_issuer = TestDir::new("l2_lifecycle");
    let dir_guar = TestDir::new("l2_lifecycle");
    let dir_holder = TestDir::new("l2_lifecycle");
    let pw = "pw";

    let (mut svc_issuer, _) =
        test_utils::setup_service_with_profile(dir_issuer.path(), &ACTORS.alice, "Alice", pw);
    svc_issuer.unlock_session(pw, 600).unwrap();
    let (mut svc_guar, _) =
        test_utils::setup_service_with_profile(dir_guar.path(), &ACTORS.bob, "BobGuarantor", pw);
    svc_guar.unlock_session(pw, 600).unwrap();
    let (mut svc_holder, _) = test_utils::setup_service_with_profile(
        dir_holder.path(),
        &ACTORS.charlie,
        "CharlieHolder",
        pw,
    );
    svc_holder.unlock_session(pw, 600).unwrap();

    let issuer_id = svc_issuer
        .with_wallet(|w| w.get_user_id().to_string())
        .unwrap();
    let guar_id = svc_guar
        .with_wallet(|w| w.get_user_id().to_string())
        .unwrap();
    let holder_id = svc_holder
        .with_wallet(|w| w.get_user_id().to_string())
        .unwrap();

    let (ft_def, _) = (*test_utils::FREETALER_STANDARD).clone();
    let ft_toml = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../voucher_standards/freetaler_v1/standard.toml"
    ))
    .unwrap();
    let mut standards = std::collections::HashMap::new();
    standards.insert(ft_def.immutable.identity.uuid.clone(), ft_toml.clone());

    let anchor_id = [0xAAu8; 32];
    let mut v_data =
        test_utils::create_minuto_voucher_data(human_money_core::models::profile::PublicProfile {
            id: Some(issuer_id.clone()),
            ..Default::default()
        });
    v_data.creator_profile.id = Some(issuer_id.clone());
    v_data.nominal_value.amount = "100.00".into();
    v_data.nominal_value.unit = ft_def.immutable.blueprint.unit.clone();
    v_data.validity_duration = Some("P3M".into());
    v_data.layer2_anchor = Some(anchor_id);
    let voucher = svc_issuer
        .create_new_voucher(&ft_toml, v_data, Some(pw))
        .unwrap();
    let issuer_local_id =
        human_money_core::wallet::Wallet::calculate_local_instance_id(&voucher, &issuer_id)
            .unwrap();

    let sig_req = svc_issuer
        .create_signing_request_bundle(
            &issuer_local_id,
            human_money_core::models::secure_container::ContainerConfig::TargetDid(
                guar_id.clone(),
                human_money_core::models::secure_container::PrivacyMode::TrialDecryption,
            ),
            None,
            Some(pw),
        )
        .unwrap();
    let opened_req = svc_guar
        .open_voucher_signing_request(&sig_req, Some(pw))
        .unwrap();
    let detached = svc_guar
        .create_detached_signature_response_bundle(
            &opened_req.voucher,
            "guarantor",
            &standards[&opened_req.voucher.voucher_standard.uuid],
            None,
            None,
            human_money_core::models::secure_container::ContainerConfig::TargetDid(
                issuer_id.clone(),
                human_money_core::models::secure_container::PrivacyMode::TrialDecryption,
            ),
            Some(pw),
        )
        .unwrap();
    svc_issuer
        .process_and_attach_signature(&detached, &standards, None, Some(pw))
        .unwrap();

    let send_res = svc_issuer
        .create_transfer_bundle(
            human_money_core::wallet::types::MultiTransferRequest {
                recipient_id: holder_id.clone(),
                sources: vec![human_money_core::wallet::types::SourceTransfer {
                    local_instance_id: issuer_local_id,
                    amount_to_send: "100.00".into(),
                }],
                notes: None,
                sender_profile_name: None,
                use_privacy_mode: Some(false),
                wot_sync_json: None,
                contact_card_json: None,
                allow_known_offender_recipient: false,
            },
            &standards,
            None,
            Some(pw),
        )
        .unwrap();
    let recv_res = svc_holder
        .receive_bundle(&send_res.bundle_bytes, &standards, None, Some(pw), false)
        .unwrap();
    let holder_local_id = recv_res.involved_vouchers[0].clone();

    let (claim_res, _) = svc_holder
        .create_guarantor_claim_bundle(
            &holder_local_id,
            &guar_id,
            "40.00",
            &ft_toml,
            None,
            Some("partial claim".into()),
            human_money_core::L2TransferMode::Offline,
            None,
            Some(pw),
        )
        .unwrap();
    let guar_recv = svc_guar
        .receive_bundle(&claim_res.bundle_bytes, &standards, None, Some(pw), false)
        .unwrap();
    assert_eq!(guar_recv.involved_vouchers_details[0].amount, "40.00");
}

#[test]
fn test_relocation_by_delegation_and_revocation_notice() {
    let admin_sk = SigningKey::from_bytes(&[71u8; 32]);
    let lock_sk = SigningKey::from_bytes(&[72u8; 32]);
    let retain_q = encode_quarter(2035, 4).unwrap();
    let entry = sync_client::signed_server_entry_for_test(
        "https://old.host.example/sync.php",
        "https://old.host.example/d",
        &admin_sk,
        lock_sk.verifying_key().to_bytes(),
    );
    let mut cache = BTreeMap::new();
    let base_ts = entry.locator_issued_at;

    // 1. Initial probe at old URL, then relocate via newer signed 5-field delegation
    let p_old = make_signed_probe_result(
        &admin_sk,
        &lock_sk,
        "https://old.host.example/sync.php",
        "https://old.host.example/d",
        base_ts + 100,
        retain_q,
    );
    assert!(upsert_verified_lock_probe(&mut cache, p_old));

    let p_moved1 = make_signed_probe_result(
        &admin_sk,
        &lock_sk,
        "https://moved1.host.example/sync.php",
        "https://moved1.host.example/d",
        base_ts + 200,
        retain_q,
    );
    assert!(upsert_verified_lock_probe(&mut cache, p_moved1));
    assert_eq!(
        resolve_server_locator(&entry, &cache),
        (
            "https://moved1.host.example/sync.php".to_string(),
            "https://moved1.host.example/d".to_string()
        )
    );

    // Stale issued_at cannot overwrite newer delegation
    let p_stale = make_signed_probe_result(
        &admin_sk,
        &lock_sk,
        "https://stale.host.example/sync.php",
        "https://stale.host.example/d",
        base_ts + 150,
        retain_q,
    );
    assert!(!upsert_verified_lock_probe(&mut cache, p_stale));

    // 2. Relocate via signed SyncRevocationNotice pointing to same lock_pub at new URL
    let notice = sync_client::sign_revocation_notice(
        &admin_sk,
        "https://old.host.example/sync.php",
        base_ts + 250,
        base_ts + 300,
        Some("relocated".into()),
        Some(sync_client::SyncReplacementTarget {
            write_url: "https://moved2.host.example/sync.php".into(),
            read_url: "https://moved2.host.example/d".into(),
            drop_pub: hex::encode(admin_sk.verifying_key().as_bytes()),
        }),
    )
    .unwrap();
    let p_moved2 = make_signed_probe_result(
        &admin_sk,
        &lock_sk,
        "https://moved2.host.example/sync.php",
        "https://moved2.host.example/d",
        base_ts + 300,
        retain_q,
    );
    let relocated = try_apply_relocation_from_notice(&mut cache, &entry, &notice, p_moved2)
        .expect("signed relocation notice must update probe cache");
    assert_eq!(relocated.write_url, "https://moved2.host.example/sync.php");
    assert_eq!(
        resolve_server_locator(&entry, &cache),
        (
            "https://moved2.host.example/sync.php".to_string(),
            "https://moved2.host.example/d".to_string()
        )
    );
}

#[test]
fn test_h7_delta_probe_merge_preserves_concurrent_cache_entries() {
    let dir = TestDir::new("l2_lifecycle");
    let pw = "pw";
    let (mut svc, _) =
        test_utils::setup_service_with_profile(dir.path(), &ACTORS.alice, "Alice", pw);
    svc.unlock_session(pw, 600).unwrap();
    let state = AppState::new(svc);
    let session = state.begin_session_op().unwrap();

    let s1_admin = SigningKey::from_bytes(&[31u8; 32]);
    let s1_lock = SigningKey::from_bytes(&[32u8; 32]);
    let s2_admin = SigningKey::from_bytes(&[33u8; 32]);
    let s2_lock = SigningKey::from_bytes(&[34u8; 32]);

    let p1 = make_signed_probe_result(
        &s1_admin,
        &s1_lock,
        "https://s1.example/sync.php",
        "https://s1.example/d",
        100,
        8159,
    );
    let p2 = make_signed_probe_result(
        &s2_admin,
        &s2_lock,
        "https://s2.example/sync.php",
        "https://s2.example/d",
        200,
        8159,
    );
    let p2_key = p2.lock_pub.clone();

    state
        .mutate_internal_lifecycle_for_session(&session, Some(pw), |lc| {
            upsert_verified_lock_probe(&mut lc.l2_probe_cache, p1.clone())
        })
        .unwrap();
    state
        .mutate_internal_lifecycle_for_session(&session, Some(pw), |lc| {
            upsert_verified_lock_probe(&mut lc.l2_probe_cache, p2.clone())
        })
        .unwrap();

    let p1_newer = make_signed_probe_result(
        &s1_admin,
        &s1_lock,
        "https://s1-new.example/sync.php",
        "https://s1-new.example/d",
        300,
        8159,
    );
    state
        .mutate_internal_lifecycle_for_session(&session, Some(pw), |lc| {
            upsert_verified_lock_probe(&mut lc.l2_probe_cache, p1_newer.clone())
        })
        .unwrap();

    let lc = {
        let mut s = state.service.lock().unwrap();
        state.load_internal_lifecycle(&mut s, Some(pw)).unwrap()
    };
    assert!(
        lc.l2_probe_cache.contains_key(&p2_key),
        "H7: concurrent cache entry S2 preserved"
    );
    assert_eq!(
        lc.l2_probe_cache.get(&p1.lock_pub).unwrap().write_url,
        "https://s1-new.example/sync.php"
    );
}

#[test]
fn test_s05_f2_max_pow_ignores_unverified_probes_and_clamps_to_max() {
    let mut lc = InternalLifecycleState::default();
    let lp_unverified = [0x11u8; 32];
    let lp_verified = [0x22u8; 32];
    let lp_unver_hex = hex::encode(lp_unverified);
    let lp_ver_hex = hex::encode(lp_verified);

    lc.l2_probe_cache.insert(
        lp_unver_hex.clone(),
        sync_client::FrontendLockServerProbeResult {
            write_url: "https://evil.example/sync.php".into(),
            read_url: "https://evil.example/d".into(),
            drop_pub: lp_unver_hex.clone(),
            admin_pub: lp_unver_hex.clone(),
            lock_pub: lp_unver_hex,
            delegation_valid: false,
            waf_probe_passed: false,
            selftest_passed: false,
            key_leak_safe: false,
            passed: false,
            latency_ms: 5,
            max_retention_quarter: 8159,
            pow_base_bits: 24,
            allow_pow_tickets: false,
            ticket_pow_bits: 16,
            inode_warning: false,
            used_inodes: 0,
            max_inodes: 1000,
            probed_at_secs: 100,
            last_passed_at_secs: 0,
            delegation: None,
            sunset_at: None,
            error: None,
            max_entries_per_bucket: None,
            max_entries_per_bound_bucket: None,
        },
    );
    assert_eq!(
        max_pow_base_bits_for_servers(&lc, [lp_unverified]),
        humoco_proto::crypto::DEFAULT_LOCK_POW_BASE_BITS,
        "unverified probe must not inflate pow_base_bits"
    );

    lc.l2_probe_cache.insert(
        lp_ver_hex.clone(),
        sync_client::FrontendLockServerProbeResult {
            write_url: "https://good.example/sync.php".into(),
            read_url: "https://good.example/d".into(),
            drop_pub: lp_ver_hex.clone(),
            admin_pub: lp_ver_hex.clone(),
            lock_pub: lp_ver_hex,
            delegation_valid: true,
            waf_probe_passed: true,
            selftest_passed: true,
            key_leak_safe: true,
            passed: true,
            latency_ms: 5,
            max_retention_quarter: 8159,
            pow_base_bits: 99,
            allow_pow_tickets: false,
            ticket_pow_bits: 16,
            inode_warning: false,
            used_inodes: 0,
            max_inodes: 1000,
            probed_at_secs: 100,
            last_passed_at_secs: 100,
            delegation: None,
            sunset_at: None,
            error: None,
            max_entries_per_bucket: None,
            max_entries_per_bound_bucket: None,
        },
    );
    assert_eq!(
        max_pow_base_bits_for_servers(&lc, [lp_verified]),
        humoco_proto::crypto::MAX_LOCK_POW_BITS,
        "verified probe pow_base_bits must clamp to MAX_LOCK_POW_BITS"
    );
}

#[test]
fn test_s05_f11_record_equivocation_and_refresh_cache_revokes_admin_pub_and_updates_cache() {
    let dir = TestDir::new("l2_lifecycle");
    let pw = "pw";
    let (mut svc, _) =
        test_utils::setup_service_with_profile(dir.path(), &ACTORS.alice, "Alice", pw);
    svc.unlock_session(pw, 600).unwrap();

    let admin_sk = SigningKey::from_bytes(&[161u8; 32]);
    let lock_sk = SigningKey::from_bytes(&[162u8; 32]);
    let admin_pub = admin_sk.verifying_key().to_bytes();
    let lock_pub = lock_sk.verifying_key().to_bytes();

    let probe = make_signed_probe_result(
        &admin_sk,
        &lock_sk,
        "https://equiv.example/sync.php",
        "https://equiv.example/d",
        100,
        8159,
    );
    let mut probe_cache = BTreeMap::new();
    probe_cache.insert(probe.lock_pub.clone(), probe);

    let make_rcpt = |child: [u8; 32], eh: [u8; 32]| {
        let mut r = LockReceipt {
            kind: LockReceiptKind::FirstWrite,
            lock_pub,
            bucket: [1u8; 32],
            slot: [2u8; 32],
            child_lock: child,
            entry_hash: eh,
            retain_until_quarter: 8159,
            write_seq: 1,
            bucket_head: [3u8; 32],
            recipient_nonce: [4u8; 32],
            sig: [0u8; 64],
        };
        r.sig = lock_sk.sign(&r.digest()).to_bytes();
        r
    };
    let eq = EquivocationProof {
        receipt_a: make_rcpt([0xAAu8; 32], [0x11u8; 32]),
        receipt_b: make_rcpt([0xBBu8; 32], [0x22u8; 32]),
    };

    let state = AppState::new(svc);
    {
        let mut s = state.lock_service().unwrap();
        let newly = record_equivocation_and_refresh_cache(
            &state,
            &mut s,
            &probe_cache,
            &[],
            &eq,
            1_760_000_000,
            Some(pw),
        )
        .unwrap();
        assert!(newly);

        s.lock_session();
        let cached = state
            .get_or_load_server_offender_list(&mut s, None)
            .unwrap();
        assert!(
            cached.is_lock_pub_revoked(&lock_pub),
            "S05-F11: lock_pub must be revoked in refreshed cache"
        );
        assert!(
            cached.is_admin_pub_revoked(&admin_pub),
            "S05-F11: ADR-10 admin_pub must be revoked via probe_cache delegation"
        );
    }
}

#[test]
fn test_s04_s05_same_child_lock_distinct_entry_hash_and_dedup() {
    let dir = TestDir::new("l2_lifecycle");
    let pw = "pw";
    let (mut svc, _) =
        test_utils::setup_service_with_profile(dir.path(), &ACTORS.alice, "Alice", pw);
    svc.unlock_session(pw, 600).unwrap();

    let make_rcpt = |sk: &SigningKey, child: [u8; 32], eh: [u8; 32]| {
        let mut r = LockReceipt {
            kind: LockReceiptKind::FirstWrite,
            lock_pub: sk.verifying_key().to_bytes(),
            bucket: [1u8; 32],
            slot: [2u8; 32],
            child_lock: child,
            entry_hash: eh,
            retain_until_quarter: 8159,
            write_seq: 1,
            bucket_head: [3u8; 32],
            recipient_nonce: [4u8; 32],
            sig: [0u8; 64],
        };
        r.sig = sk.sign(&r.digest()).to_bytes();
        r
    };

    let make_wot_del = |admin_sk: &SigningKey, lock_pub: &[u8; 32], url: &str| {
        let probe = make_signed_probe_result(
            admin_sk,
            &SigningKey::from_bytes(lock_pub),
            url,
            "https://equiv.example/d",
            100,
            8159,
        );
        let mut del = sync_delegation_to_wot(probe.delegation.as_ref().unwrap()).unwrap();
        del.lock_pub = *lock_pub;
        let msg = del.canonical_message();
        del.sig = admin_sk.sign(msg.as_bytes()).to_bytes();
        del
    };

    let admin_sk1 = SigningKey::from_bytes(&[171u8; 32]);
    let lock_sk1 = SigningKey::from_bytes(&[172u8; 32]);
    let admin_pub1 = admin_sk1.verifying_key().to_bytes();
    let lock_pub1 = lock_sk1.verifying_key().to_bytes();
    let del1 = make_wot_del(&admin_sk1, &lock_pub1, "https://equiv1.example/sync.php");
    let eq_same_child = EquivocationProof {
        receipt_a: make_rcpt(&lock_sk1, [0xCCu8; 32], [0x11u8; 32]),
        receipt_b: make_rcpt(&lock_sk1, [0xCCu8; 32], [0x22u8; 32]),
    };

    let newly1 = record_equivocation_proof(
        &mut svc,
        Some(del1.clone()),
        &eq_same_child,
        1_760_000_000,
        Some(pw),
    )
    .expect("S04: same child_lock with distinct entry_hash must be accepted");
    assert!(newly1);

    let list1 = load_server_offender_list(&mut svc, Some(pw)).unwrap();
    assert!(list1.is_lock_pub_revoked(&lock_pub1));
    assert!(list1.is_admin_pub_revoked(&admin_pub1));
    assert_eq!(list1.records.len(), 1);

    let newly_dup = record_equivocation_proof(
        &mut svc,
        Some(del1),
        &eq_same_child,
        1_760_000_005,
        Some(pw),
    )
    .unwrap();
    assert!(!newly_dup);
    assert_eq!(
        load_server_offender_list(&mut svc, Some(pw))
            .unwrap()
            .records
            .len(),
        1
    );

    let admin_sk2 = SigningKey::from_bytes(&[173u8; 32]);
    let lock_sk2 = SigningKey::from_bytes(&[174u8; 32]);
    let admin_pub2 = admin_sk2.verifying_key().to_bytes();
    let lock_pub2 = lock_sk2.verifying_key().to_bytes();
    let eq2 = EquivocationProof {
        receipt_a: make_rcpt(&lock_sk2, [0xAAu8; 32], [0x31u8; 32]),
        receipt_b: make_rcpt(&lock_sk2, [0xBBu8; 32], [0x32u8; 32]),
    };
    assert!(record_equivocation_proof(&mut svc, None, &eq2, 1_760_000_010, Some(pw)).unwrap());
    assert!(!record_equivocation_proof(&mut svc, None, &eq2, 1_760_000_011, Some(pw)).unwrap());
    let del2 = make_wot_del(&admin_sk2, &lock_pub2, "https://equiv2.example/sync.php");
    assert!(
        record_equivocation_proof(&mut svc, Some(del2.clone()), &eq2, 1_760_000_012, Some(pw))
            .unwrap()
    );
    assert!(
        !record_equivocation_proof(&mut svc, Some(del2), &eq2, 1_760_000_013, Some(pw)).unwrap()
    );
    let list_final = load_server_offender_list(&mut svc, Some(pw)).unwrap();
    assert!(list_final.is_lock_pub_revoked(&lock_pub2));
    assert!(list_final.is_admin_pub_revoked(&admin_pub2));
    assert_eq!(list_final.records.len(), 3);
}

#[test]
fn wave5_collect_and_record_equivocations_scopes_by_bucket_and_rejects_same_bucket_conflict() {
    use human_money_core::humoco_proto::{derive_bucket, LockReceipt, LockReceiptKind};

    let dir = TestDir::new("l2_lifecycle");
    let pw = "pw-bucket-equiv";
    let (mut svc, _) =
        test_utils::setup_service_with_profile(dir.path(), &test_utils::ACTORS.alice, "Alice", pw);
    svc.unlock_session(pw, 600).unwrap();
    let state = AppState::new(svc);
    let srv_sk = SigningKey::from_bytes(&[88u8; 32]);
    let lp = srv_sk.verifying_key().to_bytes();
    let retain_q = encode_quarter(2035, 4).unwrap();
    let make_fw = |anchor: [u8; 32], eh_byte: u8| {
        let mut r = LockReceipt {
            kind: LockReceiptKind::FirstWrite,
            lock_pub: lp,
            bucket: derive_bucket(&anchor, &lp),
            slot: [0xAAu8; 32],
            child_lock: [0x11u8; 32],
            entry_hash: [eh_byte; 32],
            retain_until_quarter: retain_q,
            write_seq: 1,
            bucket_head: [0x22u8; 32],
            recipient_nonce: [0x33u8; 32],
            sig: [0u8; 64],
        };
        r.sig = srv_sk.sign(&r.digest()).to_bytes();
        r
    };

    let r_anchor_a = make_fw([0x01u8; 32], 0x10);
    let r_anchor_b = make_fw([0x02u8; 32], 0x20);
    let mut service = state.lock_service().unwrap();
    let (proofs_cross, locks_cross, list_after_cross) = super::collect_and_record_equivocations(
        &state,
        &mut service,
        &BTreeMap::new(),
        &[],
        &[],
        &[r_anchor_a.clone(), r_anchor_b],
        1_760_000_000,
        Some(pw),
    )
    .unwrap();
    assert!(proofs_cross.is_empty() && locks_cross.is_empty());
    assert!(!list_after_cross.is_lock_pub_revoked(&lp));

    let r_conflict_a = make_fw([0x01u8; 32], 0x99);
    let (proofs_same, locks_same, list_after_same) = super::collect_and_record_equivocations(
        &state,
        &mut service,
        &BTreeMap::new(),
        &[],
        &[],
        &[r_anchor_a, r_conflict_a],
        1_760_000_001,
        Some(pw),
    )
    .unwrap();
    assert_eq!(proofs_same.len(), 1);
    assert!(locks_same.contains(&lp));
    assert!(list_after_same.is_lock_pub_revoked(&lp));
}

#[test]
fn w7_02_collect_all_equivocation_proofs_returns_every_offender_and_skips_honest() {
    use human_money_core::humoco_proto::{derive_bucket, LockReceipt, LockReceiptKind};

    let s1_sk = SigningKey::from_bytes(&[71u8; 32]);
    let s2_sk = SigningKey::from_bytes(&[72u8; 32]);
    let honest_sk = SigningKey::from_bytes(&[73u8; 32]);
    let anchor = [0x44u8; 32];
    let retain_q = encode_quarter(2035, 4).unwrap();
    let mk_fw = |sk: &SigningKey, slot_b: u8, eh_b: u8| {
        let lp = sk.verifying_key().to_bytes();
        let mut r = LockReceipt {
            kind: LockReceiptKind::FirstWrite,
            lock_pub: lp,
            bucket: derive_bucket(&anchor, &lp),
            slot: [slot_b; 32],
            child_lock: [eh_b; 32],
            entry_hash: [eh_b; 32],
            retain_until_quarter: retain_q,
            write_seq: 1,
            bucket_head: [0x22u8; 32],
            recipient_nonce: [0x33u8; 32],
            sig: [0u8; 64],
        };
        r.sig = sk.sign(&r.digest()).to_bytes();
        r
    };

    let s1_a = mk_fw(&s1_sk, 0x01, 0x10);
    let s1_b = mk_fw(&s1_sk, 0x01, 0x11);
    let s2_a = mk_fw(&s2_sk, 0x02, 0x20);
    let s2_b = mk_fw(&s2_sk, 0x02, 0x21);
    let honest_a = mk_fw(&honest_sk, 0x03, 0x30);
    let honest_dup = mk_fw(&honest_sk, 0x03, 0x30);

    assert!(super::collect_all_equivocation_proofs(&[
        s1_a.clone(),
        s2_a.clone(),
        honest_a.clone(),
        honest_dup.clone(),
    ])
    .is_empty());

    let proofs =
        super::collect_all_equivocation_proofs(&[s1_a, s1_b, s2_a, s2_b, honest_a, honest_dup]);
    assert_eq!(proofs.len(), 2);
    let pks: std::collections::HashSet<_> = proofs
        .iter()
        .map(|p| {
            p.verify().expect("returned proof must verify");
            p.receipt_a.lock_pub
        })
        .collect();
    assert!(pks.contains(&s1_sk.verifying_key().to_bytes()));
    assert!(pks.contains(&s2_sk.verifying_key().to_bytes()));
    assert!(!pks.contains(&honest_sk.verifying_key().to_bytes()));
}

#[test]
fn f09_f16_equivocation_revokes_admin_via_manifest_and_revokes_finality_on_record_and_session_start(
) {
    use human_money_core::humoco_proto::{derive_bucket, encode_quarter, AnchorManifest};
    use human_money_core::models::profile::{FinalizedHopEntry, PublicProfile};
    use human_money_core::models::voucher::{NewVoucherData, ValueDefinition};

    let dir = TestDir::new("f09_f16");
    let pw = "pw";
    let (mut svc, _) =
        test_utils::setup_service_with_profile(dir.path(), &ACTORS.alice, "Alice", pw);
    svc.unlock_session(pw, 600).unwrap();

    let admin_sk = SigningKey::from_bytes(&[0x81; 32]);
    let lock_sk = SigningKey::from_bytes(&[0x82; 32]);
    let lock_pub = lock_sk.verifying_key().to_bytes();
    let admin_pub = admin_sk.verifying_key().to_bytes();
    let retain_q = encode_quarter(2035, 4).unwrap();
    let srv_entry = sync_client::signed_server_entry_for_test(
        "https://offender.example/sync.php",
        "https://offender.example/d",
        &admin_sk,
        lock_pub,
    );
    let manifest = AnchorManifest {
        server: srv_entry,
        creator_root_pub: SigningKey::from_bytes(&[0x99; 32])
            .verifying_key()
            .to_bytes(),
        issued_at_ms: 1_760_000_000_000,
        retain_until_quarter: retain_q,
    };
    let aid = manifest.anchor_id().unwrap();
    let my_id = svc.with_wallet(|w| w.get_user_id().to_string()).unwrap();
    let created = svc
        .create_new_voucher(
            human_money_core::BUILTIN_MINUTO_V1_TOML,
            NewVoucherData {
                creator_profile: PublicProfile {
                    id: Some(my_id),
                    ..Default::default()
                },
                nominal_value: ValueDefinition {
                    amount: "50".into(),
                    ..Default::default()
                },
                layer2_anchor: None,
                ..Default::default()
            },
            Some(pw),
        )
        .unwrap();
    let init_t_id = created.transactions[0].t_id.clone();
    let hop_t_id = format!("{}_hop1", init_t_id);
    let hop_entry = FinalizedHopEntry {
        child_lock: hex::encode([0x11; 32]),
        entry_hash: hex::encode([0x22; 32]),
    };

    {
        let (w, _) = svc.get_unlocked_mut_for_test();
        if let Some(inst) = w.voucher_store.vouchers.values_mut().next() {
            inst.voucher.layer2_anchor = Some(aid);
        }
        w.profile
            .l2_anchor_manifests
            .insert(hex::encode(aid), manifest.clone());
        w.profile
            .l2_finalized_hops
            .entry(init_t_id.clone())
            .or_default()
            .insert(hop_t_id.clone(), hop_entry.clone());
    }
    svc.flush_wallet_and_seal_for_test(Some(pw)).unwrap();

    let mk_rcpt = |child_b: u8, eh_b: u8| {
        let mut r = LockReceipt {
            kind: LockReceiptKind::FirstWrite,
            lock_pub,
            bucket: derive_bucket(&aid, &lock_pub),
            slot: [0x01; 32],
            child_lock: [child_b; 32],
            entry_hash: [eh_b; 32],
            retain_until_quarter: retain_q,
            write_seq: 1,
            bucket_head: [0x22; 32],
            recipient_nonce: [0x33; 32],
            sig: [0u8; 64],
        };
        r.sig = lock_sk.sign(&r.digest()).to_bytes();
        r
    };
    let eq = EquivocationProof {
        receipt_a: mk_rcpt(0xAA, 0x11),
        receipt_b: mk_rcpt(0xBB, 0x22),
    };

    let state = AppState::new(svc);
    {
        let mut s = state.lock_service().unwrap();
        // F09: cold/empty probe_cache MUST still extract admin_pub from manifest!
        let newly = record_equivocation_and_refresh_cache(
            &state,
            &mut s,
            &BTreeMap::new(),
            &[&manifest],
            &eq,
            1_760_000_000,
            Some(pw),
        )
        .unwrap();
        assert!(newly);
        let cached = state
            .get_or_load_server_offender_list(&mut s, Some(pw))
            .unwrap();
        assert!(
            cached.is_admin_pub_revoked(&admin_pub),
            "F09: admin_pub must be revoked via manifest fallback when probe_cache is empty"
        );
        // F16 part 1: finality revoked immediately upon recording equivocation
        let fin_empty = s
            .with_wallet(|w| w.profile.l2_finalized_hops.get(&init_t_id).cloned())
            .unwrap();
        assert!(
            fin_empty.is_none_or(|map| !map.contains_key(&hop_t_id)),
            "F16: L2 finality must be revoked immediately upon equivocation recording"
        );

        // Simulate backup restore re-introducing finalized hop while offender is already on disk,
        // then run session start sweep (`initialize_profile_session`).
        {
            let (w, _) = s.get_unlocked_mut_for_test();
            w.profile
                .l2_finalized_hops
                .entry(init_t_id.clone())
                .or_default()
                .insert(hop_t_id.clone(), hop_entry);
        }
        s.flush_wallet_and_seal_for_test(Some(pw)).unwrap();
        state.initialize_profile_session(&mut s, pw).unwrap();
        let after_sweep = s
            .with_wallet(|w| w.profile.l2_finalized_hops.get(&init_t_id).cloned())
            .unwrap();
        assert!(
            after_sweep.is_none_or(|map| !map.contains_key(&hop_t_id)),
            "F16: session start must idempotently revoke restored L2 finality for known offenders"
        );
    }
}
