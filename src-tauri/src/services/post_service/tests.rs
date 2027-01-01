use std::collections::HashMap;

use chrono::Utc;
use human_money_core::models::secure_container::{ContainerConfig, PrivacyMode};
use humoco_market::ThreadContext;

use super::*;
use crate::models::{
    FrontendAdInput, FrontendContact, FrontendSaveMyMarketProfileRequest, FrontendSyncDescriptor,
    FrontendThreadContext, FrontendUserProfile, TransactionRecord,
};
use crate::services::fs_helpers::TempDirGuard;
use crate::services::market_service::{
    save_my_market_profile_impl, set_card_published_impl, upsert_ad_impl,
};
use crate::services::sync_engine::{probe_public_sync_impl, save_public_sync_impl};
use crate::test_support::{
    create_test_state, setup_test_app, temp_test_dir, MockSyncServer, ALICE_PHRASE, BOB_PHRASE,
};

const ADMIN_A: &str = "a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1";
const ADMIN_B: &str = "1111111111111111111111111111111111111111111111111111111111111111";
const DROP_PUB_A: &str = ADMIN_A;
const DROP_PUB_B: &str = ADMIN_B;

struct TwoPartySyncFixture {
    alice_state: AppState,
    bob_state: AppState,
    alice_did: String,
    bob_did: String,
    #[allow(dead_code)]
    // Keeps MockSyncServer HTTP background task alive for the fixture's lifetime.
    server_a: MockSyncServer,
    #[allow(dead_code)]
    server_b: MockSyncServer,
    bob_syncs: Vec<FrontendSyncDescriptor>,
}

fn wallet_user_id(state: &AppState) -> String {
    state
        .service
        .lock()
        .unwrap()
        .with_wallet(|w| w.get_user_id().to_string())
        .unwrap()
}

fn make_sync_desc(
    write_url: &str,
    server: &MockSyncServer,
    drop_pub: &str,
    access_pubkey: &str,
) -> FrontendSyncDescriptor {
    FrontendSyncDescriptor {
        write_url: write_url.to_string(),
        read_url: format!("{}/{}", server.base_url, server.data_dir),
        slot_id: (!access_pubkey.is_empty()).then(|| access_pubkey.to_string()),
        drop_pub: drop_pub.to_string(),
        last_seen_at: None,
        last_error_at: None,
        fail_count: 0,
        status: "active".to_string(),
        last_probed_at: None,
        ..Default::default()
    }
}

fn save_test_contact(
    state: &AppState,
    did: &str,
    first_name: &str,
    trust_level: Option<u8>,
    syncs: Vec<FrontendSyncDescriptor>,
    password: &str,
) {
    let mut s = state.service.lock().unwrap();
    let contact = FrontendContact {
        did: did.to_string(),
        profile: FrontendUserProfile {
            first_name: Some(first_name.to_string()),
            ..Default::default()
        },
        tags: vec![],
        added_at: Utc::now().to_rfc3339(),
        notes: None,
        trust_level,
        desired_hops: Some(3),
        has_peer_list: false,
        peer_list_updated_at: None,
        is_mutual_contact: false,
        syncs,
        group_id: None,
        account_label: None,
        group_name: None,
    };
    state.save_contact(&mut s, contact, Some(password)).unwrap();
}

fn load_freetaler_std_map() -> (String, HashMap<String, String>) {
    let standard_toml = human_money_core::test_utils::REGULAR_TEST_STANDARD_TOML.clone();
    let mut std_map = HashMap::new();
    std_map.insert(
        human_money_core::test_utils::REGULAR_TEST_STANDARD
            .0
            .immutable
            .identity
            .uuid
            .clone(),
        standard_toml.clone(),
    );
    (standard_toml, std_map)
}

fn create_freetaler_voucher(
    state: &AppState,
    creator_did: &str,
    amount: &str,
    layer2_anchor: Option<[u8; 32]>,
    password: &str,
) -> String {
    let (standard_toml, _) = load_freetaler_std_map();
    let mut s = state.service.lock().unwrap();
    let voucher = s
        .create_new_voucher(
            &standard_toml,
            human_money_core::NewVoucherData {
                creator_profile: human_money_core::models::profile::PublicProfile {
                    id: Some(creator_did.to_string()),
                    first_name: Some("Alice".to_string()),
                    ..Default::default()
                },
                nominal_value: human_money_core::models::voucher::ValueDefinition {
                    amount: amount.to_string(),
                    unit: "Taler".to_string(),
                    ..Default::default()
                },
                validity_duration: Some("P1Y".to_string()),
                non_redeemable_test_voucher: false,
                collateral: None,
                layer2_anchor,
                required_signatures: std::collections::BTreeMap::new(),
            },
            Some(password),
        )
        .unwrap();
    human_money_core::Wallet::calculate_local_instance_id(&voucher, creator_did).unwrap()
}

fn create_and_record_transfer_bundle(
    state: &AppState,
    recipient_did: &str,
    local_id: &str,
    amount: &str,
    std_map: &HashMap<String, String>,
    password: &str,
) -> (String, Vec<u8>) {
    let sender_did = wallet_user_id(state);
    let transfer_req = human_money_core::wallet::types::MultiTransferRequest {
        recipient_id: recipient_did.to_string(),
        sources: vec![human_money_core::wallet::types::SourceTransfer {
            local_instance_id: local_id.to_string(),
            amount_to_send: amount.to_string(),
        }],
        notes: Some("Post transfer test".to_string()),
        sender_profile_name: Some("Alice".to_string()),
        use_privacy_mode: Some(true),
        wot_sync_json: None,
        contact_card_json: None,
        allow_known_offender_recipient: false,
    };
    let mut s = state.service.lock().unwrap();
    let bundle_res = s
        .create_transfer_bundle(transfer_req, std_map, None, Some(password))
        .unwrap();
    let record = TransactionRecord {
        id: bundle_res.bundle_id.clone(),
        direction: "sent".to_string(),
        recipient_id: recipient_did.to_string(),
        sender_id: sender_did,
        timestamp: Utc::now().to_rfc3339(),
        summable_amounts: HashMap::new(),
        countable_items: HashMap::new(),
        involved_vouchers: vec![local_id.to_string()],
        involved_sources_details: None,
        bundle_data: Vec::new(),
        bundle_id: bundle_res.bundle_id.clone(),
        notes: None,
        sender_profile_name: Some("Alice".to_string()),
        acknowledged_at: None,
        manual_received_confirmed_at: None,
    };
    state
        .record_outgoing_transactions_with_batch(
            &mut s,
            vec![(record, bundle_res.bundle_bytes.clone())],
            Some(password),
        )
        .unwrap();
    (bundle_res.bundle_id, bundle_res.bundle_bytes)
}

async fn setup_test_sync(
    server: &MockSyncServer,
    drop_pub: &str,
    password: &str,
    state: &AppState,
) -> (String, crate::models::FrontendPublicSyncInfo) {
    let write_url = format!("{}/sync.php", server.base_url);
    let read_url = format!("{}/{}", server.base_url, server.data_dir);
    let info = probe_public_sync_impl(write_url.clone(), Some(password.to_string()), state)
        .await
        .unwrap();
    server
        .members
        .lock()
        .unwrap()
        .push(info.access_pubkey.clone());
    let saved = save_public_sync_impl(
        write_url.clone(),
        read_url,
        drop_pub.to_string(),
        None,
        true,
        Some(password.to_string()),
        state,
    )
    .await
    .unwrap();
    (write_url, saved)
}

async fn setup_two_party_sync_fixture(
    base_dir: &std::path::Path,
    password: &str,
    trust_level: Option<u8>,
    register_cross_members: bool,
) -> TwoPartySyncFixture {
    let alice_state = create_test_state(setup_test_app(
        &base_dir.join("alice"),
        "Alice",
        ALICE_PHRASE,
        password,
    ));
    let bob_state = create_test_state(setup_test_app(
        &base_dir.join("bob"),
        "Bob",
        BOB_PHRASE,
        password,
    ));
    let alice_did = wallet_user_id(&alice_state);
    let bob_did = wallet_user_id(&bob_state);

    let server_a = MockSyncServer::start("d-alice".to_string(), ADMIN_A.to_string()).await;
    let server_b = MockSyncServer::start("d-bob".to_string(), ADMIN_B.to_string()).await;
    let (url_a, alice_drop) = setup_test_sync(&server_a, DROP_PUB_A, password, &alice_state).await;
    let (url_b, bob_drop) = setup_test_sync(&server_b, DROP_PUB_B, password, &bob_state).await;

    if register_cross_members {
        let alice_probe_b =
            probe_public_sync_impl(url_b.clone(), Some(password.to_string()), &alice_state)
                .await
                .unwrap();
        server_b
            .members
            .lock()
            .unwrap()
            .push(alice_probe_b.access_pubkey);
        let bob_probe_a =
            probe_public_sync_impl(url_a.clone(), Some(password.to_string()), &bob_state)
                .await
                .unwrap();
        server_a
            .members
            .lock()
            .unwrap()
            .push(bob_probe_a.access_pubkey);
    }

    let alice_syncs = vec![make_sync_desc(
        &url_a,
        &server_a,
        DROP_PUB_A,
        &alice_drop.access_pubkey,
    )];
    let bob_syncs = vec![make_sync_desc(
        &url_b,
        &server_b,
        DROP_PUB_B,
        &bob_drop.access_pubkey,
    )];

    save_test_contact(
        &alice_state,
        &bob_did,
        "Bob",
        trust_level,
        bob_syncs.clone(),
        password,
    );
    save_test_contact(
        &bob_state,
        &alice_did,
        "Alice",
        trust_level,
        alice_syncs.clone(),
        password,
    );

    upload_own_post_acl_for_test(&alice_state, password).await;
    upload_own_post_acl_for_test(&bob_state, password).await;

    TwoPartySyncFixture {
        alice_state,
        bob_state,
        alice_did,
        bob_did,
        server_a,
        server_b,
        bob_syncs,
    }
}

async fn upload_own_post_acl_for_test(state: &AppState, password: &str) {
    let client = crate::sync_client::create_sync_http_client();
    let session = state.begin_session_op().unwrap();
    let mut ps = load_post_state(state, Some(password)).unwrap();
    let errs = super::sync_post_acl_to_own_servers(
        &client,
        state,
        &session,
        &mut ps,
        true,
        Some(password),
    )
    .await;
    assert!(
        errs.is_empty(),
        "upload_own_post_acl_for_test errors: {:?}",
        errs
    );
    save_post_state(state, &ps, Some(password)).unwrap();
}

async fn publish_seller_profile(
    state: &AppState,
    name: &str,
    skills: Vec<humoco_market::Skill>,
    password: &str,
) {
    save_my_market_profile_impl(
        FrontendSaveMyMarketProfileRequest {
            profile: FrontendUserProfile {
                first_name: Some(name.to_string()),
                ..Default::default()
            },
            visibility: Default::default(),
            skills,
            max_hops: 2,
            validity_years: 2,
            allow_inquiries: true,
            published: None,
        },
        Some(password.to_string()),
        state,
    )
    .unwrap();
    set_card_published_impl(true, Some(password.to_string()), state)
        .await
        .unwrap();
}

fn create_test_offer_ad(
    state: &AppState,
    title: &str,
    text: Option<&str>,
    pricing: Option<&str>,
    password: &str,
) -> String {
    let prof = upsert_ad_impl(
        FrontendAdInput {
            id: None,
            kind: humoco_market::AdKind::Offer,
            category: Default::default(),
            title: title.to_string(),
            text: text.map(str::to_string),
            pricing: pricing.map(str::to_string),
            duration_days: 30,
            allow_inquiries: true,
            is_remote: false,
            image_webp_data_uri: None,
            extra_images: None,
            event_at: None,
            event_all_day: false,
            event_location: None,
            event_coordinates: None,
            published: Some(true),
        },
        Some(password.to_string()),
        state,
    )
    .unwrap();
    prof.ads[0].id.clone()
}

fn dummy_known_offender_proof(
    proof_id: &str,
    offender_id: &str,
    reporter_id: &str,
) -> human_money_core::models::conflict::ProofStoreEntry {
    use human_money_core::models::conflict::{ConflictRole, ProofOfDoubleSpend, ProofStoreEntry};
    ProofStoreEntry {
        proof: ProofOfDoubleSpend {
            schema_version: 1,
            proof_id: proof_id.to_string(),
            offender_id: offender_id.to_string(),
            fork_point_prev_hash: "00".repeat(32),
            ds_tag: "11".repeat(32),
            conflicting_transactions: Vec::new(),
            fingerprints: Vec::new(),
            relay_evidence: None,
            deletable_at: "2099-01-01T00:00:00Z".to_string(),
            reporter_id: reporter_id.to_string(),
            report_timestamp: "2026-01-01T00:00:00Z".to_string(),
            reporter_signature: "sig".to_string(),
            affected_voucher_name: None,
            voucher_standard_uuid: None,
            resolutions: None,
            non_redeemable_test_voucher: false,
        },
        local_override: false,
        local_note: None,
        conflict_role: ConflictRole::default(),
        origin: Default::default(),
    }
}

fn insert_inbox_post_boxes(
    recipient_state: &AppState,
    server: &MockSyncServer,
    boxes: &[humoco_market::PostBoxEntry],
    password: &str,
) {
    let spk = {
        let mut s = recipient_state.service.lock().unwrap();
        let ctx =
            crate::services::common::SyncIdentityContext::from_service(&s, Some(password)).unwrap();
        let pol = recipient_state
            .get_or_load_security_policy(&mut s, Some(password))
            .unwrap();
        let desc = humoco_market::DropDescriptor {
            write_url: pol.public_syncs[0].write_url.clone(),
            read_url: pol.public_syncs[0].read_url.clone(),
            slot_id: Some(pol.public_syncs[0].access_pubkey.clone()),
            drop_pub: pol.public_syncs[0].drop_pub.clone(),
        };
        crate::services::common::DropChannelSigner::from_identity(&ctx, &desc)
            .derive_slot_pubkey()
            .unwrap()
    };
    server
        .post_boxes
        .lock()
        .unwrap()
        .entry(spk)
        .or_default()
        .extend(boxes.iter().cloned());
}

fn build_test_anchor_manifest_and_probe_cache() -> (
    human_money_core::humoco_proto::AnchorManifest,
    [u8; 32],
    std::collections::BTreeMap<String, crate::sync_client::FrontendLockServerProbeResult>,
) {
    use ed25519_dalek::{Signer, SigningKey};
    use human_money_core::humoco_proto::{encode_quarter, AnchorManifest};

    let s1_sk = SigningKey::from_bytes(&[61u8; 32]);
    let creator_root_sk = SigningKey::from_bytes(&[63u8; 32]);
    let manifest = AnchorManifest {
        server: crate::sync_client::signed_server_entry_for_test(
            "https://post-lock-1.example/sync.php",
            "https://post-lock-1.example/d",
            &s1_sk,
            s1_sk.verifying_key().to_bytes(),
        ),
        creator_root_pub: creator_root_sk.verifying_key().to_bytes(),
        issued_at_ms: 1_760_000_000_000,
        retain_until_quarter: encode_quarter(2035, 4).unwrap(),
    };
    let anchor_id = manifest.anchor_id().unwrap();
    let mut cache = std::collections::BTreeMap::new();
    {
        let srv = &manifest.server;
        let sk = &s1_sk;
        let admin_hex = hex::encode(srv.admin_pub);
        let lock_hex = hex::encode(srv.lock_pub);
        let msg = humoco_market::format_lock_delegate_signature_message(
            &admin_hex,
            &lock_hex,
            &srv.write_url,
            &srv.read_url,
            1_760_000_000,
        );
        let sig = hex::encode(sk.sign(msg.as_bytes()).to_bytes());
        cache.insert(
            lock_hex.clone(),
            crate::sync_client::FrontendLockServerProbeResult {
                write_url: srv.write_url.clone(),
                read_url: srv.read_url.clone(),
                drop_pub: admin_hex.clone(),
                admin_pub: admin_hex.clone(),
                lock_pub: lock_hex.clone(),
                delegation_valid: true,
                waf_probe_passed: true,
                selftest_passed: true,
                key_leak_safe: true,
                passed: true,
                latency_ms: 5,
                max_retention_quarter: manifest.retain_until_quarter,
                pow_base_bits: human_money_core::humoco_proto::crypto::DEFAULT_LOCK_POW_BASE_BITS,
                allow_pow_tickets: true,
                ticket_pow_bits: 16,
                inode_warning: false,
                used_inodes: 0,
                max_inodes: 50_000,
                probed_at_secs: 1_760_000_000,
                last_passed_at_secs: 1_760_000_000,
                delegation: Some(crate::sync_client::SyncLockDelegationDto {
                    admin_pub: admin_hex,
                    lock_pub: lock_hex,
                    write_url: srv.write_url.clone(),
                    read_url: srv.read_url.clone(),
                    issued_at: 1_760_000_000,
                    sig,
                }),
                sunset_at: None,
                error: None,
                max_entries_per_bucket: None,
                max_entries_per_bound_bucket: None,
            },
        );
    }
    (manifest, anchor_id, cache)
}

#[tokio::test]
async fn test_dual_delivery_payment_and_receipt_idempotency_sst_v4() {
    let dir_guard = TempDirGuard(temp_test_dir("dual_delivery_test"));
    let password = "TestPassword123!";
    let fix = setup_two_party_sync_fixture(&dir_guard.0, password, Some(2), true).await;

    let (_, std_map) = load_freetaler_std_map();
    let local_id =
        create_freetaler_voucher(&fix.alice_state, &fix.alice_did, "100", None, password);
    let (bundle_id, bundle_bytes) = create_and_record_transfer_bundle(
        &fix.alice_state,
        &fix.bob_did,
        &local_id,
        "20",
        &std_map,
        password,
    );

    // 1. Depositing twice reuses identical msg_id and box without rebuilding bundle.
    let dep1 = deposit_transfer_to_post_impl(
        bundle_id.clone(),
        Some(password.to_string()),
        &fix.alice_state,
    )
    .await
    .unwrap();
    assert_eq!(dep1.deposited_to, 1, "errors: {:?}", dep1.errors);
    assert_eq!(dep1.recipient_deposited_to, 1);
    assert!(dep1.errors.is_empty(), "errors: {:?}", dep1.errors);
    let dep2 = deposit_transfer_to_post_impl(
        bundle_id.clone(),
        Some(password.to_string()),
        &fix.alice_state,
    )
    .await
    .unwrap();
    assert_eq!(dep1.msg_id, dep2.msg_id);

    let post_state_alice = load_post_state(&fix.alice_state, Some(password)).unwrap();
    assert_eq!(post_state_alice.outbox_entries.len(), 1);
    assert_eq!(
        post_state_alice.outbox_entries[0].bundle_id.as_deref(),
        Some(bundle_id.as_str())
    );

    // 2. Bob syncs and receives payment + queues receipt.
    let bob_sync = sync_post_channels_impl(
        None,
        None,
        Some(&std_map),
        Some(password.to_string()),
        &fix.bob_state,
    )
    .await
    .unwrap();
    assert_eq!(bob_sync.imported_payments, 1);

    // 3. Re-importing same bundle offline is idempotently rejected with exact BundleAlreadyProcessed.
    let offline_import_attempt = {
        let mut s = fix.bob_state.service.lock().unwrap();
        s.receive_bundle(&bundle_bytes, &std_map, None, Some(password), false)
    };
    assert!(
        matches!(
            offline_import_attempt,
            Err(human_money_core::Error::BundleAlreadyProcessed {
                bundle_id: ref actual_id
            }) if actual_id == &bundle_id
        ),
        "Duplicate import must return BundleAlreadyProcessed, got {:?}",
        offline_import_attempt
    );

    // 4. Alice syncs receipt, persists `acknowledged_at` on sent TransactionRecord, and prunes outbox.
    let alice_sync = sync_post_channels_impl(
        None,
        None,
        None,
        Some(password.to_string()),
        &fix.alice_state,
    )
    .await
    .unwrap();
    assert_eq!(alice_sync.imported_receipts, 1);
    assert_eq!(alice_sync.pruned_boxes, 1);
    let post_state_alice_final = load_post_state(&fix.alice_state, Some(password)).unwrap();
    assert!(post_state_alice_final.outbox_entries.is_empty());

    let alice_history = fix.alice_state.get_hydrated_history().unwrap();
    let sent_record = alice_history
        .iter()
        .find(|r| r.direction == "sent" && r.bundle_id == bundle_id)
        .expect("sent TransactionRecord must exist in Alice history");
    assert!(
        sent_record.acknowledged_at.is_some(),
        "PostDeliveryReceipt must persist acknowledged_at on sent TransactionRecord"
    );
}

#[tokio::test]
async fn test_asymmetry_alice_has_sync_bob_has_none() {
    let dir_guard = TempDirGuard(temp_test_dir("asymmetry_test"));
    let password = "TestPassword123!";
    let alice_state = create_test_state(setup_test_app(
        &dir_guard.0.join("alice"),
        "Alice",
        ALICE_PHRASE,
        password,
    ));
    let bob_state = create_test_state(setup_test_app(
        &dir_guard.0.join("bob"),
        "Bob",
        BOB_PHRASE,
        password,
    ));
    let alice_did = wallet_user_id(&alice_state);
    let bob_did = wallet_user_id(&bob_state);

    // Server for Alice only; Bob has NO drop server.
    let server_a = MockSyncServer::start("d-alice".to_string(), ADMIN_A.to_string()).await;
    let (server_a_url, alice_drop) =
        setup_test_sync(&server_a, DROP_PUB_A, password, &alice_state).await;
    let alice_sync = vec![make_sync_desc(
        &server_a_url,
        &server_a,
        DROP_PUB_A,
        &alice_drop.access_pubkey,
    )];
    save_test_contact(
        &bob_state,
        &alice_did,
        "Alice",
        Some(2),
        alice_sync,
        password,
    );

    let (_, std_map) = load_freetaler_std_map();
    let local_id = create_freetaler_voucher(&alice_state, &alice_did, "50", None, password);
    let (bundle_id, _) = create_and_record_transfer_bundle(
        &alice_state,
        &bob_did,
        &local_id,
        "10",
        &std_map,
        password,
    );

    let dep_res =
        deposit_transfer_to_post_impl(bundle_id, Some(password.to_string()), &alice_state)
            .await
            .unwrap();
    assert_eq!(dep_res.deposited_to, 0);
    assert_eq!(dep_res.delivery_status, "not_deposited_or_retrying");
    assert!(
        dep_res
            .errors
            .iter()
            .any(|e| e == "error.sync.noRecipientAddress"),
        "expected noRecipientAddress when recipient has no sync server, got {:?}",
        dep_res.errors
    );
}

#[tokio::test]
async fn test_asymmetry_bob_has_sync_alice_has_none() {
    let dir_guard = TempDirGuard(temp_test_dir("asymmetry_bob_has_drop"));
    let password = "TestPassword123!";
    let alice_state = create_test_state(setup_test_app(
        &dir_guard.0.join("alice"),
        "Alice",
        ALICE_PHRASE,
        password,
    ));
    let bob_state = create_test_state(setup_test_app(
        &dir_guard.0.join("bob"),
        "Bob",
        BOB_PHRASE,
        password,
    ));
    let alice_did = wallet_user_id(&alice_state);
    let bob_did = wallet_user_id(&bob_state);

    // Server for Bob only; Alice registers as member without saving server in her settings.
    let server_b = MockSyncServer::start("d-bob".to_string(), ADMIN_B.to_string()).await;
    let (server_b_url, bob_drop) =
        setup_test_sync(&server_b, DROP_PUB_B, password, &bob_state).await;
    let alice_probe = probe_public_sync_impl(
        server_b_url.clone(),
        Some(password.to_string()),
        &alice_state,
    )
    .await
    .unwrap();
    server_b
        .members
        .lock()
        .unwrap()
        .push(alice_probe.access_pubkey.clone());

    {
        let mut s = alice_state.service.lock().unwrap();
        let policy = alice_state
            .load_security_policy(&mut s, Some(password))
            .unwrap();
        assert!(policy.market_selected_syncs.is_empty());
        assert!(policy.public_syncs.is_empty());
    }

    let bob_desc = vec![make_sync_desc(
        &server_b_url,
        &server_b,
        DROP_PUB_B,
        &bob_drop.access_pubkey,
    )];
    let alice_desc = vec![make_sync_desc(
        &server_b_url,
        &server_b,
        DROP_PUB_B,
        &alice_probe.access_pubkey,
    )];
    save_test_contact(&alice_state, &bob_did, "Bob", Some(2), bob_desc, password);
    save_test_contact(
        &bob_state,
        &alice_did,
        "Alice",
        Some(2),
        alice_desc,
        password,
    );
    upload_own_post_acl_for_test(&bob_state, password).await;

    let (_, std_map) = load_freetaler_std_map();
    let local_id = create_freetaler_voucher(&alice_state, &alice_did, "50", None, password);
    let (bundle_id, _) = create_and_record_transfer_bundle(
        &alice_state,
        &bob_did,
        &local_id,
        "10",
        &std_map,
        password,
    );

    let deposit_res =
        deposit_transfer_to_post_impl(bundle_id, Some(password.to_string()), &alice_state)
            .await
            .unwrap();
    assert_eq!(
        deposit_res.deposited_to, 1,
        "Must upload to recipient's drop even when sender has no drops"
    );

    let bob_sync = sync_post_channels_impl(
        None,
        None,
        Some(&std_map),
        Some(password.to_string()),
        &bob_state,
    )
    .await
    .unwrap();
    assert_eq!(bob_sync.imported_payments, 1);
}

#[tokio::test]
async fn test_async_co_signing_voucher_for_signing_to_detached_signature() {
    let dir_guard = TempDirGuard(temp_test_dir("co_signing_test"));
    let password = "TestPassword123!";
    let fix = setup_two_party_sync_fixture(&dir_guard.0, password, Some(2), true).await;

    let (standard_toml, std_map) = load_freetaler_std_map();
    // Create an `Incomplete` draft requiring 1 guarantor co-signature so background Post attachment
    // transitions it cleanly from `Incomplete` to `Active` (`#8` / Law 4).
    let local_id = {
        let mut s = fix.alice_state.service.lock().unwrap();
        let voucher = s
            .create_new_voucher(
                &standard_toml,
                human_money_core::NewVoucherData {
                    creator_profile: human_money_core::models::profile::PublicProfile {
                        id: Some(fix.alice_did.clone()),
                        first_name: Some("Alice".to_string()),
                        ..Default::default()
                    },
                    nominal_value: human_money_core::models::voucher::ValueDefinition {
                        amount: "100".to_string(),
                        unit: "Taler".to_string(),
                        ..Default::default()
                    },
                    validity_duration: Some("P1Y".to_string()),
                    non_redeemable_test_voucher: false,
                    required_signatures: std::collections::BTreeMap::from([(
                        "guarantor".to_string(),
                        1,
                    )]),
                    ..Default::default()
                },
                Some(password),
            )
            .unwrap();
        s.with_wallet(|w| {
            w.voucher_store
                .vouchers
                .values()
                .find(|v| v.voucher.voucher_id == voucher.voucher_id)
                .unwrap()
                .local_instance_id
                .clone()
        })
        .unwrap()
    };

    let signing_req_bytes = {
        let s = fix.alice_state.service.lock().unwrap();
        let config = ContainerConfig::TargetDid(fix.bob_did.clone(), PrivacyMode::HashedRouting);
        s.create_signing_request_bundle(&local_id, config, None, Some(password))
            .unwrap()
    };

    send_signing_request_via_post_impl(
        fix.bob_did.clone(),
        signing_req_bytes,
        Some(password.to_string()),
        &fix.alice_state,
    )
    .await
    .unwrap();

    let bob_sync =
        sync_post_channels_impl(None, None, None, Some(password.to_string()), &fix.bob_state)
            .await
            .unwrap();
    assert_eq!(bob_sync.new_sign_requests, 1);

    let bob_post = load_post_state(&fix.bob_state, Some(password)).unwrap();
    let sign_req = &bob_post.pending_sign_requests[0];
    let sig_response_bytes = {
        let mut bob_s = fix.bob_state.service.lock().unwrap();
        let req_bundle = bob_s
            .open_voucher_signing_request(&sign_req.container_bytes, None)
            .unwrap();
        let config = ContainerConfig::TargetDid(fix.alice_did.clone(), PrivacyMode::HashedRouting);
        bob_s
            .create_detached_signature_response_bundle(
                &req_bundle.voucher,
                "guarantor",
                &std_map[&req_bundle.voucher.voucher_standard.uuid],
                None,
                None,
                config,
                Some(password),
            )
            .unwrap()
    };

    let bob_notices_before = load_app_notices_for_test(&fix.bob_state, password);
    assert!(
        bob_notices_before
            .iter()
            .any(|n| n.kind == "trust" && !n.read),
        "test prerequisite: incoming sign request creates an unread trust notice"
    );

    reply_detached_signature_via_post_impl(
        Some(sign_req.msg_id.clone()),
        fix.alice_did.clone(),
        sig_response_bytes,
        Some(password.to_string()),
        &fix.bob_state,
    )
    .await
    .unwrap();

    let bob_notices_after = load_app_notices_for_test(&fix.bob_state, password);
    assert!(
        bob_notices_after
            .iter()
            .filter(|n| n.kind == "trust")
            .all(|n| n.read),
        "fulfilling the pending sign request must reconcile its unread trust notice to read"
    );

    let alice_sync = sync_post_channels_impl(
        None,
        None,
        Some(&std_map),
        Some(password.to_string()),
        &fix.alice_state,
    )
    .await
    .unwrap();
    assert_eq!(alice_sync.imported_signatures, 1);

    let updated_voucher = {
        let s = fix.alice_state.service.lock().unwrap();
        s.with_wallet(|w| w.voucher_store.vouchers.get(&local_id).unwrap().clone())
            .unwrap()
    };
    assert!(updated_voucher
        .voucher
        .signatures
        .iter()
        .any(|s| s.role == "guarantor"));
    assert_eq!(
        updated_voucher.status,
        human_money_core::VoucherStatus::Active
    );
}

#[tokio::test]
async fn law4_08_background_inbox_rejects_new_signature_on_active_voucher() {
    let dir_guard = TempDirGuard(temp_test_dir("law4_08_bg_active"));
    let password = "TestPassword123!";
    let fix = setup_two_party_sync_fixture(&dir_guard.0, password, Some(2), true).await;

    let (_, std_map) = load_freetaler_std_map();
    // FreeTaler with default required_signatures=0 starts directly in `Active`.
    let local_id =
        create_freetaler_voucher(&fix.alice_state, &fix.alice_did, "100", None, password);
    let active_voucher = {
        let s = fix.alice_state.service.lock().unwrap();
        s.with_wallet(|w| {
            let inst = w.voucher_store.vouchers.get(&local_id).unwrap();
            assert_eq!(inst.status, human_money_core::VoucherStatus::Active);
            inst.voucher.clone()
        })
        .unwrap()
    };

    // Bob creates a valid guarantor DetachedSignature for Alice's already-Active voucher and posts it.
    let sig_response_bytes = {
        let mut bob_s = fix.bob_state.service.lock().unwrap();
        let config = ContainerConfig::TargetDid(fix.alice_did.clone(), PrivacyMode::HashedRouting);
        bob_s
            .create_detached_signature_response_bundle(
                &active_voucher,
                "guarantor",
                &std_map[&active_voucher.voucher_standard.uuid],
                None,
                None,
                config,
                Some(password),
            )
            .unwrap()
    };
    reply_detached_signature_via_post_impl(
        None,
        fix.alice_did.clone(),
        sig_response_bytes,
        Some(password.to_string()),
        &fix.bob_state,
    )
    .await
    .unwrap();

    // Background inbox sync MUST refuse attaching a NEW signature to an Active voucher (`#8`).
    let alice_sync = sync_post_channels_impl(
        None,
        None,
        Some(&std_map),
        Some(password.to_string()),
        &fix.alice_state,
    )
    .await
    .unwrap();
    assert_eq!(
        alice_sync.imported_signatures, 0,
        "background inbox must never auto-attach new signatures to Active vouchers"
    );
    let sig_count = {
        let s = fix.alice_state.service.lock().unwrap();
        s.with_wallet(|w| w.voucher_store.vouchers[&local_id].voucher.signatures.len())
            .unwrap()
    };
    assert_eq!(
        sig_count, 1,
        "Active voucher signatures must remain untouched"
    );
}

#[tokio::test]
async fn test_async_wot_handshake_auto_accept_and_mutual_sync() {
    let dir_guard = TempDirGuard(temp_test_dir("wot_handshake_test"));
    let password = "TestPassword123!";
    let fix = setup_two_party_sync_fixture(&dir_guard.0, password, Some(1), true).await;

    send_wot_handshake_via_post_impl(
        fix.bob_did.clone(),
        1,
        true,
        Some(password.to_string()),
        &fix.alice_state,
    )
    .await
    .unwrap();

    let bob_sync =
        sync_post_channels_impl(None, None, None, Some(password.to_string()), &fix.bob_state)
            .await
            .unwrap();
    assert_eq!(bob_sync.new_wot_handshakes, 0);
    assert_eq!(bob_sync.imported_wot_lists, 1);
    {
        let mut s_bob = fix.bob_state.service.lock().unwrap();
        let reg = fix
            .bob_state
            .get_or_load_wot_register(&mut s_bob, Some(password))
            .unwrap();
        assert!(
            reg.raw_list_store.contains_key(&fix.alice_did)
                || reg
                    .raw_list_store
                    .contains_key(&crate::state::canonicalize_did(&fix.alice_did).unwrap())
        );
    }

    let alice_sync = sync_post_channels_impl(
        None,
        None,
        None,
        Some(password.to_string()),
        &fix.alice_state,
    )
    .await
    .unwrap();
    assert_eq!(alice_sync.new_wot_handshakes, 0);
    assert_eq!(alice_sync.imported_wot_lists, 1);
    {
        let mut s_alice = fix.alice_state.service.lock().unwrap();
        let reg = fix
            .alice_state
            .get_or_load_wot_register(&mut s_alice, Some(password))
            .unwrap();
        assert!(
            reg.raw_list_store.contains_key(&fix.bob_did)
                || reg
                    .raw_list_store
                    .contains_key(&crate::state::canonicalize_did(&fix.bob_did).unwrap())
        );
    }
}

#[tokio::test]
async fn test_async_messaging_cycle_dedup_mark_read_and_dismiss() {
    let dir_guard = TempDirGuard(temp_test_dir("async_messaging_cycle_test"));
    let password = "TestPassword123!";
    let fix = setup_two_party_sync_fixture(&dir_guard.0, password, Some(1), true).await;

    publish_seller_profile(
        &fix.bob_state,
        "Bob",
        vec![humoco_market::Skill {
            title: "Honey".to_string(),
            text: None,
            pricing: None,
            is_remote: false,
        }],
        password,
    )
    .await;
    let ad_id = create_test_offer_ad(
        &fix.bob_state,
        "Forest Honey",
        Some("500g Jar"),
        Some("10 Minuto"),
        password,
    );

    let started = start_message_thread_via_post_impl(
        fix.bob_did.clone(),
        FrontendThreadContext::Ad {
            ad_id: ad_id.clone(),
            ad_title: "Forest Honey".to_string(),
        },
        "Do you have 2 jars available?".to_string(),
        fix.bob_syncs.clone(),
        Some(password.to_string()),
        &fix.alice_state,
    )
    .await
    .unwrap();

    let bob_sync_1 =
        sync_post_channels_impl(None, None, None, Some(password.to_string()), &fix.bob_state)
            .await
            .unwrap();
    assert_eq!(bob_sync_1.new_message_threads, 1);
    let bob_post_1 = load_post_state(&fix.bob_state, Some(password)).unwrap();
    let bob_thread = &bob_post_1.message_threads[0];
    assert!(bob_thread.unread);
    assert_eq!(bob_thread.messages.len(), 1);
    let notices = crate::services::market_service::get_app_notices_impl(
        Some(password.to_string()),
        &fix.bob_state,
    )
    .unwrap()
    .notices;
    assert!(notices
        .iter()
        .any(|n| n.kind == "message" && n.thread_id.as_deref() == Some(&bob_thread.thread_id)));

    let rep_res = send_thread_reply_via_post_impl(
        bob_thread.thread_id.clone(),
        "Yes, 2 jars reserved!".to_string(),
        Some(password.to_string()),
        &fix.bob_state,
    )
    .await
    .unwrap();
    assert_eq!(rep_res.messages.len(), 2);

    let alice_sync = sync_post_channels_impl(
        None,
        None,
        None,
        Some(password.to_string()),
        &fix.alice_state,
    )
    .await
    .unwrap();
    assert_eq!(alice_sync.new_thread_messages, 1);
    assert!(
        alice_sync.errors.is_empty(),
        "errors: {:?}",
        alice_sync.errors
    );

    let alice_post = load_post_state(&fix.alice_state, Some(password)).unwrap();
    assert_eq!(alice_post.message_threads[0].messages.len(), 2);
    assert!(alice_post.message_threads[0].unread);

    mark_message_thread_read_impl(
        started.thread_id.clone(),
        Some(password.to_string()),
        &fix.alice_state,
    )
    .unwrap();
    assert!(
        !load_post_state(&fix.alice_state, Some(password))
            .unwrap()
            .message_threads[0]
            .unread
    );

    // Second start on same (counterparty, Ad { ad_id }) must deduplicate into existing thread!
    let dedup_follow_up = start_message_thread_via_post_impl(
        fix.bob_did.clone(),
        FrontendThreadContext::Ad {
            ad_id,
            ad_title: "Forest Honey".to_string(),
        },
        "Can I pick them up at 5pm?".to_string(),
        fix.bob_syncs.clone(),
        Some(password.to_string()),
        &fix.alice_state,
    )
    .await
    .unwrap();
    assert_eq!(dedup_follow_up.thread_id, started.thread_id);
    assert_eq!(dedup_follow_up.messages.len(), 3);
    assert_eq!(
        load_post_state(&fix.alice_state, Some(password))
            .unwrap()
            .message_threads
            .len(),
        1
    );

    let bob_sync_2 =
        sync_post_channels_impl(None, None, None, Some(password.to_string()), &fix.bob_state)
            .await
            .unwrap();
    assert_eq!(bob_sync_2.new_thread_messages, 1);
    assert_eq!(
        load_post_state(&fix.bob_state, Some(password))
            .unwrap()
            .message_threads[0]
            .messages
            .len(),
        3
    );

    dismiss_message_thread_impl(
        started.thread_id,
        Some(password.to_string()),
        &fix.alice_state,
    )
    .unwrap();
    assert!(load_post_state(&fix.alice_state, Some(password))
        .unwrap()
        .message_threads
        .is_empty());
}

#[tokio::test]
async fn test_direct_message_contact_policy_without_published_market_card() {
    let dir_guard = TempDirGuard(temp_test_dir("direct_contact_no_card_test"));
    let password = "TestPassword123!";
    let fix = setup_two_party_sync_fixture(&dir_guard.0, password, Some(1), true).await;

    // Bob intentionally has NO published marketplace profile!
    // Invariant 1: Alice (in Bob's contacts) can still start a Direct thread and dedup on second send.
    let direct_1 = start_message_thread_via_post_impl(
        fix.bob_did.clone(),
        FrontendThreadContext::Direct,
        "Hello Bob directly without market card!".to_string(),
        fix.bob_syncs.clone(),
        Some(password.to_string()),
        &fix.alice_state,
    )
    .await
    .unwrap();

    let bob_sync =
        sync_post_channels_impl(None, None, None, Some(password.to_string()), &fix.bob_state)
            .await
            .unwrap();
    assert_eq!(bob_sync.new_message_threads, 1);
    let bob_ps = load_post_state(&fix.bob_state, Some(password)).unwrap();
    assert_eq!(bob_ps.message_threads.len(), 1);
    assert_eq!(
        bob_ps.message_threads[0].context,
        FrontendThreadContext::Direct
    );

    let direct_2 = start_message_thread_via_post_impl(
        fix.bob_did.clone(),
        FrontendThreadContext::Direct,
        "Second direct ping stays in same thread!".to_string(),
        fix.bob_syncs.clone(),
        Some(password.to_string()),
        &fix.alice_state,
    )
    .await
    .unwrap();
    assert_eq!(direct_2.thread_id, direct_1.thread_id);
    assert_eq!(direct_2.messages.len(), 2);

    // Invariant 2: Stranger (is_contact = false) with unpublished card must be rejected by receive policy.
    let session_bob = fix.bob_state.begin_session_op().unwrap();
    let rejected = super::check_message_thread_context(
        &fix.bob_state,
        &session_bob,
        &humoco_market::ThreadContext::Direct,
        false,
        crate::sync_client::current_unix_timestamp(),
        Some(password),
    );
    assert_eq!(rejected, None);
}

#[tokio::test]
async fn test_deposit_transfer_to_post_persists_outbox_when_sync_server_unreachable_and_sync_survives_outage(
) {
    let dir_guard = TempDirGuard(temp_test_dir("post_sync_outage_test"));
    let password = "TestPassword123!";
    let alice_state = create_test_state(setup_test_app(
        &dir_guard.0.join("alice"),
        "Alice",
        ALICE_PHRASE,
        password,
    ));
    let bob_state = create_test_state(setup_test_app(
        &dir_guard.0.join("bob"),
        "Bob",
        BOB_PHRASE,
        password,
    ));
    let alice_did = wallet_user_id(&alice_state);
    let bob_did = wallet_user_id(&bob_state);

    let closed_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let closed_port = closed_listener.local_addr().unwrap().port();
    drop(closed_listener);
    let dead_write_url = format!("http://127.0.0.1:{}/sync.php", closed_port);
    let dead_read_url = format!("http://127.0.0.1:{}/data", closed_port);

    save_test_contact(
        &alice_state,
        &bob_did,
        "Bob",
        Some(2),
        vec![FrontendSyncDescriptor {
            write_url: dead_write_url.clone(),
            read_url: dead_read_url.clone(),
            slot_id: Some(ADMIN_B.to_string()),
            drop_pub: DROP_PUB_B.to_string(),
            status: "active".to_string(),
            ..Default::default()
        }],
        password,
    );
    {
        let mut s_bob = bob_state.service.lock().unwrap();
        bob_state
            .mutate_security_policy(&mut s_bob, Some(password), |policy| {
                policy.public_syncs.push(crate::settings::StoredPublicSync {
                    write_url: dead_write_url,
                    read_url: dead_read_url,
                    drop_pub: DROP_PUB_B.to_string(),
                    access_pubkey: ADMIN_B.to_string(),
                    enabled: true,
                    authorized_channels: vec!["post".to_string()],
                    ..Default::default()
                });
            })
            .unwrap();
    }

    let (_, std_map) = load_freetaler_std_map();
    {
        let mut s_alice = alice_state.service.lock().unwrap();
        alice_state
            .save_ui_preferences(
                &mut s_alice,
                crate::settings::UiPreferences::default(),
                Some(password),
            )
            .unwrap();
        alice_state
            .save_internal_lifecycle(
                &mut s_alice,
                crate::settings::InternalLifecycleState::default(),
                Some(password),
            )
            .unwrap();
    }
    let local_id = create_freetaler_voucher(&alice_state, &alice_did, "100", None, password);

    let bundle_res = crate::services::transfer_service::create_transfer_bundle_impl(
        None,
        bob_did,
        vec![crate::models::FrontendSourceTransfer {
            local_instance_id: local_id,
            amount_to_send: "25".to_string(),
        }],
        Some("Sync outage test".to_string()),
        Some("Alice".to_string()),
        std_map.clone(),
        Some(false),
        Some(false),
        None,
        Some(password.to_string()),
        &alice_state,
    )
    .await
    .expect("L1 transfer creation must succeed even when Sync and L2 are down");

    let dep = deposit_transfer_to_post_impl(
        bundle_res.bundle_id.clone(),
        Some(password.to_string()),
        &alice_state,
    )
    .await
    .expect("deposit_transfer_to_post_impl must degrade gracefully");
    assert_eq!(dep.deposited_to, 0);
    assert_eq!(dep.recipient_deposited_to, 0);
    assert!(!dep.errors.is_empty());

    let persisted = load_post_state(&alice_state, Some(password)).unwrap();
    assert_eq!(persisted.outbox_entries.len(), 1);
    assert_eq!(
        persisted.outbox_entries[0].bundle_id.as_deref(),
        Some(bundle_res.bundle_id.as_str())
    );

    let bob_sync = sync_post_channels_impl(
        None,
        None,
        Some(&std_map),
        Some(password.to_string()),
        &bob_state,
    )
    .await
    .expect("sync_post_channels_impl must not crash on dead sync server");
    assert_eq!(bob_sync.imported_payments, 0);
    assert!(!bob_sync.errors.is_empty());

    crate::services::transfer_service::receive_bundle_impl(
        None,
        bundle_res.bundle_data,
        std_map,
        Some(password.to_string()),
        false,
        Some(crate::models::ReceiveCommitMode::ForceTrustOffline),
        None,
        &bob_state,
    )
    .await
    .expect("Manual offline receive_bundle_impl must succeed while sync is down");
}

#[tokio::test]
async fn test_unreachable_recipient_returns_error_and_locked_dispatch_defers_msg_id() {
    let dir_guard = TempDirGuard(temp_test_dir(
        "post_recipient_unreachable_and_locked_dispatch",
    ));
    let password = "TestPassword123!";
    let alice_state = create_test_state(setup_test_app(
        &dir_guard.0.join("alice"),
        "Alice",
        ALICE_PHRASE,
        password,
    ));
    let bob_svc = setup_test_app(&dir_guard.0.join("bob"), "Bob", BOB_PHRASE, password);
    let (bob_did, my_identity) = bob_svc
        .with_wallet_and_identity(|w, id| (w.get_user_id().to_string(), id.clone()))
        .unwrap();

    let server = MockSyncServer::start(DROP_PUB_A.to_string(), ADMIN_A.to_string()).await;
    let (write_url, saved) = setup_test_sync(&server, DROP_PUB_A, password, &alice_state).await;
    assert!(write_url.ends_with("/sync.php"));
    assert!(!saved.access_pubkey.is_empty());

    let msg_err = start_message_thread_via_post_impl(
        bob_did.clone(),
        FrontendThreadContext::Direct,
        "Hallo Bob".to_string(),
        vec![],
        Some(password.to_string()),
        &alice_state,
    )
    .await
    .expect_err("Starting message thread with zero reachable recipient syncs must return Err");
    assert_eq!(msg_err.code, "error.post.recipientUnreachable");

    let locked_dir = dir_guard.0.join("locked");
    std::fs::create_dir_all(&locked_dir).unwrap();
    let locked_state =
        create_test_state(human_money_core::app_service::AppService::new(&locked_dir).unwrap());
    let my_ed_sk = ed25519_dalek::SigningKey::from_bytes(&[7u8; 32]);
    let envelope = PostEnvelope {
        msg_id: "msg-locked-retry-1".to_string(),
        sender_did: bob_did.clone(),
        recipient_did: bob_did.clone(),
        created_at: 1_760_000_000,
        reply_drops: vec![],
        reply_open_token_b64: None,
        container_bytes: vec![1, 2, 3],
        sender_sig_b64: String::new(),
    };
    let tag16 = [0u8; 16];
    let locked_session = crate::session::SessionToken {
        generation: locked_state.current_session_generation(),
        owner_did: String::new(),
    };
    let ctx = super::handlers::PostEnvelopeContext {
        state: &locked_state,
        session: &locked_session,
        app: None,
        extra_standards: None,
        password: None,
        my_identity: &my_identity,
        my_ed_sk: &my_ed_sk,
        own_reply_syncs: &[],
        sender_did: &bob_did,
        envelope: &envelope,
        tag16: &tag16,
        decrypted_bytes: &[],
        now_secs: 1_760_000_000,
    };
    let mut post_state = StoredPostState::default();
    let mut baseline = post_state.clone();
    let mut stats = super::handlers::PostDispatchStats::default();
    let outcome = super::handlers::dispatch_post_payload(
        &ctx,
        &PayloadType::DetachedSignature,
        &mut post_state,
        &mut baseline,
        &mut stats,
    )
    .await;
    assert_eq!(outcome, super::handlers::PostDispatchOutcome::RetryLater);
    assert!(!stats.errors.is_empty());
}

#[test]
fn test_merge_and_save_post_state_preserves_concurrent_outbox() {
    let dir_guard = TempDirGuard(temp_test_dir("post_concurrency_merge"));
    let password = "TestPassword123!";
    let alice_state = create_test_state(setup_test_app(
        &dir_guard.0.join("alice"),
        "Alice",
        ALICE_PHRASE,
        password,
    ));
    let bob_pk = human_money_core::crypto::generate_ed25519_keypair_for_tests(None).0;
    let bob_did = human_money_core::crypto::create_user_id(&bob_pk).unwrap();

    let now_ts = chrono::Utc::now().timestamp().max(0) as u64;
    let baseline = load_post_state(&alice_state, Some(password)).unwrap();
    let mut stale_poll_state = baseline.clone();
    stale_poll_state
        .processed_msg_ids
        .insert("polled-msg-1".to_string(), now_ts);

    {
        let mut concurrent_state = load_post_state(&alice_state, Some(password)).unwrap();
        concurrent_state
            .processed_msg_ids
            .insert("concurrent-outbox-1".to_string(), now_ts);
        concurrent_state
            .outbox_entries
            .push(crate::state::PostOutboxEntry {
                msg_id: "concurrent-outbox-1".to_string(),
                recipient_did: bob_did,
                tag16_hex: "09090909090909090909090909090909".to_string(),
                bundle_id: None,
                message_class: crate::state::OutboxMessageClass::Control,
                entry: humoco_market::PostBoxEntry {
                    ephemeral_pk: [7u8; 32],
                    msg_nonce: [8u8; 24],
                    tag16: [9u8; 16],
                    ciphertext: vec![1, 2, 3, 4],
                },
                created_at: 1_760_000_000,
                deposited_server_count: 0,
                target_open_token_b64: None,
                target_syncs: Vec::new(),
                last_attempt_at: None,
                voucher_deadline_at: None,
                manual_received_confirmed_at: None,
                reminded_7d_at: None,
                reminded_335d_at: None,
            });
        save_post_state(&alice_state, &concurrent_state, Some(password)).unwrap();
    }

    let session = alice_state.begin_session_op().unwrap();
    merge_and_save_post_state(
        &alice_state,
        &session,
        &baseline,
        &mut stale_poll_state,
        Some(password),
    )
    .unwrap();
    let merged = load_post_state(&alice_state, Some(password)).unwrap();
    assert!(merged.processed_msg_ids.contains_key("concurrent-outbox-1"));
    assert!(merged.processed_msg_ids.contains_key("polled-msg-1"));
    assert_eq!(merged.outbox_entries.len(), 1);
    assert_eq!(merged.outbox_entries[0].msg_id, "concurrent-outbox-1");
}

#[tokio::test]
async fn test_sync_post_channels_auto_imports_incoming_payment() {
    let dir_guard = TempDirGuard(temp_test_dir("post_auto_import_payment"));
    let password = "TestPassword123!";
    let fix = setup_two_party_sync_fixture(&dir_guard.0, password, Some(2), true).await;

    let (_, std_map) = load_freetaler_std_map();
    let local_id = create_freetaler_voucher(&fix.alice_state, &fix.alice_did, "50", None, password);

    let bundle_res = crate::services::transfer_service::create_transfer_bundle_impl(
        None,
        fix.bob_did.clone(),
        vec![crate::models::FrontendSourceTransfer {
            local_instance_id: local_id,
            amount_to_send: "20".to_string(),
        }],
        Some("Ladeneinkauf".to_string()),
        Some("Alice".to_string()),
        std_map.clone(),
        Some(false),
        Some(false),
        None,
        Some(password.to_string()),
        &fix.alice_state,
    )
    .await
    .unwrap();

    let dep_res = deposit_transfer_to_post_impl(
        bundle_res.bundle_id,
        Some(password.to_string()),
        &fix.alice_state,
    )
    .await
    .unwrap();
    assert!(
        dep_res.recipient_deposited_to >= 1 || dep_res.deposited_to >= 1,
        "Deposit failed: {:?}",
        dep_res
    );

    let bob_sync = sync_post_channels_impl(
        None,
        None,
        Some(&std_map),
        Some(password.to_string()),
        &fix.bob_state,
    )
    .await
    .unwrap();
    assert_eq!(bob_sync.imported_payments, 1, "bob_sync: {:?}", bob_sync);

    let s_bob = fix.bob_state.service.lock().unwrap();
    let bob_vouchers = s_bob
        .with_wallet_and_identity(|w, id| w.list_vouchers(id, None, None, None))
        .unwrap();
    assert_eq!(bob_vouchers.len(), 1);
}

#[tokio::test]
async fn test_reply_detached_signature_via_post_requires_full_access() {
    let dir_guard = TempDirGuard(temp_test_dir("post_detached_sig_full_only"));
    let pw = "TestPassword123!";
    let alice_state = create_test_state(setup_test_app(
        &dir_guard.0.join("alice"),
        "Alice",
        ALICE_PHRASE,
        pw,
    ));
    let bob_state = create_test_state(setup_test_app(
        &dir_guard.0.join("bob"),
        "Bob",
        BOB_PHRASE,
        pw,
    ));
    let alice_did = wallet_user_id(&alice_state);

    {
        let mut s = bob_state.service.lock().unwrap();
        let folder = s.list_profiles().unwrap()[0].folder_name.clone();
        s.enable_secondary_auth(pw, "123456", human_money_core::SecondaryScope::DailyPay)
            .unwrap();
        s.logout();
        let mode = s
            .login_with_secondary(&folder, "123456", false, "device-drops-test".into())
            .unwrap();
        assert_eq!(mode, human_money_core::AccessMode::DailyPay);
    }

    let err_daily = reply_detached_signature_via_post_impl(
        None,
        alice_did,
        b"dummy-sig-bytes".to_vec(),
        Some("123456".to_string()),
        &bob_state,
    )
    .await
    .unwrap_err();
    assert_eq!(err_daily.code, "error.auth.insufficientAccessMode");
}

#[tokio::test]
async fn test_sync_post_channels_respects_wifi_only_skip() {
    let dir_guard = TempDirGuard(temp_test_dir("sync_post_wifi_only_skip"));
    let password = "TestPassword123!";
    let alice_state = create_test_state(setup_test_app(
        &dir_guard.0.join("alice"),
        "Alice",
        ALICE_PHRASE,
        password,
    ));

    {
        let mut s = alice_state.service.lock().unwrap();
        alice_state
            .mutate_ui_preferences(&mut s, Some(password), |prefs| {
                prefs.market_poll_wifi_only = true;
            })
            .unwrap();
    }

    let metered_res = sync_post_channels_impl(
        None,
        Some(false),
        None,
        Some(password.to_string()),
        &alice_state,
    )
    .await
    .unwrap();
    assert!(metered_res.skipped_wifi_only);
    assert_eq!(metered_res.polled_syncs, 0);
    assert!(metered_res.errors.is_empty());

    let manual_res =
        sync_post_channels_impl(None, None, None, Some(password.to_string()), &alice_state)
            .await
            .unwrap();
    assert!(!manual_res.skipped_wifi_only);
}

#[tokio::test]
async fn test_h5_outbox_holds_back_value_transfers_under_fork_lock_and_known_offender() {
    let dir_guard = TempDirGuard(temp_test_dir("post_h5_outflow_preflight"));
    let password = "StrongTestPassword123!";
    let alice_state = create_test_state(setup_test_app(
        &dir_guard.0.join("alice"),
        "Alice",
        ALICE_PHRASE,
        password,
    ));
    let bob_svc = setup_test_app(&dir_guard.0.join("bob"), "Bob", BOB_PHRASE, password);
    let bob_id = bob_svc
        .with_wallet_and_identity(|_, id| id.clone())
        .unwrap();

    let server = MockSyncServer::start("d-alice".to_string(), ADMIN_A.to_string()).await;
    let (write_url, saved) = setup_test_sync(&server, DROP_PUB_A, password, &alice_state).await;
    assert!(write_url.ends_with("/sync.php") && !saved.access_pubkey.is_empty());

    let bob_stealth =
        humoco_market::derive_member_stealth_pubkey(&bob_id.signing_key, DROP_PUB_A).unwrap();
    server.members.lock().unwrap().push(bob_stealth.clone());
    let alice_vk = alice_state
        .service
        .lock()
        .unwrap()
        .with_wallet_and_identity(|_, id| id.public_key)
        .unwrap();
    let th = hex::encode(humoco_market::hash_post_ticket_16(
        &humoco_market::derive_personal_post_ticket(&bob_id.signing_key, &alice_vk, &[0x44u8; 16])
            .unwrap(),
    ));
    server.post_acls.lock().unwrap().insert(
        bob_stealth.clone(),
        crate::test_support::MockPostAcl {
            salt_b64: {
                use base64::Engine;
                base64::engine::general_purpose::URL_SAFE_NO_PAD.encode([0x44u8; 16])
            },
            ticket_hashes: vec![th],
            open_token_hashes: vec![],
        },
    );
    save_test_contact(
        &alice_state,
        &bob_id.user_id,
        "Bob",
        Some(1),
        vec![make_sync_desc(
            &write_url,
            &server,
            DROP_PUB_A,
            &bob_stealth,
        )],
        password,
    );

    let signing_ctx = load_post_signing_context(&alice_state, Some(password)).unwrap();
    let mut post_state = load_post_state(&alice_state, Some(password)).unwrap();
    for (msg_id, bundle_id, class, fill, ts) in [
        (
            "msg-ctrl-1",
            None,
            crate::state::OutboxMessageClass::Control,
            0xAA,
            1_700_000_010u64,
        ),
        (
            "msg-value-1",
            Some("bundle-h5-1".to_string()),
            crate::state::OutboxMessageClass::ValueTransfer,
            0xBB,
            1_700_000_020u64,
        ),
    ] {
        enqueue_post_envelope(
            &mut post_state,
            &signing_ctx.identity.user_id,
            &signing_ctx.sync_ctx.my_ed_sk,
            &bob_id.user_id,
            &bob_id.public_key,
            msg_id.to_string(),
            bundle_id,
            class,
            &signing_ctx.own_reply_syncs,
            vec![fill; 64],
            ts,
        )
        .unwrap();
    }
    save_post_state(&alice_state, &post_state, Some(password)).unwrap();

    {
        let mut s = alice_state.service.lock().unwrap();
        alice_state
            .mutate_internal_lifecycle(&mut s, Some(password), |lc| {
                lc.pending_restore_l2_reconciliation = true
            })
            .unwrap();
    }
    let mut post_state = load_post_state(&alice_state, Some(password)).unwrap();
    let session = alice_state.begin_session_op().unwrap();
    let ctrl_tag = post_state
        .outbox_entries
        .iter()
        .find(|e| e.msg_id == "msg-ctrl-1")
        .unwrap()
        .entry
        .tag16;
    let value_tag = post_state
        .outbox_entries
        .iter()
        .find(|e| e.msg_id == "msg-value-1")
        .unwrap()
        .entry
        .tag16;

    let outcome1 = flush_post_slots_impl(
        &alice_state,
        &session,
        &mut post_state,
        None,
        &[],
        Some(password),
    )
    .await;
    assert!(outcome1.uploaded_counts_by_tag.contains_key(&ctrl_tag));
    assert!(!outcome1.uploaded_counts_by_tag.contains_key(&value_tag));

    post_state
        .outbox_entries
        .retain(|e| e.msg_id != "msg-ctrl-1");
    save_post_state(&alice_state, &post_state, Some(password)).unwrap();
    {
        let mut s = alice_state.service.lock().unwrap();
        alice_state
            .mutate_internal_lifecycle(&mut s, Some(password), |lc| {
                lc.pending_restore_l2_reconciliation = false
            })
            .unwrap();
        let (wallet, _) = s.get_unlocked_mut_for_test();
        wallet.proof_store.proofs.insert(
            "proof-h5-1".to_string(),
            dummy_known_offender_proof(
                "proof-h5-1",
                &bob_id.user_id,
                &signing_ctx.identity.user_id,
            ),
        );
        assert!(
            matches!(
                wallet.assert_not_known_offender(&bob_id.user_id),
                Err(human_money_core::Error::KnownOffenderTransactionBlocked {
                    ref id,
                    ref proof_id,
                }) if id == &bob_id.user_id && proof_id == "proof-h5-1"
            ),
            "Bob must be blocked as KnownOffender with proof-h5-1"
        );
    }

    let mut post_state = load_post_state(&alice_state, Some(password)).unwrap();
    enqueue_post_envelope(
        &mut post_state,
        &signing_ctx.identity.user_id,
        &signing_ctx.sync_ctx.my_ed_sk,
        &bob_id.user_id,
        &bob_id.public_key,
        "msg-ctrl-2".to_string(),
        None,
        crate::state::OutboxMessageClass::Control,
        &signing_ctx.own_reply_syncs,
        vec![0xCC; 64],
        1_700_000_030,
    )
    .unwrap();
    let ctrl2_tag = post_state
        .outbox_entries
        .iter()
        .find(|e| e.msg_id == "msg-ctrl-2")
        .unwrap()
        .entry
        .tag16;

    let outcome2 = flush_post_slots_impl(
        &alice_state,
        &session,
        &mut post_state,
        None,
        &[],
        Some(password),
    )
    .await;
    assert!(outcome2.uploaded_counts_by_tag.contains_key(&ctrl2_tag));
    assert!(!outcome2.uploaded_counts_by_tag.contains_key(&value_tag));
    assert!(post_state
        .outbox_entries
        .iter()
        .any(|e| e.msg_id == "msg-value-1"));
}

#[tokio::test]
async fn h8_post_tolerance_zone_parks_confirms_and_dismisses() {
    let dir_guard = TempDirGuard(temp_test_dir("h8_post_tolerance_zone"));
    let password = "TestPassword123!";
    let fix = setup_two_party_sync_fixture(&dir_guard.0, password, Some(2), true).await;

    // Put Bob into recovery epoch 1 started 30m in future so Alice's transfer hits soft tolerance zone.
    {
        struct ResetMockTime;
        impl Drop for ResetMockTime {
            fn drop(&mut self) {
                human_money_core::services::utils::set_mock_time(None);
            }
        }
        let _reset = ResetMockTime;
        human_money_core::services::utils::set_mock_time(Some(
            (Utc::now() + chrono::Duration::minutes(30))
                .to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        ));
        fix.bob_state
            .service
            .lock()
            .unwrap()
            .reconcile_rollback_with_diagnostics(&[], None, Some(password))
            .unwrap();
    }

    let (_, std_map) = load_freetaler_std_map();
    let lid1 = create_freetaler_voucher(&fix.alice_state, &fix.alice_did, "40", None, password);
    let lid2 = create_freetaler_voucher(&fix.alice_state, &fix.alice_did, "25", None, password);

    for (lid, amt) in [(lid1, "10"), (lid2, "15")] {
        let res = crate::services::transfer_service::create_transfer_bundle_impl(
            None,
            fix.bob_did.clone(),
            vec![crate::models::FrontendSourceTransfer {
                local_instance_id: lid,
                amount_to_send: amt.to_string(),
            }],
            None,
            Some("Alice".to_string()),
            std_map.clone(),
            Some(false),
            Some(false),
            Some(true),
            Some(password.to_string()),
            &fix.alice_state,
        )
        .await
        .unwrap();
        let deposit = res
            .post_deposit
            .expect("transfer bundle must report post_deposit");
        assert_eq!(deposit.deposited_to, 1, "errors: {:?}", deposit.errors);
        assert_eq!(deposit.recipient_deposited_to, 1);
        assert!(deposit.errors.is_empty(), "errors: {:?}", deposit.errors);
    }

    let sync1 =
        sync_post_channels_impl(None, None, None, Some(password.to_string()), &fix.bob_state)
            .await
            .unwrap();
    assert_eq!(sync1.new_tolerance_payments, 2);
    assert_eq!(sync1.imported_payments, 0);
    let post_after_sync1 = load_post_state(&fix.bob_state, Some(password)).unwrap();
    assert_eq!(post_after_sync1.pending_tolerance_payments.len(), 2);
    assert!(
        post_after_sync1.outbox_entries.is_empty(),
        "H8: ACK must NOT be queued until user confirms parked tolerance payment"
    );

    let sync2 =
        sync_post_channels_impl(None, None, None, Some(password.to_string()), &fix.bob_state)
            .await
            .unwrap();
    assert_eq!(sync2.new_tolerance_payments, 0);

    let summary = get_post_inbox_summary_impl(Some(password.to_string()), &fix.bob_state).unwrap();
    assert_eq!(summary.pending_tolerance_payments.len(), 2);
    assert_eq!(summary.pending_tolerance_payments[0].zone, "soft");

    let confirm_id = summary.pending_tolerance_payments[0].msg_id.clone();
    let dismiss_id = summary.pending_tolerance_payments[1].msg_id.clone();

    let payload = confirm_pending_post_payment_impl(
        None,
        confirm_id,
        Some(password.to_string()),
        &fix.bob_state,
    )
    .await
    .unwrap();
    assert_eq!(payload.newly_committed, Some(true));
    let post_after_confirm = load_post_state(&fix.bob_state, Some(password)).unwrap();
    assert_eq!(post_after_confirm.pending_tolerance_payments.len(), 1);
    assert_eq!(post_after_confirm.outbox_entries.len(), 1);

    dismiss_pending_post_item_impl(
        "tolerance_payment".to_string(),
        dismiss_id,
        Some(password.to_string()),
        &fix.bob_state,
    )
    .unwrap();
    assert!(load_post_state(&fix.bob_state, Some(password))
        .unwrap()
        .pending_tolerance_payments
        .is_empty());
}

#[test]
fn test_h4_queue_receipt_is_deterministic_and_idempotent() {
    let dir_guard = TempDirGuard(temp_test_dir("h4_idempotent_ack"));
    let pw = "TestPassword123!";
    let alice_svc = setup_test_app(&dir_guard.0.join("alice"), "Alice", ALICE_PHRASE, pw);
    let bob_svc = setup_test_app(&dir_guard.0.join("bob"), "Bob", BOB_PHRASE, pw);
    let (my_id, my_sk) = alice_svc
        .with_wallet_and_identity(|_, id| (id.clone(), id.signing_key.clone()))
        .unwrap();
    let bob_did = bob_svc
        .with_wallet(|w| w.get_user_id().to_string())
        .unwrap();

    let mut post_state = StoredPostState::default();
    let tag16 = [7u8; 16];
    for ts in [1_760_000_000u64, 1_760_000_010u64] {
        super::queue_receipt(
            &mut post_state,
            &my_id,
            &my_sk,
            &bob_did,
            "msg-unique-1",
            &tag16,
            Some("bundle-1"),
            &[],
            ts,
        );
    }
    assert_eq!(post_state.outbox_entries.len(), 1);
    assert_eq!(post_state.outbox_entries[0].msg_id, "ack-msg-unique-1");
}

#[tokio::test]
async fn test_h1_h6_claim_bearing_outflow_guard_and_stale_session_rejection() {
    let dir_guard = TempDirGuard(temp_test_dir("h1_h6_outbox_guards"));
    let pw = "TestPassword123!";
    let alice_svc = setup_test_app(&dir_guard.0.join("alice"), "Alice", ALICE_PHRASE, pw);
    let bob_svc = setup_test_app(&dir_guard.0.join("bob"), "Bob", BOB_PHRASE, pw);
    let bob_did = bob_svc
        .with_wallet(|w| w.get_user_id().to_string())
        .unwrap();
    let bob_pk = *human_money_core::ValidatedUserId::parse(&bob_did)
        .unwrap()
        .public_key();

    let alice_state = create_test_state(alice_svc);
    let stale_session = {
        let s = alice_state.lock_service().unwrap();
        alice_state.session_token_for_service(&s).unwrap()
    };

    crate::commands::auth::logout_impl(&alice_state);
    let stale_err =
        super::load_post_state_for_session(&alice_state, &stale_session, Some(pw)).unwrap_err();
    assert!(
        stale_err.message.contains("session changed"),
        "unexpected H1 err: {:?}",
        stale_err
    );

    let fresh_state = create_test_state(setup_test_app(
        &dir_guard.0.join("alice2"),
        "Alice2",
        ALICE_PHRASE,
        pw,
    ));
    let (session, my_id, my_sk) = {
        let mut s = fresh_state.lock_service().unwrap();
        let sess = fresh_state.session_token_for_service(&s).unwrap();
        let id = s.with_wallet_and_identity(|_, id| id.clone()).unwrap();
        s.persist_seal_lock_reason(
            human_money_core::models::seal::SealLockReason::ForkDetected,
            Some(pw),
        )
        .unwrap();
        (sess, id.clone(), id.signing_key.clone())
    };

    let reply_err = reply_detached_signature_via_post_impl(
        None,
        bob_did.clone(),
        b"detached-sig".to_vec(),
        Some(pw.into()),
        &fresh_state,
    )
    .await
    .unwrap_err();
    assert_eq!(reply_err.code, "error.security.walletLockedDueToFork");

    assert!(crate::state::OutboxMessageClass::ClaimBearing.requires_outflow_guard());
    let mut ps = StoredPostState::default();
    enqueue_post_envelope(
        &mut ps,
        &my_id.user_id,
        &my_sk,
        &bob_did,
        &bob_pk,
        "claim-1".into(),
        None,
        crate::state::OutboxMessageClass::ClaimBearing,
        &[],
        b"claim".to_vec(),
        1_760_000_000,
    )
    .unwrap();
    let (blocked, _) =
        super::outbox::collect_flush_security_for_test(&fresh_state, &session, &ps, Some(pw));
    assert!(
        blocked,
        "H6: ClaimBearing must be blocked when ForkDetected"
    );
}

#[tokio::test]
async fn k2_h21_dispatch_rejects_spoofed_trust_assertion_and_mismatched_payment_uri() {
    let dir_guard = TempDirGuard(temp_test_dir("k2_h21_post_guards"));
    let pw = "TestPassword123!";
    let alice_state = create_test_state(setup_test_app(
        &dir_guard.0.join("alice"),
        "Alice",
        ALICE_PHRASE,
        pw,
    ));
    let (my_id, my_ed_sk) = {
        let s = alice_state.service.lock().unwrap();
        s.with_wallet_and_identity(|_, id| (id.clone(), id.signing_key.clone()))
            .unwrap()
    };
    let bob_did = human_money_core::test_utils::ACTORS.bob.user_id.clone();
    let session = alice_state.begin_session_op().unwrap();
    let now_secs = 1_760_000_000u64;

    // 1. K2: TrustAssertion with assertion.sender_did != ctx.sender_did is rejected.
    let assertion = humoco_market::WotHandshakeAssertion {
        sender_did: my_id.user_id.clone(),
        sender_name: Some("Spoofed".into()),
        proposed_level: 1,
        wot_sync_json: "{}".into(),
        reply_requested: false,
        created_at: now_secs,
    };
    let assertion_bytes = serde_json::to_vec(&assertion).unwrap();
    let env_k2 = PostEnvelope {
        msg_id: "k2-msg".to_string(),
        sender_did: bob_did.clone(),
        recipient_did: my_id.user_id.clone(),
        created_at: now_secs,
        reply_drops: Vec::new(),
        reply_open_token_b64: None,
        container_bytes: Vec::new(),
        sender_sig_b64: String::new(),
    };
    let ctx_k2 = super::handlers::PostEnvelopeContext {
        state: &alice_state,
        session: &session,
        app: None,
        extra_standards: None,
        password: Some(pw),
        my_identity: &my_id,
        my_ed_sk: &my_ed_sk,
        own_reply_syncs: &[],
        sender_did: &bob_did,
        envelope: &env_k2,
        tag16: &[1u8; 16],
        decrypted_bytes: &assertion_bytes,
        now_secs,
    };
    let mut ps = StoredPostState::default();
    let mut baseline = StoredPostState::default();
    let mut stats = super::handlers::PostDispatchStats::default();
    super::handlers::dispatch_post_payload(
        &ctx_k2,
        &PayloadType::TrustAssertion,
        &mut ps,
        &mut baseline,
        &mut stats,
    )
    .await;
    assert!(ps.pending_wot_handshakes.is_empty());
    assert!(
        stats
            .errors
            .iter()
            .any(|e| e.contains("spoofed sender DID")),
        "expected spoofed sender DID error, got {:?}",
        stats.errors
    );

    // 2. Cap invariant: 201st incoming MessageThreadReply does NOT silently evict any of the 200 existing messages.
    ps.message_threads
        .push(crate::models::FrontendMessageThread {
            thread_id: "thr-cap".into(),
            context: FrontendThreadContext::Direct,
            counterparty_did: bob_did.clone(),
            counterparty_name: Some("Bob".into()),
            counterparty_picture_url: None,
            is_contact: true,
            created_at: now_secs - 500,
            updated_at: now_secs - 10,
            unread: false,
            reply_syncs: Vec::new(),
            messages: (0..humoco_market::MAX_MESSAGES_PER_THREAD)
                .map(|idx| crate::models::FrontendThreadMessage {
                    msg_id: format!("m-{idx}"),
                    sender: "them".into(),
                    text: format!("msg {idx}"),
                    created_at: now_secs - 500 + idx as u64,
                })
                .collect(),
        });
    let overflow_reply = humoco_market::MessageThreadReply {
        thread_id: "thr-cap".into(),
        msg_id: "m-200".into(),
        text: "overflow reply".into(),
        created_at: now_secs,
    };
    let reply_bytes = serde_json::to_vec(&overflow_reply).unwrap();
    let env_cap = PostEnvelope {
        msg_id: "m-200".to_string(),
        sender_did: bob_did.clone(),
        recipient_did: my_id.user_id.clone(),
        created_at: now_secs,
        reply_drops: Vec::new(),
        reply_open_token_b64: None,
        container_bytes: Vec::new(),
        sender_sig_b64: String::new(),
    };
    let ctx_cap = super::handlers::PostEnvelopeContext {
        state: &alice_state,
        session: &session,
        app: None,
        extra_standards: None,
        password: Some(pw),
        my_identity: &my_id,
        my_ed_sk: &my_ed_sk,
        own_reply_syncs: &[],
        sender_did: &bob_did,
        envelope: &env_cap,
        tag16: &[2u8; 16],
        decrypted_bytes: &reply_bytes,
        now_secs,
    };
    let mut stats_cap = super::handlers::PostDispatchStats::default();
    super::handlers::dispatch_post_payload(
        &ctx_cap,
        &PayloadType::Generic(humoco_market::PAYLOAD_MESSAGE_THREAD_REPLY_V1.into()),
        &mut ps,
        &mut baseline,
        &mut stats_cap,
    )
    .await;
    assert_eq!(ps.message_threads[0].messages.len(), 200);
    assert_eq!(ps.message_threads[0].messages[0].msg_id, "m-0");
    assert_eq!(ps.message_threads[0].messages[199].msg_id, "m-199");
    assert!(
        stats_cap
            .errors
            .iter()
            .any(|e| e.contains("MAX_MESSAGES_PER_THREAD")),
        "expected cap error, got {:?}",
        stats_cap.errors
    );
}

#[tokio::test]
async fn test_post_anchored_signing_request_recovers_encrypted_manifest_and_delegations() {
    let dir_guard = TempDirGuard(temp_test_dir("post_anchored_sign_req_s06_f10"));
    let password = "post-s06-f10-password";
    let fix = setup_two_party_sync_fixture(&dir_guard.0, password, Some(2), true).await;

    let (manifest, anchor_id, creator_probe_cache) = build_test_anchor_manifest_and_probe_cache();
    {
        let mut s_alice = fix.alice_state.service.lock().unwrap();
        s_alice
            .update_l2_anchor_manifest(manifest, Some(password))
            .unwrap();
    }
    let local_id = create_freetaler_voucher(
        &fix.alice_state,
        &fix.alice_did,
        "100",
        Some(anchor_id),
        password,
    );

    let signing_req_bytes = {
        let s = fix.alice_state.service.lock().unwrap();
        crate::commands::vouchers::create_signing_request_bundle_impl(
            &local_id,
            ContainerConfig::TargetDid(fix.bob_did.clone(), PrivacyMode::TrialDecryption),
            Some(&creator_probe_cache),
            Some(password),
            &s,
        )
        .unwrap()
    };
    let req_text = String::from_utf8_lossy(&signing_req_bytes);
    assert!(!req_text.contains("post-lock-1.example"));
    assert!(!req_text.contains("anchor_manifest_json"));

    send_signing_request_via_post_impl(
        fix.bob_did.clone(),
        signing_req_bytes,
        Some(password.to_string()),
        &fix.alice_state,
    )
    .await
    .unwrap();

    let bob_sync =
        sync_post_channels_impl(None, None, None, Some(password.to_string()), &fix.bob_state)
            .await
            .unwrap();
    assert_eq!(bob_sync.new_sign_requests, 1);

    let bob_post = load_post_state(&fix.bob_state, Some(password)).unwrap();
    let sign_req = &bob_post.pending_sign_requests[0];
    let opened = {
        let s_bob = fix.bob_state.service.lock().unwrap();
        crate::commands::vouchers::open_voucher_signing_request_impl(
            &sign_req.container_bytes,
            None,
            &s_bob,
        )
        .unwrap()
    };
    let manifest_json = opened
        .anchor_manifest_json
        .as_deref()
        .expect("PoST signing request must recover encrypted AnchorManifest");
    let delegations_json = opened
        .anchor_delegations_json
        .as_deref()
        .expect("PoST signing request must recover encrypted delegations");
    assert!(manifest_json.contains("post-lock-1.example"));
    assert!(delegations_json.contains("post-lock-1.example"));
    let parsed_manifest: human_money_core::humoco_proto::AnchorManifest =
        serde_json::from_str(manifest_json).expect("manifest JSON must parse");
    assert_eq!(
        parsed_manifest.server.write_url,
        "https://post-lock-1.example/sync.php"
    );
}

#[tokio::test]
async fn s10_f1_outgoing_container_validation_rejects_cleartext_and_mismatched_type() {
    let dir_guard = TempDirGuard(temp_test_dir("s10_f1_outgoing"));
    let password = "TestPassword123!";
    let alice_state = create_test_state(setup_test_app(
        &dir_guard.0.join("alice"),
        "Alice",
        ALICE_PHRASE,
        password,
    ));
    let bob_state = create_test_state(setup_test_app(
        &dir_guard.0.join("bob"),
        "Bob",
        BOB_PHRASE,
        password,
    ));
    let alice_id = alice_state
        .service
        .lock()
        .unwrap()
        .with_wallet_and_identity(|_, id| id.clone())
        .unwrap();
    let bob_id = bob_state
        .service
        .lock()
        .unwrap()
        .with_wallet_and_identity(|_, id| id.clone())
        .unwrap();
    let bob_did = bob_id.user_id.clone();

    let cleartext = SecureContainer::seal(
        &alice_id,
        &ContainerConfig::Cleartext,
        br#"{"hello":"world"}"#,
        PayloadType::VoucherForSigning,
    )
    .unwrap();
    let cleartext_err = send_signing_request_via_post_impl(
        bob_did.clone(),
        serde_json::to_vec(&cleartext).unwrap(),
        Some(password.to_string()),
        &alice_state,
    )
    .await
    .expect_err("Cleartext signing request must be rejected");
    assert!(
        cleartext_err
            .message
            .contains("must be an asymmetrically encrypted VoucherForSigning container"),
        "unexpected cleartext error: {:?}",
        cleartext_err
    );

    let wrong_type = SecureContainer::seal(
        &alice_id,
        &ContainerConfig::TargetDid(bob_did.clone(), PrivacyMode::TrialDecryption),
        br#"{"hello":"world"}"#,
        PayloadType::VoucherForSigning,
    )
    .unwrap();
    let wrong_type_err = reply_detached_signature_via_post_impl(
        None,
        bob_did.clone(),
        serde_json::to_vec(&wrong_type).unwrap(),
        Some(password.to_string()),
        &alice_state,
    )
    .await
    .expect_err("Wrong PayloadType detached signature must be rejected");
    assert!(
        wrong_type_err
            .message
            .contains("must be an asymmetrically encrypted DetachedSignature container"),
        "unexpected wrong_type error: {:?}",
        wrong_type_err
    );

    let bad_json_err = send_signing_request_via_post_impl(
        bob_did.clone(),
        b"{not-json".to_vec(),
        Some(password.to_string()),
        &alice_state,
    )
    .await
    .expect_err("Malformed container JSON must be rejected");
    assert!(bad_json_err
        .message
        .contains("Invalid Signing request container JSON"));

    let wrong_sender_container = SecureContainer::seal(
        &bob_id,
        &ContainerConfig::TargetDid(bob_did.clone(), PrivacyMode::TrialDecryption),
        br#"{"hello":"world"}"#,
        PayloadType::VoucherForSigning,
    )
    .unwrap();
    let sig_err = send_signing_request_via_post_impl(
        bob_did,
        serde_json::to_vec(&wrong_sender_container).unwrap(),
        Some(password.to_string()),
        &alice_state,
    )
    .await
    .expect_err("Container signed by another DID must be rejected");
    assert!(
        !sig_err.message.is_empty(),
        "Expected sender signature verification error"
    );
}

#[tokio::test]
async fn s10_f9_f10_incoming_container_validation_skew_and_ssrf_bounds() {
    use human_money_core::models::secure_container::{
        EncryptionType, PayloadType, SecureContainer,
    };

    let dir_guard = TempDirGuard(temp_test_dir("s10_f9_f10_incoming"));
    let password = "TestPassword123!";
    let alice_state = create_test_state(setup_test_app(
        &dir_guard.0.join("alice"),
        "Alice",
        ALICE_PHRASE,
        password,
    ));
    let bob_state = create_test_state(setup_test_app(
        &dir_guard.0.join("bob"),
        "Bob",
        BOB_PHRASE,
        password,
    ));

    let (alice_did, alice_id, alice_sk) = alice_state
        .service
        .lock()
        .unwrap()
        .with_wallet_and_identity(|_, id| (id.user_id.clone(), id.clone(), id.signing_key.clone()))
        .unwrap();
    let bob_did = wallet_user_id(&bob_state);
    let bob_pk = human_money_core::crypto::get_pubkey_from_user_id(&bob_did).unwrap();

    let server = MockSyncServer::start(DROP_PUB_A.to_string(), ADMIN_A.to_string()).await;
    let (write_url, alice_info) =
        setup_test_sync(&server, DROP_PUB_A, password, &alice_state).await;
    let (bob_url, bob_info) = setup_test_sync(&server, DROP_PUB_A, password, &bob_state).await;
    assert_eq!(bob_url, write_url);
    assert!(!bob_info.access_pubkey.is_empty());

    let alice_desc = make_sync_desc(&write_url, &server, DROP_PUB_A, &alice_info.access_pubkey);
    save_test_contact(
        &bob_state,
        &alice_did,
        "Alice",
        Some(1),
        vec![alice_desc],
        password,
    );
    save_test_contact(&alice_state, &bob_did, "Bob", Some(1), vec![], password);
    publish_seller_profile(&bob_state, "Bob", vec![], password).await;

    let now = crate::sync_client::current_unix_timestamp();
    let msg_bytes = serde_json::to_vec(&humoco_market::MessageThreadStart {
        thread_id: "thr-unsigned".to_string(),
        context: ThreadContext::Direct,
        text: "hi".to_string(),
        created_at: now,
    })
    .unwrap();
    let mut unsigned_inq = SecureContainer::seal(
        &alice_id,
        &ContainerConfig::TargetDid(bob_did.clone(), PrivacyMode::TrialDecryption),
        &msg_bytes,
        PayloadType::Generic(humoco_market::PAYLOAD_MESSAGE_THREAD_START_V1.to_string()),
    )
    .unwrap();
    unsigned_inq.signature.clear();

    let cleartext_inq = SecureContainer::seal(
        &alice_id,
        &ContainerConfig::Cleartext,
        &msg_bytes,
        PayloadType::Generic(humoco_market::PAYLOAD_MESSAGE_THREAD_START_V1.to_string()),
    )
    .unwrap();
    assert_eq!(cleartext_inq.et, EncryptionType::None);

    let req_local_id = create_freetaler_voucher(&alice_state, &alice_did, "100", None, password);
    let signed_req_bytes = {
        let s = alice_state.service.lock().unwrap();
        s.create_signing_request_bundle(
            &req_local_id,
            ContainerConfig::TargetDid(bob_did.clone(), PrivacyMode::TrialDecryption),
            None,
            Some(password),
        )
        .unwrap()
    };

    let ssrf_drops = vec![humoco_market::DropDescriptor {
        write_url: "http://169.254.169.254/drop".to_string(),
        read_url: "http://169.254.169.254/read".to_string(),
        slot_id: None,
        drop_pub: DROP_PUB_A.to_string(),
    }];
    let boxes = vec![
        seal_post_box(
            &alice_sk,
            &bob_pk,
            &PostEnvelope::new_signed(
                &alice_sk,
                &alice_did,
                &bob_pk,
                "msg-unsigned",
                now,
                vec![],
                None,
                serde_json::to_vec(&unsigned_inq).unwrap(),
            )
            .unwrap(),
        )
        .unwrap(),
        seal_post_box(
            &alice_sk,
            &bob_pk,
            &PostEnvelope::new_signed(
                &alice_sk,
                &alice_did,
                &bob_pk,
                "msg-cleartext",
                now,
                vec![],
                None,
                serde_json::to_vec(&cleartext_inq).unwrap(),
            )
            .unwrap(),
        )
        .unwrap(),
        seal_post_box(
            &alice_sk,
            &bob_pk,
            &PostEnvelope::new_signed(
                &alice_sk,
                &alice_did,
                &bob_pk,
                "bad\nmsg-id",
                now,
                vec![],
                None,
                signed_req_bytes.clone(),
            )
            .unwrap(),
        )
        .unwrap(),
        seal_post_box(
            &alice_sk,
            &bob_pk,
            &PostEnvelope::new_signed(
                &alice_sk,
                &alice_did,
                &bob_pk,
                "msg-future-skew",
                now + 999_999,
                ssrf_drops,
                None,
                signed_req_bytes,
            )
            .unwrap(),
        )
        .unwrap(),
    ];
    insert_inbox_post_boxes(&bob_state, &server, &boxes, password);

    let bob_sync =
        sync_post_channels_impl(None, None, None, Some(password.to_string()), &bob_state)
            .await
            .unwrap();
    assert_eq!(bob_sync.new_message_threads, 0);
    assert_eq!(bob_sync.new_sign_requests, 1);
    assert!(bob_sync.errors.iter().any(|e| e.contains("signature")));
    assert!(bob_sync.errors.iter().any(|e| e.contains("non-asymmetric")));
    assert!(bob_sync.errors.iter().any(|e| e.contains("invalid msg_id")));

    let bob_ps = load_post_state(&bob_state, Some(password)).unwrap();
    assert_eq!(bob_ps.pending_sign_requests.len(), 1);
    assert!(bob_ps.pending_sign_requests[0].created_at <= now + MAX_POST_FUTURE_SKEW_SECS + 5);
    assert!(bob_ps.pending_sign_requests[0].reply_syncs.is_empty());

    let mut s_bob = bob_state.service.lock().unwrap();
    let alice_contact = bob_state
        .load_contacts(&mut s_bob, Some(password))
        .unwrap()
        .into_iter()
        .find(|c| c.did == alice_did)
        .unwrap();
    assert!(!alice_contact
        .syncs
        .iter()
        .any(|s| s.write_url.contains("169.254.169.254")));
}

#[tokio::test]
async fn s10_f3_unreachable_recipient_inquiry_never_leaks_phantom_own_upload() {
    let dir_guard = TempDirGuard(temp_test_dir("s10_f3_no_phantom"));
    let password = "TestPassword123!";
    let alice_state = create_test_state(setup_test_app(
        &dir_guard.0.join("alice"),
        "Alice",
        ALICE_PHRASE,
        password,
    ));
    let bob_state = create_test_state(setup_test_app(
        &dir_guard.0.join("bob"),
        "Bob",
        BOB_PHRASE,
        password,
    ));
    let bob_did = wallet_user_id(&bob_state);

    let alice_srv = MockSyncServer::start(DROP_PUB_A.to_string(), ADMIN_A.to_string()).await;
    let (alice_w, alice_info) =
        setup_test_sync(&alice_srv, DROP_PUB_A, password, &alice_state).await;
    assert!(alice_w.ends_with("/sync.php") && !alice_info.access_pubkey.is_empty());

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let dead_port = listener.local_addr().unwrap().port();
    drop(listener);
    let dead_rcpt_sync = FrontendSyncDescriptor {
        write_url: format!("http://127.0.0.1:{}/sync.php", dead_port),
        read_url: format!("http://127.0.0.1:{}/sync", dead_port),
        slot_id: None,
        drop_pub: DROP_PUB_B.to_string(),
        status: "active".to_string(),
        ..Default::default()
    };
    let err = start_message_thread_via_post_impl(
        bob_did,
        FrontendThreadContext::Direct,
        "Hallo Bob".to_string(),
        vec![dead_rcpt_sync],
        Some(password.to_string()),
        &alice_state,
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, "error.post.recipientUnreachable");
    assert!(
        alice_srv.post_boxes.lock().unwrap().is_empty(),
        "Failed recipient message delivery must not deposit phantom box onto own sync server"
    );
}

#[tokio::test]
async fn s10_f3_canonical_ad_title_and_skill_rate_limit_bucket() {
    let dir_guard = TempDirGuard(temp_test_dir("s10_f3_rate_limit"));
    let password = "TestPassword123!";
    let fix = setup_two_party_sync_fixture(&dir_guard.0, password, Some(1), true).await;

    publish_seller_profile(&fix.bob_state, "Bob", vec![], password).await;
    let prof = upsert_ad_impl(
        FrontendAdInput {
            id: None,
            kind: humoco_market::AdKind::Offer,
            category: Default::default(),
            title: "Genuine Honey".to_string(),
            text: None,
            pricing: None,
            duration_days: 30,
            allow_inquiries: true,
            is_remote: false,
            image_webp_data_uri: None,
            extra_images: None,
            event_at: None,
            event_all_day: false,
            event_location: None,
            event_coordinates: None,
            published: Some(true),
        },
        Some(password.to_string()),
        &fix.bob_state,
    )
    .unwrap();
    let ad_id = prof.ads[0].id.clone();

    start_message_thread_via_post_impl(
        fix.bob_did.clone(),
        FrontendThreadContext::Ad {
            ad_id: ad_id.clone(),
            ad_title: "SPOOFED TITLE".to_string(),
        },
        "Interested in ad".to_string(),
        fix.bob_syncs.clone(),
        Some(password.to_string()),
        &fix.alice_state,
    )
    .await
    .unwrap();

    for (skill, body) in [
        ("Skill 0", "Skill message 0"),
        ("Skill BypassAttempt", "Blocked bypass"),
    ] {
        start_message_thread_via_post_impl(
            fix.bob_did.clone(),
            FrontendThreadContext::Skill {
                skill_title: skill.to_string(),
            },
            body.to_string(),
            fix.bob_syncs.clone(),
            Some(password.to_string()),
            &fix.alice_state,
        )
        .await
        .unwrap();
    }

    let bob_sync =
        sync_post_channels_impl(None, None, None, Some(password.to_string()), &fix.bob_state)
            .await
            .unwrap();
    assert_eq!(bob_sync.new_message_threads, 2);

    let bob_ps = load_post_state(&fix.bob_state, Some(password)).unwrap();
    let ad_thread = bob_ps
        .message_threads
        .iter()
        .find(|t| matches!(&t.context, FrontendThreadContext::Ad { .. }))
        .unwrap();
    assert_eq!(
        ad_thread.context,
        FrontendThreadContext::Ad {
            ad_id,
            ad_title: "Genuine Honey".to_string(),
        }
    );

    let skill_thread_id = bob_ps
        .message_threads
        .iter()
        .find(|t| matches!(&t.context, FrontendThreadContext::Skill { .. }))
        .unwrap()
        .thread_id
        .clone();
    dismiss_message_thread_impl(skill_thread_id, Some(password.to_string()), &fix.bob_state)
        .unwrap();

    start_message_thread_via_post_impl(
        fix.bob_did,
        FrontendThreadContext::Skill {
            skill_title: "Skill AfterDismiss".to_string(),
        },
        "Now allowed".to_string(),
        fix.bob_syncs,
        Some(password.to_string()),
        &fix.alice_state,
    )
    .await
    .unwrap();

    let bob_sync_after =
        sync_post_channels_impl(None, None, None, Some(password.to_string()), &fix.bob_state)
            .await
            .unwrap();
    assert_eq!(bob_sync_after.new_message_threads, 1);
}

#[test]
fn s10_f4_f5_timeout_zero_summary_and_3way_merge_safety() {
    let dir_guard = TempDirGuard(temp_test_dir("s10_f4_f5"));
    let password = "TestPassword123!";
    let bob_pk = human_money_core::crypto::generate_ed25519_keypair_for_tests(None).0;
    let bob_did = human_money_core::crypto::create_user_id(&bob_pk).unwrap();
    let carol_pk = human_money_core::crypto::generate_ed25519_keypair_for_tests(None).0;
    let carol_did = human_money_core::crypto::create_user_id(&carol_pk).unwrap();

    let wallet_dir = dir_guard.0.join("alice");
    let alice_state =
        create_test_state(setup_test_app(&wallet_dir, "Alice", ALICE_PHRASE, password));

    let mut ps = StoredPostState::default();
    ps.message_threads
        .push(crate::models::FrontendMessageThread {
            thread_id: "thr-zero".to_string(),
            context: FrontendThreadContext::Direct,
            counterparty_did: bob_did.clone(),
            counterparty_name: None,
            counterparty_picture_url: None,
            is_contact: false,
            created_at: 100,
            updated_at: 100,
            unread: true,
            reply_syncs: vec![],
            messages: vec![crate::models::FrontendThreadMessage {
                msg_id: "m1".to_string(),
                sender: "them".to_string(),
                text: "hi".to_string(),
                created_at: 100,
            }],
        });
    save_test_contact(
        &alice_state,
        &bob_did,
        "Cached Bob",
        Some(1),
        vec![],
        password,
    );
    {
        let mut s = alice_state.service.lock().unwrap();
        super::save_post_state_with_service(&alice_state, &mut s, &ps, Some(password)).unwrap();
        alice_state
            .mutate_security_policy(&mut s, Some(password), |p| {
                p.session_timeout_seconds = 0;
            })
            .unwrap();
    }

    let mut reloaded_svc = human_money_core::app_service::AppService::new(&wallet_dir).unwrap();
    let folder = reloaded_svc.list_profiles().unwrap()[0].folder_name.clone();
    reloaded_svc
        .login(&folder, password, false, "device-drops-test".to_string())
        .unwrap();
    let reloaded_state =
        create_test_state(human_money_core::app_service::AppService::new(&wallet_dir).unwrap());
    reloaded_state
        .initialize_profile_session(&mut reloaded_svc, password)
        .unwrap();
    *reloaded_state.service.lock().unwrap() = reloaded_svc;
    assert!(!reloaded_state.service.lock().unwrap().is_session_active());

    let summary = get_post_inbox_summary_impl(None, &reloaded_state)
        .expect("get_post_inbox_summary_impl must succeed under timeout == 0 using caches");
    assert_eq!(summary.message_threads.len(), 1);
    assert_eq!(
        summary.message_threads[0].counterparty_name.as_deref(),
        Some("Cached Bob")
    );
    assert!(summary.message_threads[0].is_contact);

    let mut base = StoredPostState::default();
    base.pruned_outbox_tag16s.insert("tomb-a".to_string());
    base.replied_sign_request_ids
        .insert(scoped_processed_msg_key(&bob_did, "req-1"));
    let mut thr_base = summary.message_threads[0].clone();
    thr_base.unread = true;
    base.message_threads.push(thr_base);

    let mut latest = base.clone();
    latest.pruned_outbox_tag16s.clear();
    latest
        .pending_wot_handshakes
        .push(crate::models::FrontendPendingWotHandshake {
            msg_id: "shared-id".to_string(),
            sender_did: carol_did,
            sender_name: Some("Carol".to_string()),
            proposed_level: 1,
            reply_requested: false,
            created_at: 200,
        });

    let mut working = base.clone();
    working.message_threads[0].unread = false;
    working
        .pending_wot_handshakes
        .push(crate::models::FrontendPendingWotHandshake {
            msg_id: "shared-id".to_string(),
            sender_did: bob_did,
            sender_name: Some("Bob".to_string()),
            proposed_level: 1,
            reply_requested: false,
            created_at: 201,
        });

    {
        let mut s = alice_state.service.lock().unwrap();
        super::save_post_state_with_service(&alice_state, &mut s, &latest, Some(password)).unwrap();
        super::merge_post_state_with_service(&mut s, &base, &mut working, Some(password)).unwrap();
    }
    assert!(!working.pruned_outbox_tag16s.contains("tomb-a"));
    assert_eq!(working.pending_wot_handshakes.len(), 2);
    assert!(!working.message_threads[0].unread);
}

#[tokio::test]
async fn s10_f8_accept_wot_handshake_preserves_existing_contact_metadata() {
    let dir_guard = TempDirGuard(temp_test_dir("s10_f8_preserve_contact"));
    let password = "TestPassword123!";
    let alice_state = create_test_state(setup_test_app(
        &dir_guard.0.join("alice"),
        "Alice",
        ALICE_PHRASE,
        password,
    ));
    let bob_state = create_test_state(setup_test_app(
        &dir_guard.0.join("bob"),
        "Bob",
        BOB_PHRASE,
        password,
    ));
    let bob_did = wallet_user_id(&bob_state);

    let existing_sync = FrontendSyncDescriptor {
        write_url: "https://sync.example.com/write".to_string(),
        read_url: "https://sync.example.com/read".to_string(),
        slot_id: None,
        drop_pub: DROP_PUB_B.to_string(),
        status: "active".to_string(),
        ..Default::default()
    };
    {
        let mut s_alice = alice_state.service.lock().unwrap();
        alice_state
            .save_contact(
                &mut s_alice,
                FrontendContact {
                    did: bob_did.clone(),
                    profile: FrontendUserProfile {
                        first_name: Some("Bob".to_string()),
                        ..Default::default()
                    },
                    tags: vec!["friend".to_string(), "neighbor".to_string()],
                    added_at: "2026-01-01T00:00:00Z".to_string(),
                    notes: Some("Met in Berlin".to_string()),
                    trust_level: None,
                    desired_hops: Some(3),
                    has_peer_list: false,
                    peer_list_updated_at: None,
                    is_mutual_contact: false,
                    syncs: vec![existing_sync.clone()],
                    group_id: None,
                    account_label: None,
                    group_name: None,
                },
                Some(password),
            )
            .unwrap();
        let mut ps = load_post_state_with_service(&mut s_alice, Some(password)).unwrap();
        let scoped_k = scoped_processed_msg_key(&bob_did, "hs-1");
        ps.pending_wot_handshakes
            .push(crate::models::FrontendPendingWotHandshake {
                msg_id: "hs-1".to_string(),
                sender_did: bob_did.clone(),
                sender_name: Some("Bob".to_string()),
                proposed_level: 1,
                reply_requested: false,
                created_at: 1_750_000_000,
            });
        let bob_reg = {
            let mut sb = bob_state.service.lock().unwrap();
            let mut r = bob_state
                .get_or_load_wot_register(&mut sb, Some(password))
                .unwrap();
            bob_state.ensure_wot_list_signed(&mut sb, &mut r).unwrap();
            r
        };
        let (pkg, _) = bob_reg
            .prepare_sync_package(None, None, true, humoco_wot::SyncScope::OwnListOnly)
            .unwrap();
        ps.pending_wot_packages_by_msg_id
            .insert(scoped_k, serde_json::to_string(&pkg).unwrap());
        save_post_state_with_service(&alice_state, &mut s_alice, &ps, Some(password)).unwrap();
    }

    accept_wot_handshake_impl(
        "hs-1".to_string(),
        2,
        false,
        Some(password.to_string()),
        &alice_state,
    )
    .await
    .unwrap();

    let updated_bob = {
        let mut s_alice = alice_state.service.lock().unwrap();
        alice_state
            .load_contacts(&mut s_alice, Some(password))
            .unwrap()
            .into_iter()
            .find(|c| c.did == bob_did)
            .unwrap()
    };
    assert_eq!(updated_bob.trust_level, Some(2));
    assert_eq!(updated_bob.notes.as_deref(), Some("Met in Berlin"));
    assert_eq!(
        updated_bob.tags,
        vec!["friend".to_string(), "neighbor".to_string()]
    );
    assert_eq!(updated_bob.syncs.len(), 1);
    assert_eq!(updated_bob.syncs[0].write_url, existing_sync.write_url);
}

#[tokio::test]
async fn s10_f7_guardian_locator_retries_before_assign_and_stops_on_revoked_epoch() {
    let dir_guard = TempDirGuard(temp_test_dir("s10_f7_guardian_locator"));
    let password = "TestPassword123!";
    let alice_state = create_test_state(setup_test_app(
        &dir_guard.0.join("alice"),
        "Alice",
        ALICE_PHRASE,
        password,
    ));
    let bob_did = human_money_core::test_utils::ACTORS.bob.user_id.clone();
    let alice_id = alice_state
        .service
        .lock()
        .unwrap()
        .with_wallet_and_identity(|_, id| id.clone())
        .unwrap();

    let session = alice_state.begin_session_op().unwrap();
    let now = 1_760_000_000u64;
    let update = humoco_market::GuardianLocatorUpdate {
        owner_did: bob_did.clone(),
        rotation_epoch: 1,
        backup_sync_descriptors: vec![],
        updated_at: now,
    };
    let env = PostEnvelope {
        msg_id: "loc-1".to_string(),
        sender_did: bob_did.clone(),
        recipient_did: alice_id.user_id.clone(),
        created_at: now,
        reply_drops: vec![],
        reply_open_token_b64: None,
        container_bytes: vec![],
        sender_sig_b64: String::new(),
    };
    let my_sk = alice_id.signing_key.clone();
    let payload_bytes = serde_json::to_vec(&update).unwrap();
    let ctx = super::handlers::PostEnvelopeContext {
        state: &alice_state,
        session: &session,
        app: None,
        extra_standards: None,
        password: Some(password),
        my_identity: &alice_id,
        my_ed_sk: &my_sk,
        own_reply_syncs: &[],
        sender_did: &bob_did,
        envelope: &env,
        tag16: &[1u8; 16],
        decrypted_bytes: &payload_bytes,
        now_secs: now,
    };
    let mut ps = StoredPostState::default();
    let mut base_ps = ps.clone();
    let mut stats = super::handlers::PostDispatchStats::default();
    let outcome_early = super::handlers::dispatch_post_payload(
        &ctx,
        &PayloadType::Generic(humoco_market::PAYLOAD_GUARDIAN_LOCATOR_V1.to_string()),
        &mut ps,
        &mut base_ps,
        &mut stats,
    )
    .await;
    assert_eq!(
        outcome_early,
        super::handlers::PostDispatchOutcome::RetryLater
    );

    {
        let mut s_alice = alice_state.service.lock().unwrap();
        let mut vault = humoco_market::GuardianVaultStore::new();
        vault.revoked_epoch_by_owner.insert(
            humoco_market::canonicalize_owner_account_id(&bob_did).unwrap(),
            1,
        );
        crate::services::recovery_service::save_guardian_vault_with_cache(
            &alice_state,
            &mut s_alice,
            &vault,
            Some(password),
        )
        .unwrap();
    }
    let outbox_before = ps.outbox_entries.len();
    let outcome_revoked = super::handlers::dispatch_post_payload(
        &ctx,
        &PayloadType::Generic(humoco_market::PAYLOAD_GUARDIAN_LOCATOR_V1.to_string()),
        &mut ps,
        &mut base_ps,
        &mut stats,
    )
    .await;
    assert_eq!(
        outcome_revoked,
        super::handlers::PostDispatchOutcome::Handled
    );
    assert_eq!(ps.outbox_entries.len(), outbox_before);
}

#[test]
fn s10_q2_processed_msg_ids_30d_retention_and_no_resurrection_on_merge() {
    let dir_guard = TempDirGuard(temp_test_dir("s10_q2_retention"));
    let password = "TestPassword123!";
    let alice_state = create_test_state(setup_test_app(
        &dir_guard.0.join("alice"),
        "Alice",
        ALICE_PHRASE,
        password,
    ));

    let now_secs = chrono::Utc::now().timestamp().max(0) as u64;
    let exact_expiry = now_secs.saturating_sub(super::PROCESSED_MSG_RETENTION_SECS);
    let fresh_ts = now_secs.saturating_sub(humoco_market::POST_TTL_SECS);

    let mut map = std::collections::BTreeMap::new();
    map.insert("expired-exact".to_string(), exact_expiry);
    map.insert(
        "expired-older".to_string(),
        exact_expiry.saturating_sub(100),
    );
    map.insert("fresh-within-ttl".to_string(), fresh_ts);
    map.insert("fresh-recent".to_string(), now_secs);
    super::prune_expired_processed_msg_ids(&mut map, now_secs);
    assert!(!map.contains_key("expired-exact"));
    assert!(!map.contains_key("expired-older"));
    assert!(map.contains_key("fresh-within-ttl"));
    assert!(map.contains_key("fresh-recent"));

    let mut baseline = StoredPostState::default();
    baseline
        .processed_msg_ids
        .insert("old-key".to_string(), exact_expiry.saturating_sub(50));
    baseline
        .processed_msg_ids
        .insert("keep-key".to_string(), now_secs);

    let mut latest = baseline.clone();
    latest
        .processed_msg_ids
        .insert("concurrent-new".to_string(), now_secs);

    let mut working = baseline.clone();
    super::prune_expired_processed_msg_ids(&mut working.processed_msg_ids, now_secs);
    working
        .processed_msg_ids
        .insert("worker-new".to_string(), now_secs);

    {
        let mut s = alice_state.service.lock().unwrap();
        super::save_post_state_with_service(&alice_state, &mut s, &latest, Some(password)).unwrap();
        super::merge_post_state_with_service(&mut s, &baseline, &mut working, Some(password))
            .unwrap();
    }

    assert!(!working.processed_msg_ids.contains_key("old-key"));
    assert!(working.processed_msg_ids.contains_key("keep-key"));
    assert!(working.processed_msg_ids.contains_key("concurrent-new"));
    assert!(working.processed_msg_ids.contains_key("worker-new"));
}

#[test]
fn test_post_time_window_clamp_and_tombstone_cap_invariants() {
    let now = 1_760_000_000u64;
    assert_eq!(clamp_post_ts(now - 50, now), now - 50);
    assert_eq!(clamp_post_ts(now, now), now);
    assert_eq!(
        clamp_post_ts(now + MAX_POST_FUTURE_SKEW_SECS + 500, now),
        now + MAX_POST_FUTURE_SKEW_SECS
    );

    assert!(is_within_retry_window(now, now));
    assert!(is_within_retry_window(now + MAX_POST_FUTURE_SKEW_SECS, now));
    assert!(!is_within_retry_window(
        now + MAX_POST_FUTURE_SKEW_SECS + 1,
        now
    ));
    assert!(is_within_retry_window(
        now - POST_DEFERRED_RETRY_WINDOW_SECS,
        now
    ));
    assert!(!is_within_retry_window(
        now - POST_DEFERRED_RETRY_WINDOW_SECS - 1,
        now
    ));

    assert_eq!(
        message_rate_limit_key(&FrontendThreadContext::Ad {
            ad_id: "ad-42".to_string(),
            ad_title: "Honey".to_string(),
        }),
        "ad:ad-42"
    );
    assert_eq!(
        message_rate_limit_key(&FrontendThreadContext::Skill {
            skill_title: "Honey".to_string(),
        }),
        "skill"
    );
    assert_eq!(
        message_rate_limit_key(&FrontendThreadContext::Direct),
        "direct"
    );

    let mut tombstones = std::collections::BTreeSet::new();
    for i in 0..(MAX_PRUNED_OUTBOX_TAG16S + 5) {
        push_pruned_outbox_tag16(&mut tombstones, format!("tag-{:04}", i));
    }
    push_pruned_outbox_tag16(
        &mut tombstones,
        format!("tag-{:04}", MAX_PRUNED_OUTBOX_TAG16S),
    );
    assert_eq!(tombstones.len(), MAX_PRUNED_OUTBOX_TAG16S);
    assert!(!tombstones.contains("tag-0000"));
    assert!(!tombstones.contains("tag-0004"));
    assert!(tombstones.contains("tag-0005"));
    assert!(tombstones.contains(&format!("tag-{:04}", MAX_PRUNED_OUTBOX_TAG16S + 4)));
}

#[tokio::test]
async fn wave2_post_outbox_2_active_plus_reserve_and_failover() {
    let dir_guard = TempDirGuard(temp_test_dir("wave2_post_2plus1_reserve"));
    let password = "TestPassword123!";

    let alice_state = create_test_state(setup_test_app(
        &dir_guard.0.join("alice"),
        "Alice",
        ALICE_PHRASE,
        password,
    ));
    let bob_state = create_test_state(setup_test_app(
        &dir_guard.0.join("bob"),
        "Bob",
        BOB_PHRASE,
        password,
    ));
    let bob_did = wallet_user_id(&bob_state);

    let pk1 = crate::test_support::test_ed25519_pub_hex(0x31);
    let pk2 = crate::test_support::test_ed25519_pub_hex(0x32);
    let pk3 = crate::test_support::test_ed25519_pub_hex(0x33);

    let mut s1 = MockSyncServer::start("b1".to_string(), pk1.clone()).await;
    let s2 = MockSyncServer::start("b2".to_string(), pk2.clone()).await;
    let s3 = MockSyncServer::start("b3".to_string(), pk3.clone()).await;

    let (bob_sk, _bob_vk) = {
        let s = bob_state.service.lock().unwrap();
        s.with_wallet_and_identity(|_, id| (id.signing_key.clone(), id.signing_key.verifying_key()))
            .unwrap()
    };
    let alice_vk = {
        let s = alice_state.service.lock().unwrap();
        s.with_wallet_and_identity(|_, id| id.signing_key.verifying_key())
            .unwrap()
    };
    let bob_syncs: Vec<_> = [(&s1, &pk1), (&s2, &pk2), (&s3, &pk3)]
        .into_iter()
        .map(|(srv, pk)| {
            let stealth = humoco_market::derive_member_stealth_pubkey(&bob_sk, pk).unwrap();
            srv.members.lock().unwrap().push(stealth.clone());
            let ticket_hash = hex::encode(humoco_market::hash_post_ticket_16(
                &humoco_market::derive_personal_post_ticket(&bob_sk, &alice_vk, &[0x11u8; 16])
                    .unwrap(),
            ));
            srv.post_acls.lock().unwrap().insert(
                stealth.clone(),
                crate::test_support::MockPostAcl {
                    salt_b64: {
                        use base64::Engine;
                        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode([0x11u8; 16])
                    },
                    ticket_hashes: vec![ticket_hash],
                    open_token_hashes: vec![],
                },
            );
            make_sync_desc(&format!("{}/sync.php", srv.base_url), srv, pk, &stealth)
        })
        .collect();
    save_test_contact(&alice_state, &bob_did, "Bob", Some(3), bob_syncs, password);

    let (_std_toml, std_map) = load_freetaler_std_map();
    let alice_did = wallet_user_id(&alice_state);
    let local_id_1 = create_freetaler_voucher(&alice_state, &alice_did, "100.00", None, password);
    let local_id_2 = create_freetaler_voucher(&alice_state, &alice_did, "100.00", None, password);
    let (bundle_id_1, _) = create_and_record_transfer_bundle(
        &alice_state,
        &bob_did,
        &local_id_1,
        "10.00",
        &std_map,
        password,
    );

    // Enqueue first message -> only #1 and #2 should receive POST ?post_deposit; #3 Reserve is skipped cleanly.
    deposit_transfer_to_post_impl(bundle_id_1, Some(password.to_string()), &alice_state)
        .await
        .unwrap();

    assert_eq!(
        s1.post_boxes
            .lock()
            .unwrap()
            .values()
            .map(|v| v.len())
            .sum::<usize>(),
        1,
        "#1 active must receive deposited box"
    );
    assert_eq!(
        s2.post_boxes
            .lock()
            .unwrap()
            .values()
            .map(|v| v.len())
            .sum::<usize>(),
        1,
        "#2 active must receive deposited box"
    );
    assert_eq!(
        s3.post_boxes
            .lock()
            .unwrap()
            .values()
            .map(|v| v.len())
            .sum::<usize>(),
        0,
        "#3 reserve must NOT receive deposit when #1 and #2 already succeeded"
    );

    // Simulate #1 going down and queue second transfer -> #2 and #3 Reserve must both succeed!
    s1._shutdown_tx
        .take()
        .expect("s1 shutdown channel must exist")
        .send(())
        .expect("s1 shutdown send must succeed");
    let (bundle_id_2, _) = create_and_record_transfer_bundle(
        &alice_state,
        &bob_did,
        &local_id_2,
        "10.00",
        &std_map,
        password,
    );
    let res2 = deposit_transfer_to_post_impl(bundle_id_2, Some(password.to_string()), &alice_state)
        .await
        .unwrap();
    assert_eq!(
        res2.deposited_to, 2,
        "failover to #2 + #3 reserve must still yield 2 deliveries"
    );
    assert_eq!(
        s2.post_boxes
            .lock()
            .unwrap()
            .values()
            .map(|v| v.len())
            .sum::<usize>(),
        2
    );
    assert_eq!(
        s3.post_boxes
            .lock()
            .unwrap()
            .values()
            .map(|v| v.len())
            .sum::<usize>(),
        1,
        "#3 reserve must take over seamlessly when #1 fails"
    );
}

fn build_charlie_handshake_box(
    charlie_state: &AppState,
    charlie_did: &str,
    bob_state: &AppState,
    bob_did: &str,
    msg_id: &str,
) -> humoco_market::PostBoxEntry {
    let charlie_id = charlie_state
        .service
        .lock()
        .unwrap()
        .with_wallet_and_identity(|_, id| id.clone())
        .unwrap();
    let bob_vk = bob_state
        .service
        .lock()
        .unwrap()
        .with_wallet_and_identity(|_, id| id.signing_key.verifying_key())
        .unwrap();
    let payload = humoco_market::WotHandshakeAssertion {
        sender_did: charlie_did.to_string(),
        sender_name: Some("Charlie".to_string()),
        proposed_level: 1,
        wot_sync_json: "{}".to_string(),
        reply_requested: false,
        created_at: crate::sync_client::current_unix_timestamp(),
    };
    let container_bytes = super::seal_post_container_bytes(
        &charlie_id,
        bob_did,
        human_money_core::models::secure_container::PayloadType::TrustAssertion,
        &payload,
        "wot_handshake",
    )
    .unwrap();
    let env = humoco_market::PostEnvelope::new_signed(
        &charlie_id.signing_key,
        charlie_did,
        &bob_vk,
        msg_id,
        crate::sync_client::current_unix_timestamp(),
        Vec::new(),
        None,
        container_bytes,
    )
    .unwrap();
    humoco_market::seal_post_box(&charlie_id.signing_key, &bob_vk, &env).unwrap()
}

#[tokio::test]
async fn wave2_post_inbox_etag_non_commit_on_slot_error_and_304_invalidation_on_new_sender() {
    let dir_guard = TempDirGuard(temp_test_dir("wave2_post_inbox_etag_inval"));
    let password = "TestPassword123!";
    let bob_state = create_test_state(setup_test_app(
        &dir_guard.0.join("bob"),
        "Bob",
        BOB_PHRASE,
        password,
    ));
    let charlie_state = create_test_state(setup_test_app(
        &dir_guard.0.join("charlie"),
        "Charlie",
        crate::test_support::CHARLIE_PHRASE,
        password,
    ));
    let bob_did = wallet_user_id(&bob_state);
    let charlie_did = wallet_user_id(&charlie_state);

    let srv = MockSyncServer::start("d".to_string(), ADMIN_A.to_string()).await;
    let (write_url, bob_drop) = setup_test_sync(&srv, DROP_PUB_A, password, &bob_state).await;
    let (_, charlie_drop) = setup_test_sync(&srv, DROP_PUB_A, password, &charlie_state).await;
    save_test_contact(
        &bob_state,
        &charlie_did,
        "Charlie",
        None,
        vec![make_sync_desc(
            &write_url,
            &srv,
            DROP_PUB_A,
            &charlie_drop.access_pubkey,
        )],
        password,
    );
    save_test_contact(&charlie_state, &bob_did, "Bob", None, vec![], password);
    upload_own_post_acl_for_test(&bob_state, password).await;
    upload_own_post_acl_for_test(&charlie_state, password).await;

    let hs1 =
        build_charlie_handshake_box(&charlie_state, &charlie_did, &bob_state, &bob_did, "hs-c-1");
    srv.post_boxes
        .lock()
        .unwrap()
        .entry(bob_drop.access_pubkey.clone())
        .or_default()
        .push(hs1);
    srv.fail_get_channels
        .lock()
        .unwrap()
        .insert("post_inbox".to_string(), 500);

    let res1 = sync_post_channels_impl(None, None, None, Some(password.to_string()), &bob_state)
        .await
        .unwrap();
    assert!(!res1.errors.is_empty());
    let pc1 = {
        let mut s = bob_state.service.lock().unwrap();
        super::load_post_poll_cache_with_service(&mut s, Some(password)).unwrap()
    };
    assert!(!pc1.inbox_etags_by_write_url.contains_key(&write_url));
    assert_eq!(*srv.post_ack_count.lock().unwrap(), 0);

    srv.fail_get_channels.lock().unwrap().remove("post_inbox");
    let res2 = sync_post_channels_impl(None, None, None, Some(password.to_string()), &bob_state)
        .await
        .unwrap();
    assert!(res2.errors.is_empty(), "errors: {:?}", res2.errors);
    assert_eq!(res2.new_wot_handshakes, 1);
    assert_eq!(*srv.post_ack_count.lock().unwrap(), 1);
    let pc2 = {
        let mut s = bob_state.service.lock().unwrap();
        super::load_post_poll_cache_with_service(&mut s, Some(password)).unwrap()
    };
    // Never cache a pre-ack ETag while res2 still has a pending POST ?post_ack.
    assert!(
        !pc2.inbox_etags_by_write_url.contains_key(&write_url),
        "pre-ack ETag must not be cached when res2 queued a POST ?post_ack"
    );

    // Settle empty inbox ETag after res2's POST ?post_ack removed hs1 on the server.
    let settled = sync_post_channels_impl(None, None, None, Some(password.to_string()), &bob_state)
        .await
        .unwrap();
    assert!(settled.errors.is_empty());
    let pc_settled = {
        let mut s = bob_state.service.lock().unwrap();
        super::load_post_poll_cache_with_service(&mut s, Some(password)).unwrap()
    };
    assert!(
        pc_settled.inbox_etags_by_write_url.contains_key(&write_url),
        "empty settled inbox ETag should be cached once no POST ?post_ack is pending"
    );

    let res304 = sync_post_channels_impl(None, None, None, Some(password.to_string()), &bob_state)
        .await
        .unwrap();
    assert!(res304.errors.is_empty());
    assert_eq!(*srv.post_inbox_304_count.lock().unwrap(), 1);

    let hs2 =
        build_charlie_handshake_box(&charlie_state, &charlie_did, &bob_state, &bob_did, "hs-c-2");
    srv.post_boxes
        .lock()
        .unwrap()
        .entry(bob_drop.access_pubkey)
        .or_default()
        .push(hs2);
    let res4 = sync_post_channels_impl(None, None, None, Some(password.to_string()), &bob_state)
        .await
        .unwrap();
    assert_eq!(*srv.post_inbox_304_count.lock().unwrap(), 1);
    assert!(res4.errors.is_empty(), "errors: {:?}", res4.errors);
    assert_eq!(res4.new_wot_handshakes, 1);
}

#[tokio::test]
async fn wave2_post_cooldown_skips_inbox_poll_without_blocking_outbox() {
    let dir_guard = TempDirGuard(temp_test_dir("wave2_post_cooldown_outbox"));
    let password = "TestPassword123!";
    let bob_state = create_test_state(setup_test_app(
        &dir_guard.0.join("bob"),
        "Bob",
        BOB_PHRASE,
        password,
    ));
    let alice_state = create_test_state(setup_test_app(
        &dir_guard.0.join("alice"),
        "Alice",
        ALICE_PHRASE,
        password,
    ));
    let alice_did = wallet_user_id(&alice_state);
    let bob_did = wallet_user_id(&bob_state);
    let drop_pk = crate::test_support::test_ed25519_pub_hex(0x43);

    let srv = MockSyncServer::start("d".to_string(), DROP_PUB_A.to_string()).await;
    let (alice_url, alice_drop) = setup_test_sync(&srv, DROP_PUB_A, password, &alice_state).await;
    save_test_contact(&alice_state, &bob_did, "Bob", Some(2), vec![], password);
    upload_own_post_acl_for_test(&alice_state, password).await;

    let own_server = MockSyncServer::start("own".to_string(), drop_pk.clone()).await;
    let (_own_url, _) = setup_test_sync(&own_server, &drop_pk, password, &bob_state).await;
    let (bob_sk, alice_vk) = {
        let sb = bob_state.service.lock().unwrap();
        let sa = alice_state.service.lock().unwrap();
        (
            sb.with_wallet_and_identity(|_, id| id.signing_key.clone())
                .unwrap(),
            sa.with_wallet_and_identity(|_, id| id.signing_key.verifying_key())
                .unwrap(),
        )
    };
    let alice_desc = make_sync_desc(&alice_url, &srv, DROP_PUB_A, &alice_drop.access_pubkey);
    save_test_contact(
        &bob_state,
        &alice_did,
        "Alice",
        Some(2),
        vec![alice_desc],
        password,
    );

    let init = sync_post_channels_impl(None, None, None, Some(password.to_string()), &bob_state)
        .await
        .unwrap();
    assert!(init.errors.is_empty());

    {
        let mut ps = super::load_post_state(&bob_state, Some(password)).unwrap();
        let env = humoco_market::PostEnvelope::new_signed(
            &bob_sk,
            &bob_did,
            &alice_vk,
            "outbox-during-cooldown",
            crate::sync_client::current_unix_timestamp(),
            Vec::new(),
            None,
            vec![1, 2, 3],
        )
        .unwrap();
        let out_box = humoco_market::seal_post_box(&bob_sk, &alice_vk, &env).unwrap();
        ps.outbox_entries.push(crate::state::PostOutboxEntry {
            recipient_did: alice_did,
            msg_id: "outbox-during-cooldown".to_string(),
            tag16_hex: hex::encode(out_box.tag16),
            bundle_id: None,
            created_at: crate::sync_client::current_unix_timestamp(),
            message_class: crate::state::OutboxMessageClass::ValueTransfer,
            entry: out_box,
            deposited_server_count: 0,
            target_open_token_b64: None,
            target_syncs: Vec::new(),
            last_attempt_at: None,
            voucher_deadline_at: None,
            manual_received_confirmed_at: None,
            reminded_7d_at: None,
            reminded_335d_at: None,
        });
        super::save_post_state(&bob_state, &ps, Some(password)).unwrap();
    }

    let inbox_before = *own_server.post_inbox_count.lock().unwrap();
    let res = sync_post_channels_with_options_impl(
        None,
        None,
        None,
        true,
        Some(password.to_string()),
        &bob_state,
    )
    .await
    .unwrap();
    assert_eq!(res.polled_syncs, 0);
    assert_eq!(*own_server.post_inbox_count.lock().unwrap(), inbox_before);
    assert_eq!(res.uploaded_to, 1);
    assert_eq!(
        srv.post_boxes
            .lock()
            .unwrap()
            .values()
            .map(|v| v.len())
            .sum::<usize>(),
        1
    );
}

#[test]
fn wave4_counterparty_resolver_cache_and_dynamic_inbox_enrichment() {
    let dir_guard = TempDirGuard(temp_test_dir("wave4_post_resolver"));
    let password = "TestPassword123!";
    let alice_state = create_test_state(setup_test_app(
        &dir_guard.0.join("alice"),
        "Alice",
        ALICE_PHRASE,
        password,
    ));
    let bob_state = create_test_state(setup_test_app(
        &dir_guard.0.join("bob"),
        "Bob",
        BOB_PHRASE,
        password,
    ));
    let (bob_did, bob_sk) = bob_state
        .service
        .lock()
        .unwrap()
        .with_wallet_and_identity(|_, id| (id.user_id.clone(), id.signing_key.clone()))
        .unwrap();

    let now = crate::sync_client::current_unix_timestamp();
    let bob_card = humoco_market::sign_sd_card(
        humoco_market::CardPayloadInput {
            did: bob_did.clone(),
            v: 1,
            valid_until: now + 86_400,
            max_hops: 2,
            ad_count: 0,
            allow_inquiries: true,
            drops: vec![],
        },
        vec![(
            humoco_market::CardItem::Name {
                first_name: Some("CardBob".to_string()),
                last_name: Some("Cache".to_string()),
            },
            2,
        )],
        &bob_sk,
    )
    .unwrap();
    let mut store = humoco_market::CardStore::default();
    store.cards.insert(
        bob_did.clone(),
        humoco_market::StoredCard {
            card_wire: humoco_market::render_wire(&bob_card, 1, humoco_market::WireFilter::Full)
                .unwrap(),
            card: bob_card,
            hops: 1,
            received_at: now,
        },
    );

    {
        let mut s = alice_state.service.lock().unwrap();
        alice_state
            .save_card_store(&mut s, &store, Some(password))
            .unwrap();
        let mut ps = super::load_post_state_with_service(&mut s, Some(password)).unwrap();
        ps.pending_sign_requests
            .push(crate::models::FrontendPendingSignRequest {
                msg_id: "sr-1".to_string(),
                sender_did: bob_did.clone(),
                sender_name: None,
                created_at: now,
                reply_syncs: vec![],
                container_bytes: vec![],
                voucher_id: None,
            });
        ps.pending_wot_handshakes
            .push(crate::models::FrontendPendingWotHandshake {
                msg_id: "wh-1".to_string(),
                sender_did: bob_did.clone(),
                sender_name: Some("Stale".to_string()),
                proposed_level: 2,
                reply_requested: false,
                created_at: now,
            });
        super::save_post_state_with_service(&alice_state, &mut s, &ps, Some(password)).unwrap();
    }

    let summary =
        super::inbox_poller::get_post_inbox_summary_impl(Some(password.to_string()), &alice_state)
            .unwrap();
    assert_eq!(
        summary.pending_sign_requests[0].sender_name.as_deref(),
        Some("CardBob Cache")
    );
    assert_eq!(
        summary.pending_wot_handshakes[0].sender_name.as_deref(),
        Some("CardBob Cache")
    );

    // Verify timeout == 0 (!can_decrypt_disk) CounterpartyInfoResolver falls back to cached card_store
    let token = {
        let mut s = alice_state.service.lock().unwrap();
        s.lock_session();
        alice_state.session_token_for_service(&s).unwrap()
    };
    let resolver =
        super::CounterpartyInfoResolver::load_for_session_read_only(&alice_state, &token, None)
            .unwrap();
    let (name, _, is_contact) = resolver.resolve(&bob_did);
    assert_eq!(name.as_deref(), Some("CardBob Cache"));
    assert!(!is_contact);
}

#[tokio::test]
async fn wave5_outbox_shared_own_and_reserve3_preserves_own_mirror_and_order() {
    let dir_guard = TempDirGuard(temp_test_dir("wave5_outbox_shared_s3"));
    let password = "TestPassword123!";
    let alice_state = create_test_state(setup_test_app(
        &dir_guard.0.join("alice"),
        "Alice",
        ALICE_PHRASE,
        password,
    ));
    let bob_state = create_test_state(setup_test_app(
        &dir_guard.0.join("bob"),
        "Bob",
        BOB_PHRASE,
        password,
    ));
    let alice_did = wallet_user_id(&alice_state);
    let bob_did = wallet_user_id(&bob_state);

    let pk1 = crate::test_support::test_ed25519_pub_hex(0x71);
    let pk2 = crate::test_support::test_ed25519_pub_hex(0x72);
    let pk3 = crate::test_support::test_ed25519_pub_hex(0x73);
    let s1 = MockSyncServer::start("s1".to_string(), pk1.clone()).await;
    let s2 = MockSyncServer::start("s2".to_string(), pk2.clone()).await;
    let s3 = MockSyncServer::start("s3".to_string(), pk3.clone()).await;

    let (alice_sk, alice_vk, bob_sk, bob_vk) = {
        let sa = alice_state.service.lock().unwrap();
        let sb = bob_state.service.lock().unwrap();
        (
            sa.with_wallet_and_identity(|_, id| id.signing_key.clone())
                .unwrap(),
            sa.with_wallet_and_identity(|_, id| id.signing_key.verifying_key())
                .unwrap(),
            sb.with_wallet_and_identity(|_, id| id.signing_key.clone())
                .unwrap(),
            sb.with_wallet_and_identity(|_, id| id.signing_key.verifying_key())
                .unwrap(),
        )
    };
    let alice_s3 = humoco_market::derive_member_stealth_pubkey(&alice_sk, &pk3).unwrap();
    s3.members.lock().unwrap().push(alice_s3);

    let mk = |srv: &MockSyncServer, dir: &str, pk: &str, slot: &str, status: &str| {
        FrontendSyncDescriptor {
            write_url: format!("{}/sync.php", srv.base_url),
            read_url: format!("{}/{}", srv.base_url, dir),
            slot_id: (!slot.is_empty()).then(|| slot.to_string()),
            drop_pub: pk.to_string(),
            status: status.to_string(),
            ..Default::default()
        }
    };
    // Alice's own sync is S3 (which is ALSO Bob's #3 reserve!). Bob has S1 (active), S2 (active), S3 (active).
    let bob_syncs: Vec<_> = [(&s1, "s1", &pk1), (&s2, "s2", &pk2), (&s3, "s3", &pk3)]
        .into_iter()
        .map(|(srv, dir, pk)| {
            let bob_stealth = humoco_market::derive_member_stealth_pubkey(&bob_sk, pk).unwrap();
            srv.members.lock().unwrap().push(bob_stealth.clone());
            let th = hex::encode(humoco_market::hash_post_ticket_16(
                &humoco_market::derive_personal_post_ticket(&bob_sk, &alice_vk, &[0x21u8; 16])
                    .unwrap(),
            ));
            srv.post_acls.lock().unwrap().insert(
                bob_stealth.clone(),
                crate::test_support::MockPostAcl {
                    salt_b64: {
                        use base64::Engine;
                        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode([0x21u8; 16])
                    },
                    ticket_hashes: vec![th],
                    open_token_hashes: vec![],
                },
            );
            mk(srv, dir, pk, &bob_stealth, "active")
        })
        .collect();
    {
        let mut s = alice_state.service.lock().unwrap();
        alice_state
            .mutate_security_policy(&mut s, Some(password), |p| {
                p.market_selected_syncs = vec![mk(&s3, "s3", &pk3, "", "active")];
            })
            .unwrap();
    }
    save_test_contact(&alice_state, &bob_did, "Bob", Some(2), bob_syncs, password);

    let out_box = humoco_market::seal_post_box(
        &alice_sk,
        &bob_vk,
        &humoco_market::PostEnvelope::new_signed(
            &alice_sk,
            &alice_did,
            &bob_vk,
            "msg-bob-shared-s3",
            crate::sync_client::current_unix_timestamp(),
            Vec::new(),
            None,
            vec![9, 8, 7],
        )
        .unwrap(),
    )
    .unwrap();
    {
        let mut ps = super::load_post_state(&alice_state, Some(password)).unwrap();
        ps.outbox_entries.push(crate::state::PostOutboxEntry {
            recipient_did: bob_did.clone(),
            msg_id: "msg-bob-shared-s3".to_string(),
            tag16_hex: hex::encode(out_box.tag16),
            bundle_id: None,
            created_at: crate::sync_client::current_unix_timestamp(),
            message_class: crate::state::OutboxMessageClass::ValueTransfer,
            entry: out_box,
            deposited_server_count: 0,
            target_open_token_b64: None,
            target_syncs: Vec::new(),
            last_attempt_at: None,
            voucher_deadline_at: None,
            manual_received_confirmed_at: None,
            reminded_7d_at: None,
            reminded_335d_at: None,
        });
        super::save_post_state(&alice_state, &ps, Some(password)).unwrap();
    }

    let res = sync_post_channels_impl(None, None, None, Some(password.to_string()), &alice_state)
        .await
        .unwrap();
    assert!(res.errors.is_empty(), "errors: {:?}", res.errors);
    assert_eq!(
        s1.post_boxes
            .lock()
            .unwrap()
            .values()
            .map(|v| v.len())
            .sum::<usize>(),
        1,
        "Bob #1 (S1) must receive deposit"
    );
    assert_eq!(
        s2.post_boxes
            .lock()
            .unwrap()
            .values()
            .map(|v| v.len())
            .sum::<usize>(),
        1,
        "Bob #2 (S2) must NOT be skipped due to shared S3 ordering"
    );
    assert_eq!(
        s3.post_boxes
            .lock()
            .unwrap()
            .values()
            .map(|v| v.len())
            .sum::<usize>(),
        0,
        "Reserve #3 (also Alice's own sync) receives no phantom deposit when #1 and #2 succeed"
    );
}

#[tokio::test]
async fn wave5_outbox_shared_own_sync_does_not_credit_unrelated_recipient() {
    let dir_guard = TempDirGuard(temp_test_dir("wave5_outbox_unrelated_recip"));
    let password = "TestPassword123!";
    let alice_state = create_test_state(setup_test_app(
        &dir_guard.0.join("alice"),
        "Alice",
        ALICE_PHRASE,
        password,
    ));
    let bob_state = create_test_state(setup_test_app(
        &dir_guard.0.join("bob"),
        "Bob",
        BOB_PHRASE,
        password,
    ));
    let charlie_state = create_test_state(setup_test_app(
        &dir_guard.0.join("charlie"),
        "Charlie",
        crate::test_support::CHARLIE_PHRASE,
        password,
    ));
    let alice_did = wallet_user_id(&alice_state);
    let bob_did = wallet_user_id(&bob_state);
    let charlie_did = wallet_user_id(&charlie_state);

    let pk1 = crate::test_support::test_ed25519_pub_hex(0x81);
    let pk2 = crate::test_support::test_ed25519_pub_hex(0x82);
    let pk3 = crate::test_support::test_ed25519_pub_hex(0x83);
    let s1 = MockSyncServer::start("s1".to_string(), pk1.clone()).await;
    let s2 = MockSyncServer::start("s2".to_string(), pk2.clone()).await;
    let s3 = MockSyncServer::start("s3".to_string(), pk3.clone()).await;

    let (alice_sk, alice_vk, bob_sk, bob_vk, charlie_sk, charlie_vk) = {
        let sa = alice_state.service.lock().unwrap();
        let sb = bob_state.service.lock().unwrap();
        let sc = charlie_state.service.lock().unwrap();
        (
            sa.with_wallet_and_identity(|_, id| id.signing_key.clone())
                .unwrap(),
            sa.with_wallet_and_identity(|_, id| id.signing_key.verifying_key())
                .unwrap(),
            sb.with_wallet_and_identity(|_, id| id.signing_key.clone())
                .unwrap(),
            sb.with_wallet_and_identity(|_, id| id.signing_key.verifying_key())
                .unwrap(),
            sc.with_wallet_and_identity(|_, id| id.signing_key.clone())
                .unwrap(),
            sc.with_wallet_and_identity(|_, id| id.signing_key.verifying_key())
                .unwrap(),
        )
    };
    let mk = |srv: &MockSyncServer, dir: &str, pk: &str, slot: &str| FrontendSyncDescriptor {
        write_url: format!("{}/sync.php", srv.base_url),
        read_url: format!("{}/{}", srv.base_url, dir),
        slot_id: (!slot.is_empty()).then(|| slot.to_string()),
        drop_pub: pk.to_string(),
        status: "active".to_string(),
        ..Default::default()
    };
    let setup_rcpt_sync =
        |srv: &MockSyncServer, dir: &str, pk: &str, r_sk: &ed25519_dalek::SigningKey| {
            let stealth = humoco_market::derive_member_stealth_pubkey(r_sk, pk).unwrap();
            srv.members.lock().unwrap().push(stealth.clone());
            let th = hex::encode(humoco_market::hash_post_ticket_16(
                &humoco_market::derive_personal_post_ticket(r_sk, &alice_vk, &[0x31u8; 16])
                    .unwrap(),
            ));
            srv.post_acls.lock().unwrap().insert(
                stealth.clone(),
                crate::test_support::MockPostAcl {
                    salt_b64: {
                        use base64::Engine;
                        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode([0x31u8; 16])
                    },
                    ticket_hashes: vec![th],
                    open_token_hashes: vec![],
                },
            );
            mk(srv, dir, pk, &stealth)
        };
    // Alice shares S1 & S2 (same as Bob's 2 syncs); Charlie only uses S3.
    {
        for (srv, pk) in [(&s1, &pk1), (&s2, &pk2)] {
            let a_stealth = humoco_market::derive_member_stealth_pubkey(&alice_sk, pk).unwrap();
            srv.members.lock().unwrap().push(a_stealth);
        }
        let mut s = alice_state.service.lock().unwrap();
        alice_state
            .mutate_security_policy(&mut s, Some(password), |p| {
                p.market_selected_syncs = vec![mk(&s1, "s1", &pk1, ""), mk(&s2, "s2", &pk2, "")];
            })
            .unwrap();
    }
    let bob_syncs = vec![
        setup_rcpt_sync(&s1, "s1", &pk1, &bob_sk),
        setup_rcpt_sync(&s2, "s2", &pk2, &bob_sk),
    ];
    let charlie_syncs = vec![setup_rcpt_sync(&s3, "s3", &pk3, &charlie_sk)];
    save_test_contact(&alice_state, &bob_did, "Bob", Some(2), bob_syncs, password);
    save_test_contact(
        &alice_state,
        &charlie_did,
        "Charlie",
        Some(2),
        charlie_syncs,
        password,
    );

    let now_ts = crate::sync_client::current_unix_timestamp();
    let bob_box = humoco_market::seal_post_box(
        &alice_sk,
        &bob_vk,
        &humoco_market::PostEnvelope::new_signed(
            &alice_sk,
            &alice_did,
            &bob_vk,
            "msg-to-bob",
            now_ts,
            Vec::new(),
            None,
            vec![1, 2, 3],
        )
        .unwrap(),
    )
    .unwrap();
    let charlie_box = humoco_market::seal_post_box(
        &alice_sk,
        &charlie_vk,
        &humoco_market::PostEnvelope::new_signed(
            &alice_sk,
            &alice_did,
            &charlie_vk,
            "msg-to-charlie",
            now_ts,
            Vec::new(),
            None,
            vec![4, 5, 6],
        )
        .unwrap(),
    )
    .unwrap();
    {
        let mut ps = super::load_post_state(&alice_state, Some(password)).unwrap();
        for (recipient_did, msg_id, entry) in [
            (&bob_did, "msg-to-bob", bob_box),
            (&charlie_did, "msg-to-charlie", charlie_box),
        ] {
            ps.outbox_entries.push(crate::state::PostOutboxEntry {
                recipient_did: recipient_did.clone(),
                msg_id: msg_id.to_string(),
                tag16_hex: hex::encode(entry.tag16),
                bundle_id: None,
                created_at: now_ts,
                message_class: crate::state::OutboxMessageClass::ValueTransfer,
                entry,
                deposited_server_count: 0,
                target_open_token_b64: None,
                target_syncs: Vec::new(),
                last_attempt_at: None,
                voucher_deadline_at: None,
                manual_received_confirmed_at: None,
                reminded_7d_at: None,
                reminded_335d_at: None,
            });
        }
        super::save_post_state(&alice_state, &ps, Some(password)).unwrap();
    }

    let res = sync_post_channels_impl(None, None, None, Some(password.to_string()), &alice_state)
        .await
        .unwrap();
    assert!(res.errors.is_empty(), "errors: {:?}", res.errors);
    assert_eq!(
        s3.post_boxes
            .lock()
            .unwrap()
            .values()
            .map(|v| v.len())
            .sum::<usize>(),
        1,
        "Charlie's S3 mirror must receive Charlie's deposit (Bob's S1/S2 must not satisfy Charlie's target cap)"
    );
}

#[tokio::test]
async fn wave5_handle_post_receipt_bundle_id_fallback_and_sender_guard() {
    let dir_guard = TempDirGuard(temp_test_dir("wave5_receipt_fallback"));
    let password = "TestPassword123!";
    let alice_state = create_test_state(setup_test_app(
        &dir_guard.0.join("alice"),
        "Alice",
        ALICE_PHRASE,
        password,
    ));
    let bob_state = create_test_state(setup_test_app(
        &dir_guard.0.join("bob"),
        "Bob",
        BOB_PHRASE,
        password,
    ));
    let charlie_state = create_test_state(setup_test_app(
        &dir_guard.0.join("charlie"),
        "Charlie",
        crate::test_support::CHARLIE_PHRASE,
        password,
    ));
    let alice_did = wallet_user_id(&alice_state);
    let bob_did = wallet_user_id(&bob_state);
    let charlie_did = wallet_user_id(&charlie_state);
    let now_secs = crate::sync_client::current_unix_timestamp();

    {
        let mut s = alice_state.service.lock().unwrap();
        alice_state
            .save_history(
                &mut s,
                vec![crate::models::TransactionRecord {
                    id: "tx-pruned-1".to_string(),
                    direction: "sent".to_string(),
                    sender_id: alice_did.clone(),
                    recipient_id: bob_did.clone(),
                    timestamp: "2026-11-25T10:00:00Z".to_string(),
                    summable_amounts: Default::default(),
                    countable_items: Default::default(),
                    bundle_id: "bundle-pruned-1".to_string(),
                    involved_vouchers: vec![],
                    bundle_data: vec![],
                    involved_sources_details: None,
                    notes: None,
                    sender_profile_name: None,
                    acknowledged_at: None,
                    manual_received_confirmed_at: None,
                }],
                Some(password),
            )
            .unwrap();
    }

    let receipt = humoco_market::PostDeliveryReceipt {
        acknowledged_msg_id: "msg-pruned-1".to_string(),
        acknowledged_tag16_hex: "aa".repeat(16),
        bundle_id: Some("bundle-pruned-1".to_string()),
        received_at: now_secs,
    };
    let receipt_bytes = serde_json::to_vec(&receipt).unwrap();

    let (token, alice_identity, alice_ed_sk) = {
        let s = alice_state.service.lock().unwrap();
        let (id, sk) = s
            .with_wallet_and_identity(|_, id| (id.clone(), id.signing_key.clone()))
            .unwrap();
        (alice_state.session_token_for_service(&s).unwrap(), id, sk)
    };

    // 1. Forged receipt from Charlie (NOT recipient_id) MUST NOT acknowledge Bob's bundle
    let mut ps_forged = super::load_post_state(&alice_state, Some(password)).unwrap();
    let mut stats_forged = super::handlers::PostDispatchStats::default();
    let ctx_forged = super::handlers::PostEnvelopeContext {
        state: &alice_state,
        session: &token,
        app: None,
        extra_standards: None,
        password: Some(password),
        my_identity: &alice_identity,
        my_ed_sk: &alice_ed_sk,
        own_reply_syncs: &[],
        sender_did: &charlie_did,
        envelope: &humoco_market::PostEnvelope {
            msg_id: "rcpt-forged".to_string(),
            sender_did: charlie_did.clone(),
            recipient_did: alice_identity.user_id.clone(),
            created_at: now_secs,
            reply_drops: vec![],
            reply_open_token_b64: None,
            container_bytes: receipt_bytes.clone(),
            sender_sig_b64: String::new(),
        },
        tag16: &[0xaa; 16],
        decrypted_bytes: &receipt_bytes,
        now_secs,
    };
    assert!(super::handlers::handle_post_receipt(
        &ctx_forged,
        &mut ps_forged,
        &mut stats_forged
    ));
    assert_eq!(stats_forged.imported_receipts, 0);

    // 2. Genuine receipt from Bob falls back to receipt.bundle_id even with empty outbox and persists to disk
    let mut ps_ok = super::load_post_state(&alice_state, Some(password)).unwrap();
    let mut stats_ok = super::handlers::PostDispatchStats::default();
    let ctx_ok = super::handlers::PostEnvelopeContext {
        state: &alice_state,
        session: &token,
        app: None,
        extra_standards: None,
        password: Some(password),
        my_identity: &alice_identity,
        my_ed_sk: &alice_ed_sk,
        own_reply_syncs: &[],
        sender_did: &bob_did,
        envelope: &humoco_market::PostEnvelope {
            msg_id: "rcpt-ok".to_string(),
            sender_did: bob_did.clone(),
            recipient_did: alice_identity.user_id.clone(),
            created_at: now_secs,
            reply_drops: vec![],
            reply_open_token_b64: None,
            container_bytes: receipt_bytes.clone(),
            sender_sig_b64: String::new(),
        },
        tag16: &[0xaa; 16],
        decrypted_bytes: &receipt_bytes,
        now_secs,
    };
    assert!(super::handlers::handle_post_receipt(
        &ctx_ok,
        &mut ps_ok,
        &mut stats_ok
    ));
    assert_eq!(stats_ok.imported_receipts, 1);
    let reloaded = {
        let mut s = alice_state.service.lock().unwrap();
        alice_state
            .load_history_from_disk(&mut s, Some(password))
            .unwrap()
    };
    assert_eq!(reloaded[0].acknowledged_at, Some(now_secs));
}

#[tokio::test]
async fn wave5_handle_post_receipt_ignores_duplicate_already_acknowledged() {
    let dir_guard = TempDirGuard(temp_test_dir("wave5_receipt_dup_ack"));
    let password = "TestPassword123!";
    let alice_state = create_test_state(setup_test_app(
        &dir_guard.0.join("alice"),
        "Alice",
        ALICE_PHRASE,
        password,
    ));
    let bob_state = create_test_state(setup_test_app(
        &dir_guard.0.join("bob"),
        "Bob",
        BOB_PHRASE,
        password,
    ));
    let alice_did = wallet_user_id(&alice_state);
    let bob_did = wallet_user_id(&bob_state);
    let now_secs = crate::sync_client::current_unix_timestamp();
    let earlier_secs = now_secs.saturating_sub(1000);

    {
        let mut s = alice_state.service.lock().unwrap();
        alice_state
            .save_history(
                &mut s,
                vec![crate::models::TransactionRecord {
                    id: "tx-ack-1".to_string(),
                    direction: "sent".to_string(),
                    sender_id: alice_did,
                    recipient_id: bob_did.clone(),
                    timestamp: "2026-11-25T10:00:00Z".to_string(),
                    summable_amounts: Default::default(),
                    countable_items: Default::default(),
                    bundle_id: "bundle-ack-1".to_string(),
                    involved_vouchers: vec![],
                    bundle_data: vec![],
                    involved_sources_details: None,
                    notes: None,
                    sender_profile_name: None,
                    acknowledged_at: Some(now_secs),
                    manual_received_confirmed_at: None,
                }],
                Some(password),
            )
            .unwrap();
    }
    let receipt_bytes = serde_json::to_vec(&humoco_market::PostDeliveryReceipt {
        acknowledged_msg_id: "msg-ack-1".to_string(),
        acknowledged_tag16_hex: "ac".repeat(16),
        bundle_id: Some("bundle-ack-1".to_string()),
        received_at: earlier_secs,
    })
    .unwrap();
    let (token, alice_identity, alice_ed_sk) = {
        let s = alice_state.service.lock().unwrap();
        let (id, sk) = s
            .with_wallet_and_identity(|_, id| (id.clone(), id.signing_key.clone()))
            .unwrap();
        (alice_state.session_token_for_service(&s).unwrap(), id, sk)
    };
    let mut ps = super::load_post_state(&alice_state, Some(password)).unwrap();
    let mut stats = super::handlers::PostDispatchStats::default();
    let ctx = super::handlers::PostEnvelopeContext {
        state: &alice_state,
        session: &token,
        app: None,
        extra_standards: None,
        password: Some(password),
        my_identity: &alice_identity,
        my_ed_sk: &alice_ed_sk,
        own_reply_syncs: &[],
        sender_did: &bob_did,
        envelope: &humoco_market::PostEnvelope {
            msg_id: "rcpt-dup-earlier".to_string(),
            sender_did: bob_did.clone(),
            recipient_did: alice_identity.user_id.clone(),
            created_at: earlier_secs,
            reply_drops: vec![],
            reply_open_token_b64: None,
            container_bytes: receipt_bytes.clone(),
            sender_sig_b64: String::new(),
        },
        tag16: &[0xac; 16],
        decrypted_bytes: &receipt_bytes,
        now_secs,
    };
    assert!(super::handlers::handle_post_receipt(
        &ctx, &mut ps, &mut stats
    ));
    assert_eq!(stats.imported_receipts, 0);
    let reloaded = {
        let mut s = alice_state.service.lock().unwrap();
        alice_state
            .load_history_from_disk(&mut s, Some(password))
            .unwrap()
    };
    assert_eq!(reloaded[0].acknowledged_at, Some(now_secs));
}

#[tokio::test]
async fn wave5_inbox_retry_later_does_not_commit_index_or_slot_etags() {
    let dir_guard = TempDirGuard(temp_test_dir("wave5_inbox_retry_later"));
    let password = "TestPassword123!";
    let bob_state = create_test_state(setup_test_app(
        &dir_guard.0.join("bob"),
        "Bob",
        BOB_PHRASE,
        password,
    ));
    let charlie_state = create_test_state(setup_test_app(
        &dir_guard.0.join("charlie"),
        "Charlie",
        crate::test_support::CHARLIE_PHRASE,
        password,
    ));
    let bob_did = wallet_user_id(&bob_state);
    let charlie_did = wallet_user_id(&charlie_state);
    let srv = MockSyncServer::start("d".to_string(), ADMIN_A.to_string()).await;
    let (write_url, bob_drop) = setup_test_sync(&srv, DROP_PUB_A, password, &bob_state).await;
    save_test_contact(&bob_state, &charlie_did, "Charlie", None, vec![], password);
    upload_own_post_acl_for_test(&bob_state, password).await;
    let hs = build_charlie_handshake_box(
        &charlie_state,
        &charlie_did,
        &bob_state,
        &bob_did,
        "hs-retry-1",
    );
    srv.post_boxes
        .lock()
        .unwrap()
        .entry(bob_drop.access_pubkey)
        .or_default()
        .push(hs);

    // Fill pending_wot_handshakes to limit (50) so handle_trust_assertion returns RetryLater
    {
        let mut s = bob_state.service.lock().unwrap();
        let mut ps = super::load_post_state_with_service(&mut s, Some(password)).unwrap();
        for i in 0..50 {
            ps.pending_wot_handshakes
                .push(crate::models::FrontendPendingWotHandshake {
                    msg_id: format!("dummy-{}", i),
                    sender_did: bob_did.clone(),
                    sender_name: None,
                    proposed_level: 1,
                    reply_requested: false,
                    created_at: 1_700_000_000,
                });
        }
        super::save_post_state_with_service(&bob_state, &mut s, &ps, Some(password)).unwrap();
    }

    let r1 = super::sync_post_channels_with_options_impl(
        None,
        Some(true),
        None,
        false,
        Some(password.to_string()),
        &bob_state,
    )
    .await
    .unwrap();
    assert_eq!(r1.new_wot_handshakes, 0);
    assert_eq!(
        *srv.post_ack_count.lock().unwrap(),
        0,
        "RetryLater must NOT acknowledge entry on server"
    );
    let pc_after = {
        let mut s = bob_state.service.lock().unwrap();
        super::load_post_poll_cache_with_service(&mut s, Some(password)).unwrap()
    };
    assert!(
        !pc_after.inbox_etags_by_write_url.contains_key(&write_url),
        "RetryLater must not commit inbox ETag"
    );
}

#[test]
fn get_post_inbox_summary_excludes_undeposited_offline_outbox_entries() {
    let dir_guard = crate::services::fs_helpers::TempDirGuard(crate::test_support::temp_test_dir(
        "post_inbox_summary_deposited_filter",
    ));
    let password = "TestPassword123!";
    let svc = crate::test_support::setup_test_app(
        &dir_guard.0.join("wallet"),
        "Alice",
        crate::test_support::ALICE_PHRASE,
        password,
    );
    let bob_svc = crate::test_support::setup_test_app(
        &dir_guard.0.join("bob"),
        "Bob",
        crate::test_support::BOB_PHRASE,
        password,
    );
    let bob_did = bob_svc
        .with_wallet(|w| w.get_user_id().to_string())
        .unwrap();

    let state = crate::test_support::create_test_state(svc);
    let mut ps = super::StoredPostState::default();
    ps.outbox_entries.push(crate::state::PostOutboxEntry {
        msg_id: "offline-only-1".to_string(),
        recipient_did: bob_did.clone(),
        tag16_hex: "01010101010101010101010101010101".to_string(),
        bundle_id: Some("bundle-offline".to_string()),
        message_class: crate::state::OutboxMessageClass::ValueTransfer,
        entry: humoco_market::PostBoxEntry {
            ephemeral_pk: [7u8; 32],
            msg_nonce: [1u8; 24],
            tag16: [1u8; 16],
            ciphertext: vec![1, 2, 3],
        },
        created_at: 1_760_000_000,
        deposited_server_count: 0,
        target_open_token_b64: None,
        target_syncs: Vec::new(),
        last_attempt_at: None,
        voucher_deadline_at: None,
        manual_received_confirmed_at: None,
        reminded_7d_at: None,
        reminded_335d_at: None,
    });
    ps.outbox_entries.push(crate::state::PostOutboxEntry {
        msg_id: "deposited-1".to_string(),
        recipient_did: bob_did,
        tag16_hex: "02020202020202020202020202020202".to_string(),
        bundle_id: Some("bundle-deposited".to_string()),
        message_class: crate::state::OutboxMessageClass::ValueTransfer,
        entry: humoco_market::PostBoxEntry {
            ephemeral_pk: [8u8; 32],
            msg_nonce: [2u8; 24],
            tag16: [2u8; 16],
            ciphertext: vec![4, 5, 6],
        },
        created_at: 1_760_000_001,
        deposited_server_count: 1,
        target_open_token_b64: None,
        target_syncs: Vec::new(),
        last_attempt_at: None,
        voucher_deadline_at: None,
        manual_received_confirmed_at: None,
        reminded_7d_at: None,
        reminded_335d_at: None,
    });
    super::save_post_state(&state, &ps, Some(password)).unwrap();

    let summary = super::get_post_inbox_summary_impl(Some(password.to_string()), &state).unwrap();
    assert_eq!(
        summary.unacknowledged_payments,
        vec!["bundle-deposited".to_string()],
        "Only outbox entries uploaded to at least one sync server may appear as waiting in sync service"
    );
}

#[test]
fn enqueue_post_envelope_oversized_maps_to_post_payload_too_large_code() {
    let sk = ed25519_dalek::SigningKey::from_bytes(&[9u8; 32]);
    let pk = sk.verifying_key();
    let did = human_money_core::services::crypto::create_user_id(&pk).unwrap();
    let mut post_state = StoredPostState::default();

    let err = enqueue_post_envelope(
        &mut post_state,
        &did,
        &sk,
        &did,
        &pk,
        "oversized-post".to_string(),
        Some("bundle-1".to_string()),
        crate::state::OutboxMessageClass::ValueTransfer,
        &[],
        vec![7u8; humoco_market::POST_BOX_MAX_TIER_BYTES + 1],
        1_700_000_000,
    )
    .expect_err("Envelope above POST_BOX_MAX_TIER_BYTES must fail");

    assert_eq!(err.code, "error.post.payloadTooLarge");
    assert_eq!(
        crate::services::post_service::format_post_deposit_error(err),
        "error.post.payloadTooLarge"
    );
}

#[tokio::test]
async fn sync_post_channels_no_sync_targets_keeps_poll_cache_last_poll_at_none() {
    let dir_guard = crate::services::fs_helpers::TempDirGuard(crate::test_support::temp_test_dir(
        "post_no_sync_poll_cache_none",
    ));
    let password = "TestPassword123!";
    let bob_state = crate::test_support::create_test_state(crate::test_support::setup_test_app(
        &dir_guard.0.join("bob"),
        "Bob",
        crate::test_support::BOB_PHRASE,
        password,
    ));

    let res = sync_post_channels_impl(None, None, None, Some(password.to_string()), &bob_state)
        .await
        .expect("sync_post_channels_impl with no syncs should succeed cleanly");
    assert_eq!(res.polled_syncs, 0);
    assert_eq!(res.uploaded_to, 0);

    let mut s = bob_state.service.lock().unwrap();
    let poll_cache = super::load_post_poll_cache_with_service(&mut s, Some(password)).unwrap();
    assert_eq!(poll_cache.last_poll_at, None);

    let notices: crate::models::StoredAppNotices = crate::state::load_store_or_default(
        &mut s,
        crate::state::STORE_APP_NOTICES,
        Some(password),
    )
    .unwrap();
    assert_eq!(notices.last_sync_at, None);
}

#[test]
fn plan06_seed_recovery_initializes_epoch_one_vs_fresh_epoch_zero() {
    let dir_guard = TempDirGuard(temp_test_dir("plan06_epoch_origin"));
    let pw = "MasterPass123!";

    let mut fresh =
        human_money_core::app_service::AppService::new(&dir_guard.0.join("fresh")).unwrap();
    fresh
        .create_profile(
            "Bob Fresh",
            BOB_PHRASE,
            None,
            pw,
            human_money_core::MnemonicLanguage::English,
            "dev-fresh".into(),
            true,
            human_money_core::ProfileCreationOrigin::Fresh,
        )
        .unwrap();
    assert_eq!(fresh.get_current_seal().unwrap().unwrap().payload.epoch, 0);

    let mut recovered =
        human_money_core::app_service::AppService::new(&dir_guard.0.join("rec")).unwrap();
    recovered
        .create_profile(
            "Bob Rec",
            BOB_PHRASE,
            None,
            pw,
            human_money_core::MnemonicLanguage::English,
            "dev-rec".into(),
            true,
            human_money_core::ProfileCreationOrigin::SeedOnlyRecovery,
        )
        .unwrap();
    assert_eq!(
        recovered.get_current_seal().unwrap().unwrap().payload.epoch,
        1
    );
}

#[tokio::test]
async fn sync_post_channels_unreachable_target_does_not_advance_last_poll_or_notices_last_sync_at()
{
    let dir_guard = crate::services::fs_helpers::TempDirGuard(crate::test_support::temp_test_dir(
        "post_unreachable_target_no_ts",
    ));
    let password = "TestPassword123!";
    let bob_state = crate::test_support::create_test_state(crate::test_support::setup_test_app(
        &dir_guard.0.join("bob"),
        "Bob",
        crate::test_support::BOB_PHRASE,
        password,
    ));

    let closed_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let closed_port = closed_listener.local_addr().unwrap().port();
    drop(closed_listener);

    {
        let mut s = bob_state.service.lock().unwrap();
        bob_state
            .mutate_security_policy(&mut s, Some(password), |policy| {
                policy.public_syncs.push(crate::settings::StoredPublicSync {
                    write_url: format!("http://127.0.0.1:{closed_port}/sync.php"),
                    read_url: format!("http://127.0.0.1:{closed_port}/data"),
                    drop_pub: DROP_PUB_B.to_string(),
                    access_pubkey: ADMIN_B.to_string(),
                    enabled: true,
                    authorized_channels: vec!["post".to_string()],
                    ..Default::default()
                });
            })
            .unwrap();
    }

    let res = sync_post_channels_impl(None, None, None, Some(password.to_string()), &bob_state)
        .await
        .expect("sync_post_channels_impl should degrade cleanly on unreachable server");
    assert!(res.polled_syncs > 0);
    assert_eq!(res.uploaded_to, 0);
    assert!(!res.errors.is_empty());

    let mut s = bob_state.service.lock().unwrap();
    let poll_cache = super::load_post_poll_cache_with_service(&mut s, Some(password)).unwrap();
    assert_eq!(poll_cache.last_poll_at, None);

    let notices: crate::models::StoredAppNotices = crate::state::load_store_or_default(
        &mut s,
        crate::state::STORE_APP_NOTICES,
        Some(password),
    )
    .unwrap();
    assert_eq!(notices.last_sync_at, None);
}

#[tokio::test]
async fn plan06_force_accept_tolerance_requires_full_mode_in_post_and_transfer() {
    let dir_guard = TempDirGuard(temp_test_dir("plan06_app_full_mode"));
    let master_pw = "MasterPass123!";
    let pin = "654321";

    let mut svc = setup_test_app(&dir_guard.0.join("bob"), "Bob", BOB_PHRASE, master_pw);
    svc.enable_secondary_auth(master_pw, pin, human_money_core::SecondaryScope::DailyPay)
        .unwrap();
    let folder = svc.list_profiles().unwrap()[0].folder_name.clone();
    svc.logout();
    svc.login_with_secondary(&folder, pin, false, "device-drops-test".into())
        .unwrap();

    let state = create_test_state(svc);
    // 1. receive_bundle_impl with force_accept = true MUST reject DailyPay session with insufficientAccessMode
    let recv_err = crate::services::transfer_service::receive_bundle_impl(
        None,
        vec![1, 2, 3],
        HashMap::new(),
        Some(pin.to_string()),
        true,
        Some(crate::models::ReceiveCommitMode::ForceTrustOffline),
        None,
        &state,
    )
    .await
    .unwrap_err();
    assert_eq!(
        recv_err.code, "error.auth.insufficientAccessMode",
        "receive_bundle(force_accept=true) under DailyPay must fail closed: {recv_err:?}"
    );

    // 2. confirm_pending_post_payment_impl MUST reject DailyPay session with insufficientAccessMode
    let post_err = super::inbox_poller::confirm_pending_post_payment_impl(
        None,
        "msg-nonexistent".to_string(),
        Some(pin.to_string()),
        &state,
    )
    .await
    .unwrap_err();
    assert_eq!(
        post_err.code, "error.auth.insufficientAccessMode",
        "confirm_pending_post_payment under DailyPay must fail closed: {post_err:?}"
    );
}

#[tokio::test]
async fn pending_auth_public_sync_with_empty_access_pubkey_is_skipped_without_poll_errors() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let dir_guard = TempDirGuard(temp_test_dir("post_skip_pending_auth"));
    let password = "TestPassword123!";
    let alice_state = create_test_state(setup_test_app(
        &dir_guard.0.join("alice"),
        "Alice",
        ALICE_PHRASE,
        password,
    ));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let srv = tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut buf = Vec::new();
            let mut tmp = [0u8; 8192];
            let mut expected_total = None;
            loop {
                let n = stream.read(&mut tmp).await.unwrap_or(0);
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&tmp[..n]);
                if expected_total.is_none() {
                    if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&buf[..pos]);
                        let cl = head
                            .lines()
                            .find_map(|l| {
                                let (k, v) = l.split_once(':')?;
                                k.trim()
                                    .eq_ignore_ascii_case("content-length")
                                    .then(|| v.trim().parse::<usize>().ok())?
                            })
                            .unwrap_or(0);
                        expected_total = Some(pos + 4 + cl);
                    }
                }
                if let Some(tot) = expected_total {
                    if buf.len() >= tot {
                        break;
                    }
                }
            }
            let req = String::from_utf8_lossy(&buf);
            let first = req.lines().next().unwrap_or("");
            let resp: Vec<u8> = if first.starts_with("PUT ") && first.contains("post_acl") {
                let body = "{\"status\":\"ok\",\"ticket_hashes\":0,\"open_token_hashes\":0}";
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                    body.len(),
                    body
                )
                .into_bytes()
            } else if first.starts_with("GET ") && first.contains("post_inbox") {
                let empty_inbox = humoco_market::encode_post_inbox(&[]).unwrap();
                let mut hdr = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nETag: \"empty-v1\"\r\nContent-Length: {}\r\n\r\n",
                    empty_inbox.len()
                )
                .into_bytes();
                hdr.extend_from_slice(&empty_inbox);
                hdr
            } else if first.starts_with("PUT ") || first.starts_with("POST ") {
                b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nETag: \"post-v1\"\r\nContent-Length: 15\r\n\r\n{\"status\":\"ok\"}".to_vec()
            } else {
                b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n".to_vec()
            };
            stream.write_all(&resp).await.unwrap();
        }
    });

    let base_url = format!("http://127.0.0.1:{port}");
    let drop_pk = crate::test_support::test_ed25519_pub_hex(0x62);
    let active_sync = crate::settings::StoredPublicSync {
        write_url: format!("{base_url}/sync.php"),
        read_url: format!("{base_url}/d"),
        drop_pub: drop_pk.clone(),
        register_url: None,
        access_pubkey: "c".repeat(64),
        enabled: true,
        authorized_channels: vec!["post".to_string()],
        status: "active".to_string(),
        sunset_at: None,
        revocation_reason: None,
        replacement: None,
        ..Default::default()
    };
    let pending_empty_pk = crate::settings::StoredPublicSync {
        write_url: "https://pending-empty.example/sync.php".to_string(),
        read_url: "https://pending-empty.example/d".to_string(),
        drop_pub: drop_pk.clone(),
        register_url: None,
        access_pubkey: String::new(),
        enabled: true,
        authorized_channels: vec!["post".to_string()],
        status: "pending_auth".to_string(),
        sunset_at: None,
        revocation_reason: None,
        replacement: None,
        ..Default::default()
    };
    let pending_with_pk = crate::settings::StoredPublicSync {
        write_url: "https://pending-pk.example/sync.php".to_string(),
        read_url: "https://pending-pk.example/d".to_string(),
        drop_pub: drop_pk,
        register_url: None,
        access_pubkey: "d".repeat(64),
        enabled: true,
        authorized_channels: vec!["post".to_string()],
        status: "pending_auth".to_string(),
        sunset_at: None,
        revocation_reason: None,
        replacement: None,
        ..Default::default()
    };
    {
        let mut s = alice_state.lock_service().unwrap();
        let policy = crate::settings::SecurityPolicy {
            public_syncs: vec![active_sync, pending_empty_pk, pending_with_pk],
            ..Default::default()
        };
        alice_state
            .save_security_policy(&mut s, policy, Some(password))
            .unwrap();
    }

    let summary =
        sync_post_channels_impl(None, None, None, Some(password.to_string()), &alice_state)
            .await
            .unwrap();
    srv.abort();
    assert!(
        summary.errors.is_empty(),
        "pending_auth syncs must be skipped without invalid-slot poll errors: {:?}",
        summary.errors
    );
    assert_eq!(
        summary.polled_syncs, 1,
        "only the 1 active public sync should be polled"
    );
}

#[tokio::test]
async fn displaced_public_sync_stops_inbox_polling_and_507_toggles_quota_exceeded_host() {
    let dir_guard =
        crate::services::fs_helpers::TempDirGuard(temp_test_dir("displaced_public_and_507"));
    let dir = &dir_guard.0;
    let password = "MasterSecret99!";
    let (mut svc, _) = human_money_core::test_utils::setup_service_with_profile(
        dir,
        &human_money_core::test_utils::ACTORS.alice,
        "Alice",
        password,
    );
    svc.unlock_session(password, 600).unwrap();
    let state = crate::test_support::create_test_state(svc);

    let displaced_srv = MockSyncServer::start(
        "d-disp".to_string(),
        crate::test_support::test_ed25519_pub_hex(0x71),
    )
    .await;
    let selected_1 = MockSyncServer::start(
        "d-s1".to_string(),
        crate::test_support::test_ed25519_pub_hex(0x72),
    )
    .await;
    let selected_2 = MockSyncServer::start(
        "d-s2".to_string(),
        crate::test_support::test_ed25519_pub_hex(0x73),
    )
    .await;
    let selected_3 = MockSyncServer::start(
        "d-s3".to_string(),
        crate::test_support::test_ed25519_pub_hex(0x74),
    )
    .await;

    let displaced_write = format!("{}/sync.php", displaced_srv.base_url);
    let make_sel = |srv: &MockSyncServer, pub_hex: String| crate::models::FrontendSyncDescriptor {
        write_url: format!("{}/sync.php", srv.base_url),
        read_url: format!("{}/{}", srv.base_url, srv.data_dir),
        drop_pub: pub_hex,
        status: "active".to_string(),
        ..Default::default()
    };
    let pub_starter = crate::settings::StoredPublicSync {
        write_url: displaced_write.clone(),
        read_url: format!("{}/{}", displaced_srv.base_url, displaced_srv.data_dir),
        drop_pub: crate::test_support::test_ed25519_pub_hex(0x71),
        access_pubkey: "e".repeat(64),
        enabled: true,
        authorized_channels: vec!["post".to_string(), "card".to_string()],
        status: "active".to_string(),
        is_starter_sync: true,
        registration_mode: Some("pow".to_string()),
        backup_ttl_days: Some(90),
        ..Default::default()
    };

    // 1. Positive baseline: with < 3 selected syncs, the public starter sync IS polled.
    {
        let mut s = state.lock_service().unwrap();
        let policy = crate::settings::SecurityPolicy {
            market_selected_syncs: vec![
                make_sel(&selected_1, crate::test_support::test_ed25519_pub_hex(0x72)),
                make_sel(&selected_2, crate::test_support::test_ed25519_pub_hex(0x73)),
            ],
            public_syncs: vec![pub_starter.clone()],
            ..Default::default()
        };
        state
            .save_security_policy(&mut s, policy, Some(password))
            .unwrap();
    }
    let baseline = sync_post_channels_impl(None, None, None, Some(password.to_string()), &state)
        .await
        .unwrap();
    assert_eq!(baseline.polled_syncs, 3);
    assert!(
        *displaced_srv.request_count.lock().unwrap() > 0,
        "Baseline must confirm public starter sync is polled when Top-3 has room"
    );

    // 2. Displaced starter sync must receive ZERO requests once Top-3 selected syncs are full.
    *displaced_srv.request_count.lock().unwrap() = 0;
    {
        let mut s = state.lock_service().unwrap();
        let policy = crate::settings::SecurityPolicy {
            market_selected_syncs: vec![
                make_sel(&selected_1, crate::test_support::test_ed25519_pub_hex(0x72)),
                make_sel(&selected_2, crate::test_support::test_ed25519_pub_hex(0x73)),
                make_sel(&selected_3, crate::test_support::test_ed25519_pub_hex(0x74)),
            ],
            public_syncs: vec![pub_starter.clone()],
            ..Default::default()
        };
        state
            .save_security_policy(&mut s, policy, Some(password))
            .unwrap();
    }

    let res = sync_post_channels_impl(None, None, None, Some(password.to_string()), &state)
        .await
        .unwrap();
    assert_eq!(res.polled_syncs, 3);
    assert_eq!(
        *displaced_srv.request_count.lock().unwrap(),
        0,
        "Displaced public sync must receive 0 HTTP requests once displaced out of Top-3"
    );
}

#[tokio::test]
async fn quota_exceeded_507_is_channel_scoped_and_hides_when_paused() {
    let dir_guard = crate::services::fs_helpers::TempDirGuard(temp_test_dir("quota_507_scoped"));
    let dir = &dir_guard.0;
    let password = "MasterSecret99!";
    let (mut svc, _) = human_money_core::test_utils::setup_service_with_profile(
        dir,
        &human_money_core::test_utils::ACTORS.alice,
        "Alice",
        password,
    );
    svc.unlock_session(password, 600).unwrap();
    let state = crate::test_support::create_test_state(svc);

    let srv_write = "https://quota-starter.example.org/sync.php".to_string();
    {
        let mut s = state.lock_service().unwrap();
        let policy = crate::settings::SecurityPolicy {
            public_syncs: vec![crate::settings::StoredPublicSync {
                write_url: srv_write.clone(),
                read_url: "https://quota-starter.example.org/d".to_string(),
                drop_pub: crate::test_support::test_ed25519_pub_hex(0x75),
                access_pubkey: "e".repeat(64),
                enabled: true,
                authorized_channels: vec!["post".to_string(), "backup".to_string()],
                status: "active".to_string(),
                is_starter_sync: true,
                registration_mode: Some("pow".to_string()),
                backup_ttl_days: Some(90),
                ..Default::default()
            }],
            ..Default::default()
        };
        state
            .save_security_policy(&mut s, policy, Some(password))
            .unwrap();
    }

    let err_507 = crate::sync_client::SyncClientError::HttpStatus {
        status: 507,
        retry_after_secs: None,
        context: "uploading".to_string(),
        snippet: "quota exceeded".to_string(),
    };
    assert_eq!(
        state.record_origin_cooldown_for_channel_error(&srv_write, "backup", &err_507),
        None
    );
    // Small post Saved PUT must NOT clear backup 507.
    state.update_sync_quota_exceeded(&srv_write, "post", false);
    let ov1 = crate::services::sync_engine::get_sync_overview_status_impl(
        Some(password.to_string()),
        &state,
    )
    .unwrap();
    assert_eq!(
        ov1.quota_exceeded_hosts,
        vec!["quota-starter.example.org".to_string()]
    );
    assert!(ov1.is_starter_only);

    // Pausing hides the warning immediately until re-enabled.
    {
        let mut s = state.lock_service().unwrap();
        let mut policy = state
            .get_or_load_security_policy(&mut s, Some(password))
            .unwrap();
        policy
            .disabled_sync_urls
            .insert(crate::services::common::normalize_sync_url(&srv_write));
        state
            .save_security_policy(&mut s, policy, Some(password))
            .unwrap();
    }
    let ov_paused = crate::services::sync_engine::get_sync_overview_status_impl(
        Some(password.to_string()),
        &state,
    )
    .unwrap();
    assert!(ov_paused.quota_exceeded_hosts.is_empty());

    {
        let mut s = state.lock_service().unwrap();
        let mut policy = state
            .get_or_load_security_policy(&mut s, Some(password))
            .unwrap();
        policy.disabled_sync_urls.clear();
        state
            .save_security_policy(&mut s, policy, Some(password))
            .unwrap();
    }
    let ov_unpaused = crate::services::sync_engine::get_sync_overview_status_impl(
        Some(password.to_string()),
        &state,
    )
    .unwrap();
    assert_eq!(
        ov_unpaused.quota_exceeded_hosts,
        vec!["quota-starter.example.org".to_string()]
    );

    // Clearing the failing "backup" channel itself clears the host warning.
    state.update_sync_quota_exceeded(&srv_write, "backup", false);
    let ov2 = crate::services::sync_engine::get_sync_overview_status_impl(
        Some(password.to_string()),
        &state,
    )
    .unwrap();
    assert!(ov2.quota_exceeded_hosts.is_empty());
}

async fn setup_m4a_sender_recipient(
    dir_root: &std::path::Path,
    pw: &str,
) -> (
    AppState,
    AppState,
    String,
    human_money_core::UserIdentity,
    ed25519_dalek::SigningKey,
    String,
    ed25519_dalek::VerifyingKey,
    MockSyncServer,
) {
    let alice_state = create_test_state(setup_test_app(
        &dir_root.join("alice"),
        "Alice",
        ALICE_PHRASE,
        pw,
    ));
    let bob_state = create_test_state(setup_test_app(&dir_root.join("bob"), "Bob", BOB_PHRASE, pw));
    let (alice_did, alice_id, alice_sk) = alice_state
        .service
        .lock()
        .unwrap()
        .with_wallet_and_identity(|_, id| (id.user_id.clone(), id.clone(), id.signing_key.clone()))
        .unwrap();
    let bob_did = wallet_user_id(&bob_state);
    let bob_pk = human_money_core::crypto::get_pubkey_from_user_id(&bob_did).unwrap();
    let server = MockSyncServer::start(DROP_PUB_A.to_string(), ADMIN_A.to_string()).await;
    let (write_url, alice_info) = setup_test_sync(&server, DROP_PUB_A, pw, &alice_state).await;
    let (_, bob_info) = setup_test_sync(&server, DROP_PUB_A, pw, &bob_state).await;
    assert!(!bob_info.access_pubkey.is_empty());
    save_test_contact(
        &bob_state,
        &alice_did,
        "Alice",
        Some(1),
        vec![make_sync_desc(
            &write_url,
            &server,
            DROP_PUB_A,
            &alice_info.access_pubkey,
        )],
        pw,
    );
    save_test_contact(&alice_state, &bob_did, "Bob", Some(1), vec![], pw);
    (
        alice_state,
        bob_state,
        alice_did,
        alice_id,
        alice_sk,
        bob_did,
        bob_pk,
        server,
    )
}

#[tokio::test]
async fn m4a_junk_and_spoofed_signing_requests_drop_without_ack() {
    use human_money_core::models::secure_container::{
        ContainerConfig, PayloadType, PrivacyMode, SecureContainer,
    };

    let dir_guard = TempDirGuard(temp_test_dir("m4a_junk_spoof"));
    let pw = "TestPassword123!";
    let (_alice_state, bob_state, alice_did, alice_id, alice_sk, bob_did, bob_pk, server) =
        setup_m4a_sender_recipient(&dir_guard.0, pw).await;
    let carol_state = create_test_state(
        human_money_core::test_utils::setup_service_with_profile(
            &dir_guard.0.join("carol"),
            &human_money_core::test_utils::ACTORS.charlie,
            "Carol",
            pw,
        )
        .0,
    );
    let carol_lid =
        create_freetaler_voucher(&carol_state, &wallet_user_id(&carol_state), "10", None, pw);
    let carol_req = carol_state
        .service
        .lock()
        .unwrap()
        .create_signing_request_bundle(
            &carol_lid,
            ContainerConfig::TargetDid(bob_did.clone(), PrivacyMode::TrialDecryption),
            None,
            Some(pw),
        )
        .unwrap();
    let carol_bundle = bob_state
        .service
        .lock()
        .unwrap()
        .open_voucher_signing_request(&carol_req, Some(pw))
        .unwrap();
    let seal_container = |payload: &[u8]| {
        serde_json::to_vec(
            &SecureContainer::seal(
                &alice_id,
                &ContainerConfig::TargetDid(bob_did.clone(), PrivacyMode::TrialDecryption),
                payload,
                PayloadType::VoucherForSigning,
            )
            .unwrap(),
        )
        .unwrap()
    };
    let alice_sealed_carol = seal_container(&serde_json::to_vec(&carol_bundle).unwrap());
    let junk_req = seal_container(br#"{"not":"a-signing-request"}"#);
    let now = crate::sync_client::current_unix_timestamp();
    let boxes = vec![
        seal_post_box(
            &alice_sk,
            &bob_pk,
            &PostEnvelope::new_signed(
                &alice_sk,
                &alice_did,
                &bob_pk,
                "spoof-req",
                now,
                vec![],
                None,
                carol_req,
            )
            .unwrap(),
        )
        .unwrap(),
        seal_post_box(
            &alice_sk,
            &bob_pk,
            &PostEnvelope::new_signed(
                &alice_sk,
                &alice_did,
                &bob_pk,
                "spoof-inner",
                now,
                vec![],
                None,
                alice_sealed_carol,
            )
            .unwrap(),
        )
        .unwrap(),
        seal_post_box(
            &alice_sk,
            &bob_pk,
            &PostEnvelope::new_signed(
                &alice_sk,
                &alice_did,
                &bob_pk,
                "junk-req",
                now,
                vec![],
                None,
                junk_req,
            )
            .unwrap(),
        )
        .unwrap(),
    ];
    insert_inbox_post_boxes(&bob_state, &server, &boxes, pw);

    let res = sync_post_channels_impl(None, None, None, Some(pw.to_string()), &bob_state)
        .await
        .unwrap();
    assert_eq!(res.new_sign_requests, 0);
    let bob_ps = load_post_state(&bob_state, Some(pw)).unwrap();
    assert!(bob_ps.pending_sign_requests.is_empty());
    assert!(
        bob_ps.outbox_entries.is_empty(),
        "no ACKs for dropped junk/spoof"
    );
    assert!(bob_ps.processed_msg_ids.contains_key(
        &crate::services::post_service::scoped_processed_msg_key(&alice_did, "spoof-inner")
    ));
    assert!(bob_ps.processed_msg_ids.contains_key(
        &crate::services::post_service::scoped_processed_msg_key(&alice_did, "junk-req")
    ));
}

#[tokio::test]
async fn m4a_per_sender_signing_request_cap_stops_at_four() {
    use human_money_core::models::secure_container::{ContainerConfig, PrivacyMode};

    let dir_guard = TempDirGuard(temp_test_dir("m4a_cap_four"));
    let pw = "TestPassword123!";
    let (alice_state, bob_state, alice_did, _alice_id, alice_sk, bob_did, bob_pk, server) =
        setup_m4a_sender_recipient(&dir_guard.0, pw).await;
    let now = crate::sync_client::current_unix_timestamp();
    let mut boxes = Vec::new();
    for i in 0..5usize {
        let lid = create_freetaler_voucher(&alice_state, &alice_did, "20", None, pw);
        let bytes = alice_state
            .service
            .lock()
            .unwrap()
            .create_signing_request_bundle(
                &lid,
                ContainerConfig::TargetDid(bob_did.clone(), PrivacyMode::TrialDecryption),
                None,
                Some(pw),
            )
            .unwrap();
        boxes.push(
            seal_post_box(
                &alice_sk,
                &bob_pk,
                &PostEnvelope::new_signed(
                    &alice_sk,
                    &alice_did,
                    &bob_pk,
                    format!("valid-req-{i}"),
                    now,
                    vec![],
                    None,
                    bytes,
                )
                .unwrap(),
            )
            .unwrap(),
        );
    }
    insert_inbox_post_boxes(&bob_state, &server, &boxes, pw);

    let res = sync_post_channels_impl(None, None, None, Some(pw.to_string()), &bob_state)
        .await
        .unwrap();
    assert_eq!(res.new_sign_requests, 4, "per-sender cap must stop at 4");
    let bob_ps = load_post_state(&bob_state, Some(pw)).unwrap();
    assert_eq!(bob_ps.pending_sign_requests.len(), 4);
    assert!(
        !bob_ps
            .outbox_entries
            .iter()
            .any(|e| e.msg_id.starts_with("ack-")),
        "signing requests (Control) must not queue dead ack receipts"
    );
}

#[test]
fn m4b_concurrent_pending_payment_requests_add_and_dismiss_survive_merge() {
    let dir_guard = TempDirGuard(temp_test_dir("m4b_payment_req_merge"));
    let pw = "TestPassword123!";
    let state = create_test_state(setup_test_app(&dir_guard.0, "Alice", ALICE_PHRASE, pw));
    let sender = wallet_user_id(&state);
    let make_req = |id: &str| crate::models::FrontendPendingPaymentRequest {
        msg_id: id.to_string(),
        request_id: id.to_string(),
        sender_did: sender.clone(),
        sender_name: None,
        created_at: 100,
        name: None,
        standard_uuid: None,
        standard_name: None,
        unit: None,
        amount: None,
        note: None,
        is_test: Some(true),
        geo: vec![],
        ephemeral_wot_list: None,
    };

    let baseline = StoredPostState {
        pending_payment_requests: vec![make_req("req-keep"), make_req("req-dismiss")],
        ..Default::default()
    };
    let latest = StoredPostState {
        pending_payment_requests: vec![
            make_req("req-keep"),
            make_req("req-dismiss"),
            make_req("req-concurrent"),
        ],
        ..Default::default()
    };
    let mut working = StoredPostState {
        pending_payment_requests: vec![make_req("req-keep")],
        ..Default::default()
    };
    {
        let mut s = state.lock_service().unwrap();
        crate::state::save_store(&mut s, crate::state::STORE_POST_STATE, &latest, Some(pw))
            .unwrap();
        merge_post_state_with_service(&mut s, &baseline, &mut working, Some(pw)).unwrap();
    }
    let ids: Vec<&str> = working
        .pending_payment_requests
        .iter()
        .map(|r| r.msg_id.as_str())
        .collect();
    assert_eq!(ids, vec!["req-keep", "req-concurrent"]);
}

fn load_app_notices_for_test(
    state: &AppState,
    password: &str,
) -> Vec<crate::models::FrontendAppNotice> {
    let mut s = state.lock_service().unwrap();
    crate::state::load_store_or_default(&mut s, crate::state::STORE_APP_NOTICES, Some(password))
        .unwrap()
        .notices
}

fn load_message_notices_for_test(
    state: &AppState,
    password: &str,
) -> Vec<crate::models::FrontendAppNotice> {
    load_app_notices_for_test(state, password)
        .into_iter()
        .filter(|n| n.kind == "message")
        .collect()
}

#[tokio::test]
async fn test_multi_thread_post_notices_reconcile_per_thread_and_on_reply() {
    let dir_guard = TempDirGuard(temp_test_dir("multi_thread_notice_reconcile"));
    let password = "TestPassword123!";
    let fix = setup_two_party_sync_fixture(&dir_guard.0, password, Some(1), true).await;

    let ad_thread = start_message_thread_via_post_impl(
        fix.bob_did.clone(),
        FrontendThreadContext::Ad {
            ad_id: "0123456789abcdef".to_string(),
            ad_title: "Honey".to_string(),
        },
        "Thread one question".to_string(),
        fix.bob_syncs.clone(),
        Some(password.to_string()),
        &fix.alice_state,
    )
    .await
    .unwrap();
    let direct_thread = start_message_thread_via_post_impl(
        fix.bob_did.clone(),
        FrontendThreadContext::Direct,
        "Thread two direct message".to_string(),
        fix.bob_syncs.clone(),
        Some(password.to_string()),
        &fix.alice_state,
    )
    .await
    .unwrap();

    let bob_sync =
        sync_post_channels_impl(None, None, None, Some(password.to_string()), &fix.bob_state)
            .await
            .unwrap();
    assert_eq!(bob_sync.new_message_threads, 2);

    let notices_after_sync = load_message_notices_for_test(&fix.bob_state, password);
    assert_eq!(notices_after_sync.len(), 2);
    assert!(notices_after_sync
        .iter()
        .any(|n| n.thread_id.as_deref() == Some(&ad_thread.thread_id) && !n.read));
    assert!(notices_after_sync
        .iter()
        .any(|n| n.thread_id.as_deref() == Some(&direct_thread.thread_id) && !n.read));

    // Marking ad_thread read clears only ad_thread's notice while direct_thread stays unread.
    mark_message_thread_read_impl(
        ad_thread.thread_id.clone(),
        Some(password.to_string()),
        &fix.bob_state,
    )
    .unwrap();
    let notices_after_mark = load_message_notices_for_test(&fix.bob_state, password);
    assert!(
        notices_after_mark
            .iter()
            .find(|n| n.thread_id.as_deref() == Some(&ad_thread.thread_id))
            .unwrap()
            .read
    );
    assert!(
        !notices_after_mark
            .iter()
            .find(|n| n.thread_id.as_deref() == Some(&direct_thread.thread_id))
            .unwrap()
            .read
    );

    // Dismissing direct_thread clears direct_thread's notice too.
    dismiss_message_thread_impl(
        direct_thread.thread_id.clone(),
        Some(password.to_string()),
        &fix.bob_state,
    )
    .unwrap();
    assert!(
        load_message_notices_for_test(&fix.bob_state, password)
            .iter()
            .find(|n| n.thread_id.as_deref() == Some(&direct_thread.thread_id))
            .unwrap()
            .read
    );

    // Replying to a freshly unread thread also clears its bell notice.
    send_thread_reply_via_post_impl(
        ad_thread.thread_id.clone(),
        "Follow-up from Alice".to_string(),
        Some(password.to_string()),
        &fix.alice_state,
    )
    .await
    .unwrap();
    sync_post_channels_impl(None, None, None, Some(password.to_string()), &fix.bob_state)
        .await
        .unwrap();
    send_thread_reply_via_post_impl(
        ad_thread.thread_id.clone(),
        "Reply from Bob".to_string(),
        Some(password.to_string()),
        &fix.bob_state,
    )
    .await
    .unwrap();
    assert!(
        load_message_notices_for_test(&fix.bob_state, password)
            .iter()
            .find(|n| n.thread_id.as_deref() == Some(&ad_thread.thread_id))
            .unwrap()
            .read
    );
}

#[test]
fn issue4_merge_post_state_skips_pruning_processed_msg_ids_during_clock_drift() {
    struct MockTimeReset;
    impl Drop for MockTimeReset {
        fn drop(&mut self) {
            human_money_core::services::utils::set_mock_time(None);
        }
    }
    let _guard = MockTimeReset;
    let t0 = chrono::Utc::now();
    human_money_core::services::utils::set_mock_time(Some(t0.to_rfc3339()));

    let dir = TempDirGuard(temp_test_dir("post_clock_drift_prune"));
    let password = "TestPassword123!";
    let alice_state = create_test_state(setup_test_app(
        &dir.0.join("alice"),
        "Alice",
        ALICE_PHRASE,
        password,
    ));

    let now_secs = t0.timestamp().max(0) as u64;
    let expired_ts = now_secs.saturating_sub(super::PROCESSED_MSG_RETENTION_SECS + 100);

    let mut baseline = StoredPostState::default();
    baseline
        .processed_msg_ids
        .insert("expired-under-drift".to_string(), expired_ts);
    baseline
        .processed_msg_ids
        .insert("fresh-msg".to_string(), now_secs);

    {
        let mut s = alice_state.service.lock().unwrap();
        let mut latest = baseline.clone();
        latest
            .processed_msg_ids
            .insert("concurrent-disk-msg".to_string(), now_secs);
        super::save_post_state_with_service(&alice_state, &mut s, &latest, Some(password)).unwrap();

        // Simulate backward clock jump so service.is_clock_drift_detected() becomes true.
        human_money_core::services::utils::set_mock_time(Some(
            (t0 - chrono::Duration::minutes(15)).to_rfc3339(),
        ));
        assert!(
            s.is_clock_drift_detected(),
            "test setup must trigger clock_drift_detected"
        );

        let mut working_drift = baseline.clone();
        working_drift
            .processed_msg_ids
            .insert("new-during-drift".to_string(), now_secs);
        super::merge_post_state_with_service(&mut s, &baseline, &mut working_drift, Some(password))
            .unwrap();
        assert!(
            working_drift
                .processed_msg_ids
                .contains_key("concurrent-disk-msg"),
            "concurrent write on disk must merge into working"
        );
        assert!(
            working_drift
                .processed_msg_ids
                .contains_key("expired-under-drift"),
            "clock_drift_detected == true MUST preserve expired processed_msg_ids"
        );
        assert!(working_drift.processed_msg_ids.contains_key("fresh-msg"));
        assert!(working_drift
            .processed_msg_ids
            .contains_key("new-during-drift"));

        // Positive baseline: restore clock and re-open session cleanly (clock_drift_detected latches on
        // the session once triggered) -> clock_drift_detected == false -> pruning resumes.
        human_money_core::services::utils::set_mock_time(Some(t0.to_rfc3339()));
        let folder = s.active_profile_folder_name().unwrap();
        s.logout();
        s.login(&folder, password, false, "device-drops-test".to_string())
            .unwrap();
        assert!(!s.is_clock_drift_detected());
        let mut working_clean = baseline.clone();
        working_clean
            .processed_msg_ids
            .insert("new-after-recovery".to_string(), now_secs);
        super::merge_post_state_with_service(&mut s, &baseline, &mut working_clean, Some(password))
            .unwrap();
        assert!(working_clean
            .processed_msg_ids
            .contains_key("concurrent-disk-msg"));
        assert!(
            !working_clean
                .processed_msg_ids
                .contains_key("expired-under-drift"),
            "healthy clock MUST prune expired processed_msg_ids"
        );
        assert!(working_clean
            .processed_msg_ids
            .contains_key("new-after-recovery"));
    }
}

#[tokio::test]
async fn issue4_moderate_forward_clock_jump_40d_preserves_outbox_and_processed_msg_ids() {
    struct MockTimeReset;
    impl Drop for MockTimeReset {
        fn drop(&mut self) {
            human_money_core::services::utils::set_mock_time(None);
        }
    }
    let _guard = MockTimeReset;
    let t0 = chrono::Utc::now();
    human_money_core::services::utils::set_mock_time(Some(t0.to_rfc3339()));

    let dir = TempDirGuard(temp_test_dir("post_40d_forward_jump_prune"));
    let password = "TestPassword123!";
    let alice_state = create_test_state(setup_test_app(
        &dir.0.join("alice"),
        "Alice",
        ALICE_PHRASE,
        password,
    ));
    let t0_secs = t0.timestamp().max(0) as u64;
    let msg_10d_ago = t0_secs.saturating_sub(10 * 86_400);
    let outbox_1d_ago = t0_secs.saturating_sub(86_400);
    let genuinely_expired_105d_ago = t0_secs.saturating_sub(105 * 86_400);

    let (alice_did, alice_sk, alice_vk) = {
        let s = alice_state.service.lock().unwrap();
        s.with_authorized_identity(
            human_money_core::AccessMode::Full,
            Some(password),
            |w, id| {
                Ok::<_, FrontendError>((
                    w.profile.user_id.clone(),
                    id.signing_key.clone(),
                    id.signing_key.verifying_key(),
                ))
            },
        )
        .unwrap()
        .unwrap()
    };

    let dummy_box = humoco_market::seal_post_box(
        &alice_sk,
        &alice_vk,
        &humoco_market::PostEnvelope::new_signed(
            &alice_sk,
            &alice_did,
            &alice_vk,
            "outbox-1d-old",
            outbox_1d_ago,
            Vec::new(),
            None,
            vec![1, 2, 3],
        )
        .unwrap(),
    )
    .unwrap();

    let mut initial = StoredPostState::default();
    initial
        .processed_msg_ids
        .insert("recent-10d".to_string(), msg_10d_ago);
    initial.processed_msg_ids.insert(
        "genuinely-expired-105d".to_string(),
        genuinely_expired_105d_ago,
    );
    initial.outbox_entries.push(crate::state::PostOutboxEntry {
        recipient_did: alice_did,
        msg_id: "outbox-1d-old".to_string(),
        tag16_hex: hex::encode(dummy_box.tag16),
        bundle_id: None,
        created_at: outbox_1d_ago,
        message_class: crate::state::OutboxMessageClass::ValueTransfer,
        entry: dummy_box,
        deposited_server_count: 0,
        target_open_token_b64: None,
        target_syncs: Vec::new(),
        last_attempt_at: None,
        voucher_deadline_at: None,
        manual_received_confirmed_at: None,
        reminded_7d_at: None,
        reminded_335d_at: None,
    });
    super::save_post_state(&alice_state, &initial, Some(password)).unwrap();

    // Simulate +40d moderate forward clock jump (<= 5y, so is_clock_drift_detected() == false).
    human_money_core::services::utils::set_mock_time(Some(
        (t0 + chrono::Duration::days(40)).to_rfc3339(),
    ));
    {
        let mut s = alice_state.service.lock().unwrap();
        assert!(
            !s.is_clock_drift_detected(),
            "+40d moderate jump stays below 5y drift threshold"
        );
        let cleanup_now = s
            .conservative_cleanup_now_secs()
            .expect("unlocked service returns bounded cleanup timestamp");
        assert!(
            cleanup_now <= t0_secs + 5,
            "conservative cleanup timestamp ({cleanup_now}) must stay bounded by seal timestamp ({t0_secs})"
        );

        let mut working = initial.clone();
        working
            .processed_msg_ids
            .insert("fresh-during-jump".to_string(), t0_secs);
        let mut disk_latest = initial.clone();
        disk_latest
            .processed_msg_ids
            .insert("concurrent-on-disk".to_string(), t0_secs);
        super::save_post_state_with_service(&alice_state, &mut s, &disk_latest, Some(password))
            .unwrap();
        super::merge_post_state_with_service(&mut s, &initial, &mut working, Some(password))
            .unwrap();
        assert!(
            working.processed_msg_ids.contains_key("recent-10d"),
            "A3: +40d forward jump must NOT prune 10d-old processed_msg_id"
        );
        assert!(
            !working
                .processed_msg_ids
                .contains_key("genuinely-expired-105d"),
            "positive baseline: genuinely 105d-old entry (>99d relative to seal) IS pruned"
        );
    }

    // Inbox poller pass under +40d jump MUST preserve the 1d-old outbox_entry (not expired at seal_ts).
    let res = sync_post_channels_with_options_impl(
        None,
        None,
        None,
        false,
        Some(password.to_string()),
        &alice_state,
    )
    .await
    .unwrap();
    assert_eq!(
        res.pruned_boxes, 0,
        "A3: +40d forward jump must NOT prune 1d-old outbox entry"
    );
    let post_after = super::load_post_state(&alice_state, Some(password)).unwrap();
    assert_eq!(post_after.outbox_entries.len(), 1);
    assert!(post_after.processed_msg_ids.contains_key("recent-10d"));
}

// =============================================================================
// PLAN-07 (§7.3): Recipient Briefkasten, 3-Hop WoT, Offline-Yellow, Cap & Keys
// =============================================================================

struct Plan07MockL2Handle {
    write_url: String,
    manifest: human_money_core::humoco_proto::AnchorManifest,
    anchor_id: [u8; 32],
    lock_req_count: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    handle: tokio::task::JoinHandle<()>,
}

impl Drop for Plan07MockL2Handle {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

async fn spawn_plan07_online_lock_server(
    creator_state: &AppState,
    seed: u8,
    password: &str,
) -> Plan07MockL2Handle {
    use ed25519_dalek::{Signer, SigningKey};
    use human_money_core::humoco_proto::{
        encode_quarter, AnchorManifest, GenesisTicket, LockEntry, LockReceipt, LockReceiptKind,
    };
    use human_money_core::models::layer2_api::{SyncLockBatchRequest, SyncLockBatchResponse};
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let sk = SigningKey::from_bytes(&[seed; 32]);
    let anchor_nonce = [seed.wrapping_add(11); 32];
    let creator_root_pub = creator_state
        .service
        .lock()
        .unwrap()
        .with_wallet_and_identity(|_, id| {
            human_money_core::services::l2_gateway::derive_anchor_root_signing_key(
                id,
                &anchor_nonce,
            )
            .map(|k| k.verifying_key().to_bytes())
        })
        .unwrap()
        .unwrap();
    let retain_q = encode_quarter(2035, 4).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let write_url = format!("http://127.0.0.1:{}/sync.php", port);
    let read_url = format!("http://127.0.0.1:{}/d", port);

    let manifest = AnchorManifest {
        server: crate::sync_client::signed_server_entry_for_test(
            &write_url,
            &read_url,
            &sk,
            sk.verifying_key().to_bytes(),
        ),
        creator_root_pub,
        issued_at_ms: 1_760_000_000_000,
        retain_until_quarter: retain_q,
    };
    let anchor_id = manifest.anchor_id().unwrap();
    let mut genesis_ticket = GenesisTicket {
        anchor_id,
        retain_until_quarter: retain_q,
        issued_at: 1_760_000_000,
        lock_pub: sk.verifying_key().to_bytes(),
        sig: [0u8; 64],
        bound_root_slot: None,
    };
    genesis_ticket.sig = sk.sign(&genesis_ticket.digest()).to_bytes();
    creator_state
        .service
        .lock()
        .unwrap()
        .register_l2_anchor_template_with_nonce(
            manifest.clone(),
            vec![genesis_ticket],
            Some(&anchor_nonce),
            Some(password),
        )
        .unwrap();

    let lock_req_count = Arc::new(AtomicUsize::new(0));
    let lrc = Arc::clone(&lock_req_count);
    let sk_srv = sk.clone();
    let write_url_srv = write_url.clone();
    let read_url_srv = read_url.clone();
    let lock_pub_hex = hex::encode(sk.verifying_key().to_bytes());

    let handle = tokio::spawn(async move {
        let mut seq = 0u64;
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut buf = Vec::new();
            let mut tmp = [0u8; 4096];
            let mut expected_total = None;
            loop {
                let n = stream.read(&mut tmp).await.unwrap_or(0);
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&tmp[..n]);
                if expected_total.is_none() {
                    if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&buf[..pos]);
                        let cl = head
                            .lines()
                            .find_map(|l| {
                                let (k, v) = l.split_once(':')?;
                                k.trim()
                                    .eq_ignore_ascii_case("content-length")
                                    .then(|| v.trim().parse::<usize>().ok())?
                            })
                            .unwrap_or(0);
                        expected_total = Some(pos + 4 + cl);
                    }
                }
                if let Some(tot) = expected_total {
                    if buf.len() >= tot {
                        break;
                    }
                }
            }
            let raw = String::from_utf8_lossy(&buf);
            let first = raw.lines().next().unwrap_or("");
            let body_str = raw.split("\r\n\r\n").nth(1).unwrap_or("");

            let http = if first.starts_with("GET ") && first.contains("info") {
                let info = serde_json::json!({
                    "drop_pub": lock_pub_hex,
                    "read_url": read_url_srv,
                    "write_url": write_url_srv,
                    "register_url": null,
                    "channels": ["lock"],
                    "lock": {
                        "lock_pub": lock_pub_hex,
                        "delegation": null,
                        "max_retention_quarter": 8159,
                        "max_inodes": 50000,
                        "used_inodes": 0,
                        "inode_warning": false,
                        "pow_base_bits": 8,
                        "allow_pow_tickets": false,
                        "ticket_pow_bits": 16
                    }
                })
                .to_string();
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                    info.len(),
                    info
                )
            } else if let Ok(req) = serde_json::from_str::<SyncLockBatchRequest>(body_str) {
                lrc.fetch_add(1, Ordering::SeqCst);
                let receipts: Vec<LockReceipt> = req
                    .entries
                    .iter()
                    .map(|hex_str| {
                        seq += 1;
                        let wire_vec = hex::decode(hex_str).unwrap();
                        let wire: [u8;
                            human_money_core::humoco_proto::causal::LOCK_ENTRY_WIRE_LEN] =
                            wire_vec.try_into().unwrap();
                        let entry = LockEntry::from_wire_bytes(&wire).unwrap();
                        let mut r = LockReceipt {
                            kind: LockReceiptKind::FirstWrite,
                            lock_pub: sk_srv.verifying_key().to_bytes(),
                            bucket: req.bucket,
                            slot: entry.slot,
                            child_lock: entry.child_lock,
                            entry_hash: entry.entry_hash().unwrap(),
                            retain_until_quarter: retain_q,
                            write_seq: seq,
                            bucket_head: [0x22; 32],
                            recipient_nonce: req.recipient_nonce,
                            sig: [0u8; 64],
                        };
                        r.sig = sk_srv.sign(&r.digest()).to_bytes();
                        r
                    })
                    .collect();
                let resp_json = serde_json::to_string(&SyncLockBatchResponse {
                    status: "ok".into(),
                    bucket: req.bucket,
                    retain_until_quarter: retain_q,
                    receipts,
                    conflict: None,
                })
                .unwrap();
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                    resp_json.len(),
                    resp_json
                )
            } else {
                "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n".to_string()
            };
            let _ = stream.write_all(http.as_bytes()).await;
        }
    });

    Plan07MockL2Handle {
        write_url,
        manifest,
        anchor_id,
        lock_req_count,
        handle,
    }
}

struct Plan07WotTestSigner<'a> {
    sk: &'a ed25519_dalek::SigningKey,
    did: &'a str,
}

impl humoco_wot::WotSigner for Plan07WotTestSigner<'_> {
    fn did(&self) -> &str {
        self.did
    }

    fn sign(&self, message: &[u8]) -> [u8; 64] {
        use ed25519_dalek::Signer;
        self.sk.sign(message).to_bytes()
    }
}

fn build_signed_wot_list_for_peer(
    sk: &ed25519_dalek::SigningKey,
    issuer_did: &str,
    target_did: &str,
    trust_level: u8,
) -> String {
    let can_iss = crate::state::canonicalize_did(issuer_did).unwrap();
    let can_tgt = crate::state::canonicalize_did(target_did).unwrap();
    let policy = humoco_wot::WotPolicy {
        own_list_max_hops: 3,
        ..humoco_wot::WotPolicy::default()
    };
    let mut reg = humoco_wot::TrustRegister::new(&can_iss, policy).unwrap();
    let now = crate::sync_client::current_unix_timestamp();
    reg.set_contact_trust(&can_tgt, trust_level, 3, now)
        .unwrap();
    reg.sign_own_list(&Plan07WotTestSigner { sk, did: &can_iss }, now)
        .unwrap();
    let (pkg, _) = reg
        .prepare_sync_package(
            None,
            Some(48_000),
            false,
            humoco_wot::SyncScope::OwnListOnly,
        )
        .unwrap();
    pkg.lists.into_iter().next().unwrap()
}

fn setup_3hop_wot_for_sender(recipient_state: &AppState, sender_did: &str, password: &str) {
    let p1_sk = ed25519_dalek::SigningKey::from_bytes(&[0x91u8; 32]);
    let p1_did = human_money_core::crypto::create_user_id(&p1_sk.verifying_key()).unwrap();
    let p2_sk = ed25519_dalek::SigningKey::from_bytes(&[0x92u8; 32]);
    let p2_did = human_money_core::crypto::create_user_id(&p2_sk.verifying_key()).unwrap();

    let p1_jwt = build_signed_wot_list_for_peer(&p1_sk, &p1_did, &p2_did, 2);
    let p2_jwt = build_signed_wot_list_for_peer(&p2_sk, &p2_did, sender_did, 2);
    let can_p1 = crate::state::canonicalize_did(&p1_did).unwrap();
    let can_p2 = crate::state::canonicalize_did(&p2_did).unwrap();
    let can_sender = crate::state::canonicalize_did(sender_did).unwrap();

    let now = crate::sync_client::current_unix_timestamp();
    let mut s = recipient_state.service.lock().unwrap();
    let mut reg = recipient_state
        .get_or_load_wot_register(&mut s, Some(password))
        .unwrap();
    reg.set_own_list_max_hops(3, now).unwrap();
    reg.set_contact_trust(&can_p1, 2, 3, now).unwrap();
    reg.import_sync_package(
        &humoco_wot::WotSyncPackage {
            format_version: 1,
            lists: vec![p1_jwt],
            server_equivocations: Vec::new(),
            hmnn_server_equivocations: Vec::new(),
        },
        Some(&can_p1),
        now,
    )
    .unwrap();
    reg.import_sync_package(
        &humoco_wot::WotSyncPackage {
            format_version: 1,
            lists: vec![p2_jwt],
            server_equivocations: Vec::new(),
            hmnn_server_equivocations: Vec::new(),
        },
        Some(&can_p2),
        now,
    )
    .unwrap();
    let eval = reg
        .evaluate_voucher(&can_sender, &[], false, Some(now))
        .unwrap();
    assert!(
        eval.score > 0.0,
        "setup_3hop_wot_for_sender must give {} positive trust score, got {:?}",
        can_sender,
        eval
    );
    recipient_state
        .save_wot_register(&mut s, &reg, Some(password))
        .unwrap();
}

fn store_peer_card_with_sync(
    viewer_state: &AppState,
    owner_state: &AppState,
    owner_did: &str,
    drops: Vec<humoco_market::DropDescriptor>,
    open_token_b64: Option<String>,
    password: &str,
) {
    let owner_sk = owner_state
        .service
        .lock()
        .unwrap()
        .with_wallet_and_identity(|_, id| id.signing_key.clone())
        .unwrap();
    let now = crate::sync_client::current_unix_timestamp();
    let mut items = vec![(
        humoco_market::CardItem::Name {
            first_name: Some("Peer".to_string()),
            last_name: None,
        },
        3u8,
    )];
    if let Some(tok_b64) = open_token_b64 {
        items.push((humoco_market::CardItem::PostOpenToken(tok_b64), 3));
    }
    let card = humoco_market::sign_sd_card(
        humoco_market::CardPayloadInput {
            did: owner_did.to_string(),
            v: 1,
            valid_until: now + 86_400,
            max_hops: 3,
            ad_count: 0,
            allow_inquiries: true,
            drops,
        },
        items,
        &owner_sk,
    )
    .unwrap();
    let wire = humoco_market::render_wire(&card, 3, humoco_market::WireFilter::Full).unwrap();
    let mut s = viewer_state.service.lock().unwrap();
    let mut store = viewer_state
        .load_card_store_or_cached(&mut s, Some(password))
        .unwrap_or_default();
    store.cards.insert(
        owner_did.to_string(),
        humoco_market::StoredCard {
            card_wire: wire,
            card,
            hops: 3,
            received_at: now,
        },
    );
    viewer_state
        .save_card_store(&mut s, &store, Some(password))
        .unwrap();
}

async fn setup_plan07_two_peers_on_separate_servers(
    dir: &std::path::Path,
    password: &str,
) -> (
    AppState,
    String,
    MockSyncServer,
    String,
    humoco_market::DropDescriptor,
    AppState,
    String,
    MockSyncServer,
    String,
    humoco_market::DropDescriptor,
) {
    let anna_state = create_test_state(setup_test_app(
        &dir.join("anna"),
        "Anna",
        ALICE_PHRASE,
        password,
    ));
    let elena_state = create_test_state(setup_test_app(
        &dir.join("elena"),
        "Elena",
        BOB_PHRASE,
        password,
    ));
    let anna_did = wallet_user_id(&anna_state);
    let elena_did = wallet_user_id(&elena_state);

    let srv_a = MockSyncServer::start("d-anna".to_string(), ADMIN_A.to_string()).await;
    let srv_b = MockSyncServer::start("d-elena".to_string(), ADMIN_B.to_string()).await;
    let (url_a, info_a) = setup_test_sync(&srv_a, DROP_PUB_A, password, &anna_state).await;
    let (url_b, info_b) = setup_test_sync(&srv_b, DROP_PUB_B, password, &elena_state).await;

    let drop_a = humoco_market::DropDescriptor {
        write_url: url_a,
        read_url: format!("{}/d-anna", srv_a.base_url),
        slot_id: Some(info_a.access_pubkey),
        drop_pub: DROP_PUB_A.to_string(),
    };
    let drop_b = humoco_market::DropDescriptor {
        write_url: url_b,
        read_url: format!("{}/d-elena", srv_b.base_url),
        slot_id: Some(info_b.access_pubkey),
        drop_pub: DROP_PUB_B.to_string(),
    };
    (
        anna_state,
        anna_did,
        srv_a,
        drop_a.write_url.clone(),
        drop_a,
        elena_state,
        elena_did,
        srv_b,
        drop_b.write_url.clone(),
        drop_b,
    )
}

#[tokio::test]
async fn plan07_3hop_wot_online_green_auto_accepts_and_receipts_across_servers() {
    let dir_guard = TempDirGuard(temp_test_dir("p7_3hop_green"));
    let pw = "StrongPassword123!";
    let (anna_state, anna_did, srv_a, _, drop_a, elena_state, elena_did, srv_b, _, drop_b) =
        setup_plan07_two_peers_on_separate_servers(&dir_guard.0, pw).await;

    // 3-hop WoT in Elena's register (no direct contact!) + Elena's Card (slot_id only, no open_token).
    setup_3hop_wot_for_sender(&elena_state, &anna_did, pw);
    upload_own_post_acl_for_test(&anna_state, pw).await;
    upload_own_post_acl_for_test(&elena_state, pw).await;
    store_peer_card_with_sync(
        &anna_state,
        &elena_state,
        &elena_did,
        vec![drop_b],
        None,
        pw,
    );
    let _ = drop_a;

    // Anchor Anna's voucher on an Online-Green mock L2 lock server.
    let l2_srv = spawn_plan07_online_lock_server(&anna_state, 66, pw).await;
    {
        let mut s = elena_state.service.lock().unwrap();
        s.update_l2_anchor_manifest(l2_srv.manifest.clone(), Some(pw))
            .unwrap();
    }
    let (_, std_map) = load_freetaler_std_map();
    let local_id =
        create_freetaler_voucher(&anna_state, &anna_did, "80", Some(l2_srv.anchor_id), pw);
    let (bundle_id, _) =
        create_and_record_transfer_bundle(&anna_state, &elena_did, &local_id, "20", &std_map, pw);

    let dep = deposit_transfer_to_post_impl(bundle_id.clone(), Some(pw.to_string()), &anna_state)
        .await
        .unwrap();
    assert_eq!(dep.deposited_to, 1, "errors: {:?}", dep.errors);
    assert_eq!(dep.delivery_status, "deposited_may_need_review");
    assert_eq!(
        srv_b
            .post_boxes
            .lock()
            .unwrap()
            .values()
            .map(|v| v.len())
            .sum::<usize>(),
        1
    );

    // Elena polls -> Online-Green + >0% WoT auto-accepts directly into wallet, sends post_ack, receipts back!
    let elena_sync = sync_post_channels_impl(
        None,
        None,
        Some(&std_map),
        Some(pw.to_string()),
        &elena_state,
    )
    .await
    .unwrap();
    assert!(
        elena_sync.errors.is_empty(),
        "errors: {:?}",
        elena_sync.errors
    );
    let summary_dbg = get_post_inbox_summary_impl(Some(pw.to_string()), &elena_state).unwrap();
    assert_eq!(
        elena_sync.imported_payments,
        1,
        "l2_reqs={}, parked={:?}, sync={:?}",
        l2_srv
            .lock_req_count
            .load(std::sync::atomic::Ordering::SeqCst),
        summary_dbg.pending_non_contact_payments,
        elena_sync
    );
    assert_eq!(*srv_b.post_ack_count.lock().unwrap(), 1);
    assert_eq!(
        srv_a.post_boxes.lock().unwrap().values().map(|v| v.len()).sum::<usize>(),
        1,
        "Elena must deposit PostDeliveryReceipt via Anna's reply_open_token even though Anna is not Elena's contact"
    );

    let summary_elena = get_post_inbox_summary_impl(Some(pw.to_string()), &elena_state).unwrap();
    assert!(summary_elena.pending_non_contact_payments.is_empty());

    let anna_sync = sync_post_channels_impl(None, None, None, Some(pw.to_string()), &anna_state)
        .await
        .unwrap();
    assert_eq!(anna_sync.imported_receipts, 1);
    let anna_history = anna_state.get_hydrated_history().unwrap();
    let sent = anna_history
        .iter()
        .find(|r| r.direction == "sent" && r.bundle_id == bundle_id)
        .unwrap();
    assert!(
        sent.acknowledged_at.is_some_and(|ts| ts > 0),
        "Delivery receipt must set positive acknowledged_at, got {:?}",
        sent.acknowledged_at
    );
    assert!(!l2_srv.write_url.is_empty());
}

#[tokio::test]
async fn plan07_asymmetric_3hop_falls_back_to_card_open_token_on_dh_403() {
    let dir_guard = TempDirGuard(temp_test_dir("p7_asymmetric_token"));
    let pw = "StrongPassword123!";
    let (anna_state, anna_did, _srv_a, _, _, elena_state, elena_did, srv_b, _, drop_b) =
        setup_plan07_two_peers_on_separate_servers(&dir_guard.0, pw).await;

    // Elena has NO WoT path to Anna, so Anna's DH ticket is missing from Elena's ACL (403 on DH).
    // Elena's Card carries an active open_token which Anna falls back to seamlessly.
    upload_own_post_acl_for_test(&elena_state, pw).await;
    let elena_ps = load_post_state(&elena_state, Some(pw)).unwrap();
    let elena_token = super::current_post_open_token_b64(&elena_ps).unwrap();
    store_peer_card_with_sync(
        &anna_state,
        &elena_state,
        &elena_did,
        vec![drop_b],
        Some(elena_token),
        pw,
    );

    let (_, std_map) = load_freetaler_std_map();
    let local_id = create_freetaler_voucher(&anna_state, &anna_did, "50", None, pw);
    let (bundle_id, _) =
        create_and_record_transfer_bundle(&anna_state, &elena_did, &local_id, "15", &std_map, pw);

    let dep = deposit_transfer_to_post_impl(bundle_id, Some(pw.to_string()), &anna_state)
        .await
        .unwrap();
    assert_eq!(dep.deposited_to, 1, "errors: {:?}", dep.errors);
    assert!(
        *srv_b.post_deposit_count.lock().unwrap() >= 2,
        "must try DH (403) then fall back to Card open_token"
    );
    assert_eq!(
        srv_b
            .post_boxes
            .lock()
            .unwrap()
            .values()
            .map(|v| v.len())
            .sum::<usize>(),
        1
    );
}

#[tokio::test]
async fn plan07_offline_yellow_non_contact_parks_in_cache_never_auto_accepts() {
    let dir_guard = TempDirGuard(temp_test_dir("p7_offline_yellow"));
    let pw = "StrongPassword123!";
    let (anna_state, anna_did, _srv_a, _, _, elena_state, elena_did, srv_b, _, drop_b) =
        setup_plan07_two_peers_on_separate_servers(&dir_guard.0, pw).await;

    setup_3hop_wot_for_sender(&elena_state, &anna_did, pw);
    upload_own_post_acl_for_test(&anna_state, pw).await;
    upload_own_post_acl_for_test(&elena_state, pw).await;
    store_peer_card_with_sync(
        &anna_state,
        &elena_state,
        &elena_did,
        vec![drop_b],
        None,
        pw,
    );

    // Offline-only un-anchored voucher (L2 status = OfflineOnly -> Offline-Yellow).
    let (_, std_map) = load_freetaler_std_map();
    let local_id = create_freetaler_voucher(&anna_state, &anna_did, "40", None, pw);
    let (bundle_id, _) =
        create_and_record_transfer_bundle(&anna_state, &elena_did, &local_id, "12", &std_map, pw);
    let dep = deposit_transfer_to_post_impl(bundle_id, Some(pw.to_string()), &anna_state)
        .await
        .unwrap();
    assert_eq!(dep.deposited_to, 1, "errors: {:?}", dep.errors);

    let elena_sync = sync_post_channels_impl(
        None,
        None,
        Some(&std_map),
        Some(pw.to_string()),
        &elena_state,
    )
    .await
    .unwrap();
    assert_eq!(
        elena_sync.imported_payments, 0,
        "Offline-Yellow non-contact payment MUST NEVER auto-accept into wallet"
    );
    assert_eq!(*srv_b.post_ack_count.lock().unwrap(), 0);
    {
        let s = elena_state.service.lock().unwrap();
        let wallet_vouchers = s
            .with_wallet_and_identity(|w, id| w.list_vouchers(id, None, None, None))
            .unwrap();
        assert!(
            wallet_vouchers.is_empty(),
            "Elena's wallet balance must remain empty while Offline-Yellow is parked"
        );
    }
    let summary = get_post_inbox_summary_impl(Some(pw.to_string()), &elena_state).unwrap();
    assert_eq!(summary.pending_non_contact_payments.len(), 1);
    assert_eq!(
        summary.pending_non_contact_payments[0].l2_status,
        "offline_yellow"
    );
}

#[tokio::test]
async fn plan07_anti_dust_limits_non_contact_auto_accept_to_three_per_24h() {
    let dir_guard = TempDirGuard(temp_test_dir("p7_anti_dust"));
    let pw = "StrongPassword123!";
    let (anna_state, anna_did, _srv_a, _, _, elena_state, elena_did, _srv_b, _, drop_b) =
        setup_plan07_two_peers_on_separate_servers(&dir_guard.0, pw).await;

    setup_3hop_wot_for_sender(&elena_state, &anna_did, pw);
    upload_own_post_acl_for_test(&anna_state, pw).await;
    upload_own_post_acl_for_test(&elena_state, pw).await;
    store_peer_card_with_sync(
        &anna_state,
        &elena_state,
        &elena_did,
        vec![drop_b],
        None,
        pw,
    );

    let l2_srv = spawn_plan07_online_lock_server(&anna_state, 77, pw).await;
    {
        let mut s = elena_state.service.lock().unwrap();
        s.update_l2_anchor_manifest(l2_srv.manifest.clone(), Some(pw))
            .unwrap();
    }
    let (_, std_map) = load_freetaler_std_map();

    for _ in 0..3 {
        let local_id =
            create_freetaler_voucher(&anna_state, &anna_did, "20", Some(l2_srv.anchor_id), pw);
        let (bid, _) = create_and_record_transfer_bundle(
            &anna_state,
            &elena_did,
            &local_id,
            "10",
            &std_map,
            pw,
        );
        let dep = deposit_transfer_to_post_impl(bid, Some(pw.to_string()), &anna_state)
            .await
            .unwrap();
        assert_eq!(dep.deposited_to, 1);
        let sync = sync_post_channels_impl(
            None,
            None,
            Some(&std_map),
            Some(pw.to_string()),
            &elena_state,
        )
        .await
        .unwrap();
        assert_eq!(sync.imported_payments, 1);
    }

    // 4th non-contact payment within 24h must park WITHOUT consuming a live L2 check on Elena's side!
    let local_id4 =
        create_freetaler_voucher(&anna_state, &anna_did, "20", Some(l2_srv.anchor_id), pw);
    let (bid4, _) =
        create_and_record_transfer_bundle(&anna_state, &elena_did, &local_id4, "10", &std_map, pw);
    deposit_transfer_to_post_impl(bid4, Some(pw.to_string()), &anna_state)
        .await
        .unwrap();
    let l2_reqs_before_4th_poll = l2_srv
        .lock_req_count
        .load(std::sync::atomic::Ordering::SeqCst);
    let sync4 = sync_post_channels_impl(
        None,
        None,
        Some(&std_map),
        Some(pw.to_string()),
        &elena_state,
    )
    .await
    .unwrap();
    assert_eq!(sync4.imported_payments, 0);
    assert_eq!(
        l2_srv
            .lock_req_count
            .load(std::sync::atomic::Ordering::SeqCst),
        l2_reqs_before_4th_poll,
        "4th non-contact dust transfer must skip live L2 precommit"
    );
    let summary = get_post_inbox_summary_impl(Some(pw.to_string()), &elena_state).unwrap();
    assert_eq!(summary.pending_non_contact_payments.len(), 1);
}

#[tokio::test]
async fn plan07_stranger_cache_cap_12_accept_and_return_flow() {
    let dir_guard = TempDirGuard(temp_test_dir("p7_cap12_accept_return"));
    let pw = "StrongPassword123!";
    let (anna_state, anna_did, srv_a, _, _, elena_state, elena_did, srv_b, _, drop_b) =
        setup_plan07_two_peers_on_separate_servers(&dir_guard.0, pw).await;

    // Seed 10 synthetic parked entries (5 distinct senders x 2 each) + 3-hop WoT for Anna so
    // Offline-Yellow transfers from Anna fill the remaining 2 slots (12 cap) and support return!
    {
        let mut s = elena_state.service.lock().unwrap();
        let seeded: Vec<crate::state::StoredPendingNonContactPayment> = (0..10)
            .map(|idx| crate::state::StoredPendingNonContactPayment {
                msg_id: format!("seed-parked-{idx}"),
                sender_did: format!("did:key:z6MksynSender{:02}", idx / 2),
                sender_name: None,
                sender_relation: "unknown_stranger".to_string(),
                created_at: crate::sync_client::current_unix_timestamp(),
                received_at: crate::sync_client::current_unix_timestamp(),
                tag16_hex: format!("{idx:032x}"),
                source_write_url: None,
                container_b64: "AAAA".to_string(),
                reply_syncs: Vec::new(),
                reply_open_token_b64: None,
                amount_display: "1".to_string(),
                currency_label: "Taler".to_string(),
                creator_name: None,
                creator_did: anna_did.clone(),
                is_to_creator: false,
                trust_score_pct: 0,
                is_online_green_cached: false,
                l2_status: "offline_yellow".to_string(),
                standard_name: None,
                can_return: false,
            })
            .collect();
        elena_state
            .save_pending_non_contact_payments(&mut s, &seeded, Some(pw))
            .unwrap();
    }
    setup_3hop_wot_for_sender(&elena_state, &anna_did, pw);
    upload_own_post_acl_for_test(&anna_state, pw).await;
    upload_own_post_acl_for_test(&elena_state, pw).await;
    let elena_token =
        super::current_post_open_token_b64(&load_post_state(&elena_state, Some(pw)).unwrap())
            .unwrap();
    let (_, std_map) = load_freetaler_std_map();
    for _ in 0..3 {
        let local_id = create_freetaler_voucher(&anna_state, &anna_did, "20", None, pw);
        let (bid, _) = create_and_record_transfer_bundle(
            &anna_state,
            &elena_did,
            &local_id,
            "5",
            &std_map,
            pw,
        );
        let dep = deposit_transfer_to_post_with_hints_impl(
            bid,
            Some(elena_token.clone()),
            vec![drop_b.clone().into()],
            Some(pw.to_string()),
            &anna_state,
        )
        .await
        .unwrap();
        assert_eq!(dep.deposited_to, 1);
    }

    let sync_res = sync_post_channels_impl(
        None,
        None,
        Some(&std_map),
        Some(pw.to_string()),
        &elena_state,
    )
    .await
    .unwrap();
    assert_eq!(sync_res.imported_payments, 0);
    assert_eq!(sync_res.new_tolerance_payments, 0);
    assert_eq!(*srv_b.post_ack_count.lock().unwrap(), 0);
    assert_eq!(
        srv_b.post_boxes.lock().unwrap().values().map(|v| v.len()).sum::<usize>(),
        3,
        "All 3 un-acked items (including overflow over cap 12) remain on server without FIFO eviction"
    );

    let summary = get_post_inbox_summary_impl(Some(pw.to_string()), &elena_state).unwrap();
    assert_eq!(summary.pending_non_contact_payments.len(), 12);
    assert!(summary.pending_tolerance_payments.is_empty());

    // Manually accept Anna's 1st parked entry -> commits into wallet, sends post_ack, receipts via reply_open_token!
    let anna_parked: Vec<_> = summary
        .pending_non_contact_payments
        .iter()
        .filter(|p| p.sender_did == anna_did)
        .collect();
    assert_eq!(anna_parked.len(), 2);
    let accept_id = anna_parked[0].msg_id.clone();
    accept_pending_non_contact_payment_impl(
        None,
        accept_id,
        anna_did.clone(),
        false,
        Some(pw.to_string()),
        &elena_state,
    )
    .await
    .unwrap();
    assert_eq!(*srv_b.post_ack_count.lock().unwrap(), 1);
    assert_eq!(
        srv_a
            .post_boxes
            .lock()
            .unwrap()
            .values()
            .map(|v| v.len())
            .sum::<usize>(),
        1,
        "Accepting non-contact must deposit receipt back via reply_open_token"
    );

    // Manually return Anna's 2nd parked entry -> delegates to reject_and_return_delayed_bundle_impl and deposits return back!
    let return_id = anna_parked[1].msg_id.clone();
    let ret = return_pending_non_contact_payment_impl(
        None,
        return_id,
        anna_did.clone(),
        Some(pw.to_string()),
        &elena_state,
    )
    .await
    .unwrap();
    assert!(ret
        .return_bundle
        .as_ref()
        .is_some_and(|b| !b.bundle_id.is_empty()));
    assert_eq!(
        srv_a.post_boxes.lock().unwrap().values().map(|v| v.len()).sum::<usize>(),
        2,
        "Returning non-contact must deposit return bundle back to Anna's inbox via reply_open_token"
    );
    let summary_after = get_post_inbox_summary_impl(Some(pw.to_string()), &elena_state).unwrap();
    assert_eq!(summary_after.pending_non_contact_payments.len(), 10);
}

#[tokio::test]
async fn plan07_zombie_post_ack_and_seed_only_recovery() {
    let dir_guard = TempDirGuard(temp_test_dir("p7_zombie_seed_recovery"));
    let pw = "StrongPassword123!";
    let elena_state = create_test_state(setup_test_app(
        &dir_guard.0.join("elena"),
        "Elena",
        BOB_PHRASE,
        pw,
    ));
    let anna_state = create_test_state(setup_test_app(
        &dir_guard.0.join("anna"),
        "Anna",
        ALICE_PHRASE,
        pw,
    ));
    let elena_did = wallet_user_id(&elena_state);
    let anna_did = wallet_user_id(&anna_state);
    let srv_b = MockSyncServer::start("d-elena".to_string(), ADMIN_B.to_string()).await;
    let (_, elena_drop) = setup_test_sync(&srv_b, DROP_PUB_B, pw, &elena_state).await;
    save_test_contact(&elena_state, &anna_did, "Anna", Some(2), vec![], pw);
    upload_own_post_acl_for_test(&elena_state, pw).await;

    // (a) Zombie-post_ack: already locally committed msg_id re-appears on server -> acked without re-import.
    let zombie_box =
        build_charlie_handshake_box(&anna_state, &anna_did, &elena_state, &elena_did, "zombie-1");
    {
        let mut s = elena_state.service.lock().unwrap();
        let mut ps = load_post_state_with_service(&mut s, Some(pw)).unwrap();
        ps.processed_msg_ids.insert(
            super::scoped_processed_msg_key(&anna_did, "zombie-1"),
            crate::sync_client::current_unix_timestamp(),
        );
        save_post_state_with_service(&elena_state, &mut s, &ps, Some(pw)).unwrap();
    }
    srv_b
        .post_boxes
        .lock()
        .unwrap()
        .entry(elena_drop.access_pubkey.clone())
        .or_default()
        .push(zombie_box);
    let res_z = sync_post_channels_impl(None, None, None, Some(pw.to_string()), &elena_state)
        .await
        .unwrap();
    assert_eq!(res_z.new_wot_handshakes, 0);
    assert_eq!(*srv_b.post_ack_count.lock().unwrap(), 1);
    assert_eq!(
        srv_b.post_boxes.lock().unwrap()[&elena_drop.access_pubkey].len(),
        0
    );

    // (b) Seed-Only-Recovery: fresh wallet created from BOB_PHRASE opens an unread box & uploads fresh ACL!
    let (_, std_map) = load_freetaler_std_map();
    let fresh_box = {
        let anna_id = anna_state
            .service
            .lock()
            .unwrap()
            .with_wallet_and_identity(|_, id| id.clone())
            .unwrap();
        let elena_vk = elena_state
            .service
            .lock()
            .unwrap()
            .with_wallet_and_identity(|_, id| id.signing_key.verifying_key())
            .unwrap();
        let local_id = create_freetaler_voucher(&anna_state, &anna_did, "25", None, pw);
        let (_, bundle_bytes) = create_and_record_transfer_bundle(
            &anna_state,
            &elena_did,
            &local_id,
            "7",
            &std_map,
            pw,
        );
        let env = humoco_market::PostEnvelope::new_signed(
            &anna_id.signing_key,
            &anna_did,
            &elena_vk,
            "seed-rec-1",
            crate::sync_client::current_unix_timestamp(),
            Vec::new(),
            None,
            bundle_bytes,
        )
        .unwrap();
        humoco_market::seal_post_box(&anna_id.signing_key, &elena_vk, &env).unwrap()
    };
    srv_b
        .post_boxes
        .lock()
        .unwrap()
        .entry(elena_drop.access_pubkey.clone())
        .or_default()
        .push(fresh_box);
    let rec_state = create_test_state(setup_test_app(
        &dir_guard.0.join("elena_recovered"),
        "Elena",
        BOB_PHRASE,
        pw,
    ));
    let (_, rec_info) = setup_test_sync(&srv_b, DROP_PUB_B, pw, &rec_state).await;
    assert_eq!(rec_info.access_pubkey, elena_drop.access_pubkey);
    let acl_before = *srv_b.post_acl_count.lock().unwrap();
    sync_post_channels_impl(None, None, Some(&std_map), Some(pw.to_string()), &rec_state)
        .await
        .unwrap();
    assert!(
        *srv_b.post_acl_count.lock().unwrap() > acl_before,
        "Seed-only recovery must upload fresh salt ACL"
    );
    let rec_summary = get_post_inbox_summary_impl(Some(pw.to_string()), &rec_state).unwrap();
    assert_eq!(rec_summary.pending_non_contact_payments.len(), 1);
    assert_eq!(
        rec_summary.pending_non_contact_payments[0].msg_id,
        "seed-rec-1"
    );
}

#[tokio::test]
async fn plan07_mute_unmute_enforces_acl_and_qr_ps_pt_and_key_rotation() {
    let dir_guard = TempDirGuard(temp_test_dir("p7_mute_qr_rotate"));
    let pw = "StrongPassword123!";
    let (anna_state, anna_did, _srv_a, _, _, elena_state, elena_did, srv_b, _, drop_b) =
        setup_plan07_two_peers_on_separate_servers(&dir_guard.0, pw).await;

    // 1. Seed initial ACL with open_token so Anna can deposit an Offline-Yellow non-contact box.
    upload_own_post_acl_for_test(&elena_state, pw).await;
    let tok1 =
        super::current_post_open_token_b64(&load_post_state(&elena_state, Some(pw)).unwrap())
            .unwrap();
    let (_, std_map) = load_freetaler_std_map();
    let local_id1 = create_freetaler_voucher(&anna_state, &anna_did, "20", None, pw);
    let (bid1, _) =
        create_and_record_transfer_bundle(&anna_state, &elena_did, &local_id1, "10", &std_map, pw);
    let dep1 = deposit_transfer_to_post_with_hints_impl(
        bid1,
        Some(tok1.clone()),
        vec![drop_b.clone().into()],
        Some(pw.to_string()),
        &anna_state,
    )
    .await
    .unwrap();
    assert_eq!(dep1.deposited_to, 1);

    sync_post_channels_impl(
        None,
        None,
        Some(&std_map),
        Some(pw.to_string()),
        &elena_state,
    )
    .await
    .unwrap();
    let parked_id = get_post_inbox_summary_impl(Some(pw.to_string()), &elena_state)
        .unwrap()
        .pending_non_contact_payments[0]
        .msg_id
        .clone();

    // Mute sender -> immediate ACL rebuild blocks Anna's DH ticket on srv_b (403); unmute restores!
    setup_3hop_wot_for_sender(&elena_state, &anna_did, pw);
    dismiss_pending_non_contact_payment_impl(
        parked_id,
        anna_did.clone(),
        true,
        Some(pw.to_string()),
        &elena_state,
    )
    .await
    .unwrap();
    assert_eq!(*srv_b.post_ack_count.lock().unwrap(), 1);
    let local_id2 = create_freetaler_voucher(&anna_state, &anna_did, "20", None, pw);
    let (bid2, _) =
        create_and_record_transfer_bundle(&anna_state, &elena_did, &local_id2, "10", &std_map, pw);
    let dep_muted = deposit_transfer_to_post_with_hints_impl(
        bid2,
        None,
        vec![drop_b.clone().into()],
        Some(pw.to_string()),
        &anna_state,
    )
    .await
    .unwrap();
    assert_eq!(dep_muted.deposited_to, 0);
    assert!(dep_muted
        .errors
        .iter()
        .any(|e| e == "error.sync.unauthorized"));

    unmute_post_sender_impl(anna_did.clone(), Some(pw.to_string()), &elena_state)
        .await
        .unwrap();
    let local_id3 = create_freetaler_voucher(&anna_state, &anna_did, "20", None, pw);
    let (bid3, _) =
        create_and_record_transfer_bundle(&anna_state, &elena_did, &local_id3, "10", &std_map, pw);
    let dep_unmuted = deposit_transfer_to_post_with_hints_impl(
        bid3,
        None,
        vec![drop_b.clone().into()],
        Some(pw.to_string()),
        &anna_state,
    )
    .await
    .unwrap();
    assert_eq!(
        dep_unmuted.deposited_to, 1,
        "errors: {:?}",
        dep_unmuted.errors
    );

    // 2. QuickContact QR ps=/pt= within MAX_SCREEN_QR_BYTES
    {
        elena_state
            .service
            .lock()
            .unwrap()
            .unlock_session(pw, 600)
            .unwrap();
    }
    let qc = crate::commands::profile::get_my_quick_contact_impl(&elena_state, None, true).unwrap();
    assert!(qc.uri.len() <= humoco_market::MAX_SCREEN_QR_BYTES);
    assert!(qc.uri.contains("ps="));
    assert!(qc.uri.contains("pt="));
}

#[tokio::test]
async fn emergency_qr_rotation_revokes_old_token_and_enforces_cooldown() {
    let dir_guard = TempDirGuard(temp_test_dir("p7_emergency_qr_rotate"));
    let pw = "StrongPassword123!";
    let (anna_state, anna_did, _srv_a, _, _, elena_state, elena_did, srv_b, _, drop_b) =
        setup_plan07_two_peers_on_separate_servers(&dir_guard.0, pw).await;

    let before_ts = crate::sync_client::current_unix_timestamp();
    upload_own_post_acl_for_test(&elena_state, pw).await;
    let after_ts = crate::sync_client::current_unix_timestamp();
    let tok1 =
        super::current_post_open_token_b64(&load_post_state(&elena_state, Some(pw)).unwrap())
            .unwrap();
    let slot_b = drop_b.slot_id.clone().unwrap();
    let (_, std_map) = load_freetaler_std_map();

    // Fresh wallet must have created_at in range and last_rotated_at == None so immediate reset works.
    let summary_before = get_post_inbox_summary_impl(Some(pw.to_string()), &elena_state).unwrap();
    let created_before = summary_before
        .post_open_token_created_at
        .expect("fresh wallet must persist open token creation timestamp");
    assert!(
        created_before >= before_ts && created_before <= after_ts,
        "created_at={} outside [{}, {}]",
        created_before,
        before_ts,
        after_ts
    );
    assert_eq!(summary_before.post_open_token_last_rotated_at, None);

    let rot = rotate_post_open_token_impl(Some(pw.to_string()), &elena_state)
        .await
        .unwrap();
    assert!(rot.acl_synced);
    assert_ne!(tok1, rot.open_token_b64);
    let acl_after = srv_b.post_acls.lock().unwrap()[&slot_b].clone();
    assert_eq!(acl_after.open_token_hashes.len(), 1);
    assert_ne!(
        acl_after.open_token_hashes[0],
        hex::encode(humoco_market::hash_post_ticket_16(
            &humoco_market::decode_open_token_b64(&tok1).unwrap()
        ))
    );
    assert_eq!(
        acl_after.open_token_hashes[0],
        hex::encode(humoco_market::hash_post_ticket_16(
            &humoco_market::decode_open_token_b64(&rot.open_token_b64).unwrap()
        ))
    );

    let summary_after = get_post_inbox_summary_impl(Some(pw.to_string()), &elena_state).unwrap();
    assert_eq!(
        summary_after.post_open_token_created_at,
        Some(rot.updated_at)
    );
    assert_eq!(
        summary_after.post_open_token_last_rotated_at,
        Some(rot.updated_at)
    );

    // Second immediate rotation must be blocked by the 10-minute cooldown without changing token.
    let cooldown_err = rotate_post_open_token_impl(Some(pw.to_string()), &elena_state)
        .await
        .expect_err("Immediate second rotation must hit cooldown");
    let remaining_str = cooldown_err
        .message
        .strip_prefix("POST_OPEN_TOKEN_COOLDOWN:")
        .expect("Cooldown error must carry POST_OPEN_TOKEN_COOLDOWN:<secs>");
    let remaining: u64 = remaining_str.parse().unwrap();
    assert!(
        (1..=POST_OPEN_TOKEN_ROTATION_COOLDOWN_SECS).contains(&remaining),
        "unexpected remaining cooldown: {}",
        remaining
    );
    assert_eq!(
        super::current_post_open_token_b64(&load_post_state(&elena_state, Some(pw)).unwrap()),
        Some(rot.open_token_b64.clone())
    );

    // Prove old token is rejected and new token is accepted by server for an unknown sender.
    let local_id_old = create_freetaler_voucher(&anna_state, &anna_did, "20", None, pw);
    let (bid_old, _) = create_and_record_transfer_bundle(
        &anna_state,
        &elena_did,
        &local_id_old,
        "10",
        &std_map,
        pw,
    );
    let dep_old = deposit_transfer_to_post_with_hints_impl(
        bid_old,
        Some(tok1),
        vec![drop_b.clone().into()],
        Some(pw.to_string()),
        &anna_state,
    )
    .await
    .unwrap();
    assert_eq!(dep_old.deposited_to, 0);
    assert!(dep_old
        .errors
        .iter()
        .any(|e| e == "error.sync.unauthorized"));

    let local_id_new = create_freetaler_voucher(&anna_state, &anna_did, "20", None, pw);
    let (bid_new, _) = create_and_record_transfer_bundle(
        &anna_state,
        &elena_did,
        &local_id_new,
        "10",
        &std_map,
        pw,
    );
    let dep_new = deposit_transfer_to_post_with_hints_impl(
        bid_new,
        Some(rot.open_token_b64),
        vec![drop_b.into()],
        Some(pw.to_string()),
        &anna_state,
    )
    .await
    .unwrap();
    assert_eq!(dep_new.deposited_to, 1, "errors: {:?}", dep_new.errors);
}

#[tokio::test]
async fn emergency_qr_rotation_reports_offline_and_allows_clock_backward() {
    let dir_guard = TempDirGuard(temp_test_dir("p7_qr_rotate_offline_clock"));
    let pw = "StrongPassword123!";
    let state = create_test_state(setup_test_app(&dir_guard.0, "Elena", BOB_PHRASE, pw));
    let srv = MockSyncServer::start("d-elena".to_string(), ADMIN_B.to_string()).await;
    let (_write_url, _info) = setup_test_sync(&srv, DROP_PUB_B, pw, &state).await;

    // Seed a stale ACL cache entry and redirect configured sync to an unreachable port.
    let unreachable_url = "http://127.0.0.1:1/sync.php".to_string();
    {
        let mut s = state.lock_service().unwrap();
        let mut cache = StoredPostPollCache::default();
        cache
            .post_acl_hash_by_write_url
            .insert(unreachable_url.clone(), "stale".to_string());
        save_store(&mut s, STORE_POST_POLL_CACHE, &cache, Some(pw)).unwrap();
        let mut policy = state.get_or_load_security_policy(&mut s, Some(pw)).unwrap();
        for ps in &mut policy.public_syncs {
            ps.write_url = unreachable_url.clone();
            ps.read_url = unreachable_url.clone();
        }
        for ms in &mut policy.market_selected_syncs {
            ms.write_url = unreachable_url.clone();
            ms.read_url = unreachable_url.clone();
        }
        state
            .save_security_policy(&mut s, policy, Some(pw))
            .unwrap();
    }

    // Clock jumped backward: last_rotated_at is 1 hour in the future -> must NOT lock out emergency reset.
    let now_secs = crate::sync_client::current_unix_timestamp();
    let mut ps = load_post_state(&state, Some(pw)).unwrap();
    ensure_post_inbox_keys(&mut ps);
    ps.post_open_token_last_rotated_at = Some(now_secs + 3_600);
    save_post_state(&state, &ps, Some(pw)).unwrap();

    let res = rotate_post_open_token_impl(Some(pw.to_string()), &state)
        .await
        .unwrap();
    assert!(
        !res.acl_synced,
        "Unreachable postbox must report acl_synced == false"
    );
    let cache_after = {
        let mut s = state.lock_service().unwrap();
        load_post_poll_cache_with_service(&mut s, Some(pw)).unwrap()
    };
    assert!(
        cache_after.post_acl_hash_by_write_url.is_empty(),
        "ACL hash cache must be cleared so next sync retries"
    );
}

#[test]
fn post_state_3way_merge_preserves_open_token_timestamps() {
    let dir_guard = TempDirGuard(temp_test_dir("p7_merge_open_token_ts"));
    let pw = "StrongPassword123!";
    let state = create_test_state(setup_test_app(&dir_guard.0, "Elena", BOB_PHRASE, pw));

    let baseline = StoredPostState {
        post_open_token_created_at: None,
        post_open_token_last_rotated_at: Some(1_000),
        ..Default::default()
    };
    let latest = StoredPostState {
        post_open_token_created_at: Some(2_000),
        post_open_token_last_rotated_at: Some(2_500),
        ..Default::default()
    };
    let mut working = StoredPostState {
        post_open_token_created_at: None,
        post_open_token_last_rotated_at: Some(1_500),
        ..Default::default()
    };
    {
        let mut s = state.lock_service().unwrap();
        save_store(&mut s, STORE_POST_STATE, &latest, Some(pw)).unwrap();
        merge_post_state_with_service(&mut s, &baseline, &mut working, Some(pw)).unwrap();
    }
    assert_eq!(working.post_open_token_created_at, Some(2_000));
    assert_eq!(working.post_open_token_last_rotated_at, Some(2_500));
}

#[tokio::test]
async fn emergency_qr_rotation_reports_not_synced_when_no_postbox_configured() {
    let dir_guard = TempDirGuard(temp_test_dir("p7_qr_rotate_no_postbox"));
    let pw = "StrongPassword123!";
    let state = create_test_state(setup_test_app(&dir_guard.0, "Elena", BOB_PHRASE, pw));

    let res = rotate_post_open_token_impl(Some(pw.to_string()), &state)
        .await
        .unwrap();
    assert!(
        !res.acl_synced,
        "Zero configured postboxes must report acl_synced == false"
    );
}

#[tokio::test]
async fn plan07_accept_non_contact_save_as_contact_creates_new_contact() {
    let dir_guard = TempDirGuard(temp_test_dir("p7_save_as_contact"));
    let pw = "StrongPassword123!";
    let (anna_state, anna_did, _srv_a, _, _, elena_state, elena_did, _srv_b, _, drop_b) =
        setup_plan07_two_peers_on_separate_servers(&dir_guard.0, pw).await;

    upload_own_post_acl_for_test(&elena_state, pw).await;
    let tok = super::current_post_open_token_b64(&load_post_state(&elena_state, Some(pw)).unwrap())
        .unwrap();
    let (_, std_map) = load_freetaler_std_map();
    let local_id = create_freetaler_voucher(&anna_state, &anna_did, "30", None, pw);
    let (bid, _) =
        create_and_record_transfer_bundle(&anna_state, &elena_did, &local_id, "10", &std_map, pw);
    let dep = deposit_transfer_to_post_with_hints_impl(
        bid,
        Some(tok),
        vec![drop_b.into()],
        Some(pw.to_string()),
        &anna_state,
    )
    .await
    .unwrap();
    assert_eq!(dep.deposited_to, 1);

    sync_post_channels_impl(
        None,
        None,
        Some(&std_map),
        Some(pw.to_string()),
        &elena_state,
    )
    .await
    .unwrap();
    let summary = get_post_inbox_summary_impl(Some(pw.to_string()), &elena_state).unwrap();
    assert_eq!(summary.pending_non_contact_payments.len(), 1);
    assert_eq!(
        summary.pending_non_contact_payments[0].standard_name,
        "RegularTaler"
    );
    let parked_id = summary.pending_non_contact_payments[0].msg_id.clone();

    {
        let mut s = elena_state.service.lock().unwrap();
        assert!(elena_state
            .load_contacts(&mut s, Some(pw))
            .unwrap()
            .is_empty());
    }

    accept_pending_non_contact_payment_impl(
        None,
        parked_id,
        anna_did.clone(),
        true,
        Some(pw.to_string()),
        &elena_state,
    )
    .await
    .unwrap();

    let mut s = elena_state.service.lock().unwrap();
    let contacts = elena_state.load_contacts(&mut s, Some(pw)).unwrap();
    assert_eq!(contacts.len(), 1);
    assert!(are_dids_equal(&contacts[0].did, &anna_did));
    assert!(!contacts[0].syncs.is_empty());
}

#[tokio::test]
async fn plan07_non_contact_actions_scoped_by_sender_did_and_msg_id() {
    let dir_guard = TempDirGuard(temp_test_dir("p7_nc_composite_key"));
    let pw = "StrongPassword123!";
    let elena_state = create_test_state(setup_test_app(
        &dir_guard.0.join("elena"),
        "Elena",
        BOB_PHRASE,
        pw,
    ));
    let sender_a = wallet_user_id(&create_test_state(setup_test_app(
        &dir_guard.0.join("sender_a"),
        "SenderA",
        ALICE_PHRASE,
        pw,
    )));
    let sender_b = wallet_user_id(&create_test_state(setup_test_app(
        &dir_guard.0.join("sender_b"),
        "SenderB",
        BOB_PHRASE,
        pw,
    )));
    let shared_msg_id = "shared-collision-msg-1".to_string();
    let now = crate::sync_client::current_unix_timestamp();

    {
        let mut s = elena_state.service.lock().unwrap();
        let make = |idx: u8, sender: &str| crate::state::StoredPendingNonContactPayment {
            msg_id: shared_msg_id.clone(),
            sender_did: sender.to_string(),
            sender_name: None,
            sender_relation: "unknown_stranger".to_string(),
            created_at: now,
            received_at: now,
            tag16_hex: format!("{idx:032x}"),
            source_write_url: None,
            container_b64: "AAAA".to_string(),
            reply_syncs: Vec::new(),
            reply_open_token_b64: None,
            amount_display: "10".to_string(),
            currency_label: "Taler".to_string(),
            creator_name: None,
            creator_did: sender.to_string(),
            is_to_creator: false,
            trust_score_pct: 0,
            is_online_green_cached: false,
            l2_status: "offline_yellow".to_string(),
            standard_name: Some("FreeTaler".to_string()),
            can_return: false,
        };
        elena_state
            .save_pending_non_contact_payments(
                &mut s,
                &[make(1, &sender_a), make(2, &sender_b)],
                Some(pw),
            )
            .unwrap();
    }

    dismiss_pending_non_contact_payment_impl(
        shared_msg_id.clone(),
        sender_a.clone(),
        false,
        Some(pw.to_string()),
        &elena_state,
    )
    .await
    .unwrap();

    let summary = get_post_inbox_summary_impl(Some(pw.to_string()), &elena_state).unwrap();
    assert_eq!(summary.pending_non_contact_payments.len(), 1);
    assert_eq!(
        summary.pending_non_contact_payments[0].msg_id,
        shared_msg_id
    );
    assert_eq!(summary.pending_non_contact_payments[0].sender_did, sender_b);
}

#[tokio::test]
async fn plan07_non_contact_manual_accept_tolerance_zone_moves_to_review() {
    let dir_guard = TempDirGuard(temp_test_dir("p7_nc_manual_tolerance"));
    let pw = "StrongPassword123!";
    let (anna_state, anna_did, _srv_a, _, _, elena_state, elena_did, _srv_b, _, drop_b) =
        setup_plan07_two_peers_on_separate_servers(&dir_guard.0, pw).await;

    // Put Elena into recovery tolerance window started 30m in future.
    {
        struct ResetMockTime;
        impl Drop for ResetMockTime {
            fn drop(&mut self) {
                human_money_core::services::utils::set_mock_time(None);
            }
        }
        let _reset = ResetMockTime;
        human_money_core::services::utils::set_mock_time(Some(
            (Utc::now() + chrono::Duration::minutes(30))
                .to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        ));
        elena_state
            .service
            .lock()
            .unwrap()
            .reconcile_rollback_with_diagnostics(&[], None, Some(pw))
            .unwrap();
    }

    upload_own_post_acl_for_test(&elena_state, pw).await;
    let tok = super::current_post_open_token_b64(&load_post_state(&elena_state, Some(pw)).unwrap())
        .unwrap();
    let (_, std_map) = load_freetaler_std_map();
    let local_id = create_freetaler_voucher(&anna_state, &anna_did, "30", None, pw);
    let (bid, _) =
        create_and_record_transfer_bundle(&anna_state, &elena_did, &local_id, "10", &std_map, pw);
    deposit_transfer_to_post_with_hints_impl(
        bid,
        Some(tok),
        vec![drop_b.into()],
        Some(pw.to_string()),
        &anna_state,
    )
    .await
    .unwrap();

    sync_post_channels_impl(
        None,
        None,
        Some(&std_map),
        Some(pw.to_string()),
        &elena_state,
    )
    .await
    .unwrap();
    let summary = get_post_inbox_summary_impl(Some(pw.to_string()), &elena_state).unwrap();
    assert_eq!(summary.pending_non_contact_payments.len(), 1);
    let msg_id = summary.pending_non_contact_payments[0].msg_id.clone();

    // Accepting a tolerance-zone payment MUST NOT silently force-accept; moves to manual tolerance review!
    let err = accept_pending_non_contact_payment_impl(
        None,
        msg_id.clone(),
        anna_did.clone(),
        false,
        Some(pw.to_string()),
        &elena_state,
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, "error.transfer.toleranceReviewRequired");

    let summary_after = get_post_inbox_summary_impl(Some(pw.to_string()), &elena_state).unwrap();
    assert!(summary_after.pending_non_contact_payments.is_empty());
    assert_eq!(summary_after.pending_tolerance_payments.len(), 1);
    assert_eq!(summary_after.pending_tolerance_payments[0].msg_id, msg_id);
    assert_eq!(summary_after.pending_tolerance_payments[0].zone, "soft");

    let confirmed =
        confirm_pending_post_payment_impl(None, msg_id, Some(pw.to_string()), &elena_state)
            .await
            .unwrap();
    assert_eq!(confirmed.newly_committed, Some(true));
}

#[tokio::test]
async fn plan07_non_contact_3hop_auto_accept_tolerance_zone_parks_for_review() {
    let dir_guard = TempDirGuard(temp_test_dir("p7_nc_auto_tolerance"));
    let pw = "StrongPassword123!";
    let (anna_state, anna_did, srv_a, _, _, elena_state, elena_did, _srv_b, _, drop_b) =
        setup_plan07_two_peers_on_separate_servers(&dir_guard.0, pw).await;

    setup_3hop_wot_for_sender(&elena_state, &anna_did, pw);
    upload_own_post_acl_for_test(&anna_state, pw).await;
    upload_own_post_acl_for_test(&elena_state, pw).await;
    store_peer_card_with_sync(
        &anna_state,
        &elena_state,
        &elena_did,
        vec![drop_b],
        None,
        pw,
    );

    let l2_srv = spawn_plan07_online_lock_server(&anna_state, 67, pw).await;
    {
        let mut s = elena_state.service.lock().unwrap();
        s.update_l2_anchor_manifest(l2_srv.manifest.clone(), Some(pw))
            .unwrap();
    }

    // Put Elena into recovery epoch 1 started 30m in future BEFORE polling Anna's bundle.
    {
        struct ResetMockTime;
        impl Drop for ResetMockTime {
            fn drop(&mut self) {
                human_money_core::services::utils::set_mock_time(None);
            }
        }
        let _reset = ResetMockTime;
        human_money_core::services::utils::set_mock_time(Some(
            (Utc::now() + chrono::Duration::minutes(30))
                .to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        ));
        elena_state
            .service
            .lock()
            .unwrap()
            .reconcile_rollback_with_diagnostics(&[], None, Some(pw))
            .unwrap();
    }

    let (_, std_map) = load_freetaler_std_map();
    let local_id =
        create_freetaler_voucher(&anna_state, &anna_did, "80", Some(l2_srv.anchor_id), pw);
    let (bundle_id, _) =
        create_and_record_transfer_bundle(&anna_state, &elena_did, &local_id, "20", &std_map, pw);
    let dep = deposit_transfer_to_post_impl(bundle_id, Some(pw.to_string()), &anna_state)
        .await
        .unwrap();
    assert_eq!(dep.deposited_to, 1);

    let sync1 = sync_post_channels_impl(
        None,
        None,
        Some(&std_map),
        Some(pw.to_string()),
        &elena_state,
    )
    .await
    .unwrap();
    assert_eq!(sync1.imported_payments, 0);
    assert_eq!(sync1.new_tolerance_payments, 1);
    assert!(
        load_post_state(&elena_state, Some(pw))
            .unwrap()
            .outbox_entries
            .is_empty(),
        "Tolerance-parked 3-hop payment must not queue E2E receipt to sender before user confirms"
    );
    assert_eq!(
        srv_a
            .post_boxes
            .lock()
            .unwrap()
            .values()
            .map(|v| v.len())
            .sum::<usize>(),
        0,
        "Sender must not receive any E2E receipt before tolerance payment confirmation"
    );

    let summary = get_post_inbox_summary_impl(Some(pw.to_string()), &elena_state).unwrap();
    assert_eq!(summary.pending_tolerance_payments.len(), 1);
    assert_eq!(summary.pending_tolerance_payments[0].zone, "soft");

    // Re-polling while parked must deduplicate cleanly without duplicating tolerance entries.
    let sync2 = sync_post_channels_impl(
        None,
        None,
        Some(&std_map),
        Some(pw.to_string()),
        &elena_state,
    )
    .await
    .unwrap();
    assert_eq!(sync2.new_tolerance_payments, 0);
}

#[tokio::test]
async fn test_partial_non_contact_sync_hint_resolves_via_sync_info_and_rejects_invalid_url() {
    let dir_guard = TempDirGuard(temp_test_dir("partial_sync_hint_resolve"));
    let pw = "StrongPassword123!";
    let (anna_state, anna_did, _srv_a, _, _, elena_state, elena_did, srv_b, _, drop_b) =
        setup_plan07_two_peers_on_separate_servers(&dir_guard.0, pw).await;

    upload_own_post_acl_for_test(&elena_state, pw).await;
    let tok1 =
        super::current_post_open_token_b64(&load_post_state(&elena_state, Some(pw)).unwrap())
            .unwrap();
    let slot_b = drop_b.slot_id.clone().unwrap();
    let (_, std_map) = load_freetaler_std_map();

    // 1. Positive contract (A1): humoco://contact forward hint has only writeUrl + ps (slot_id),
    // with empty readUrl and dropPub; backend resolves via fetch_sync_info and deposits cleanly.
    let mut partial_hint: FrontendSyncDescriptor = drop_b.clone().into();
    partial_hint.read_url = String::new();
    partial_hint.drop_pub = String::new();
    partial_hint.slot_id = Some(slot_b.clone());

    let ok_local = create_freetaler_voucher(&anna_state, &anna_did, "20", None, pw);
    let (ok_bid, _) =
        create_and_record_transfer_bundle(&anna_state, &elena_did, &ok_local, "10", &std_map, pw);
    let ok_dep = deposit_transfer_to_post_with_hints_impl(
        ok_bid,
        Some(tok1.clone()),
        vec![partial_hint],
        Some(pw.to_string()),
        &anna_state,
    )
    .await
    .unwrap();
    assert_eq!(ok_dep.deposited_to, 1);
    assert!(
        ok_dep.errors.is_empty(),
        "resolved partial hint must deposit cleanly without unrelated errors, got {:?}",
        ok_dep.errors
    );
    assert_eq!(
        srv_b
            .post_boxes
            .lock()
            .unwrap()
            .values()
            .map(|v| v.len())
            .sum::<usize>(),
        1
    );

    // 2. Negative baseline: invalid write_url (userinfo rejected by validate_sync_url) is never dialed/deposited.
    let charlie_state = create_test_state(setup_test_app(
        &dir_guard.0.join("charlie_invalid_hint"),
        "Charlie",
        "legal winner thank year wave sausage worth useful legal winner thank yellow",
        pw,
    ));
    let charlie_did = wallet_user_id(&charlie_state);
    let mut bad_hint: FrontendSyncDescriptor = drop_b.clone().into();
    bad_hint.write_url = "https://user:pass@evil.example/sync.php".to_string();
    bad_hint.read_url = String::new();
    bad_hint.drop_pub = String::new();
    bad_hint.slot_id = Some(slot_b);

    let bad_local = create_freetaler_voucher(&anna_state, &anna_did, "20", None, pw);
    let (bad_bid, _) =
        create_and_record_transfer_bundle(&anna_state, &charlie_did, &bad_local, "5", &std_map, pw);
    let bad_dep = deposit_transfer_to_post_with_hints_impl(
        bad_bid,
        Some(tok1),
        vec![bad_hint],
        Some(pw.to_string()),
        &anna_state,
    )
    .await
    .unwrap();
    assert_eq!(bad_dep.deposited_to, 0);
    assert_eq!(
        srv_b
            .post_boxes
            .lock()
            .unwrap()
            .values()
            .map(|v| v.len())
            .sum::<usize>(),
        1
    );
}

#[tokio::test]
async fn test_outbox_error_isolation_and_inbox_poller_hides_deferred_no_recipient_address() {
    let dir_guard = TempDirGuard(temp_test_dir("outbox_err_isolation_p5"));
    let pw = "StrongPassword123!";
    let (anna_state, anna_did, _srv_a, _, _, elena_state, elena_did, srv_b, _, drop_b) =
        setup_plan07_two_peers_on_separate_servers(&dir_guard.0, pw).await;
    let bob_state = create_test_state(setup_test_app(
        &dir_guard.0.join("bob_nosync"),
        "Bob",
        "legal winner thank year wave sausage worth useful legal winner thank yellow",
        pw,
    ));
    let bob_did = wallet_user_id(&bob_state);

    upload_own_post_acl_for_test(&elena_state, pw).await;
    let elena_tok =
        super::current_post_open_token_b64(&load_post_state(&elena_state, Some(pw)).unwrap())
            .unwrap();
    let (_, std_map) = load_freetaler_std_map();

    // 1. Entry A: Bob has NO sync address -> queued in outbox, target deposit reports noRecipientAddress.
    let local_bob = create_freetaler_voucher(&anna_state, &anna_did, "30", None, pw);
    let (bid_bob, _) =
        create_and_record_transfer_bundle(&anna_state, &bob_did, &local_bob, "5", &std_map, pw);
    let dep_bob = deposit_transfer_to_post_impl(bid_bob, Some(pw.to_string()), &anna_state)
        .await
        .unwrap();
    assert_eq!(dep_bob.deposited_to, 0);
    assert!(dep_bob.queued_for_next_flush);
    assert_eq!(dep_bob.errors, vec!["error.sync.noRecipientAddress"]);

    // 2. Entry B (A4): Deposit to reachable Elena must succeed cleanly with EMPTY errors
    //    even while Entry A sits deferred in the outbox.
    let local_elena = create_freetaler_voucher(&anna_state, &anna_did, "30", None, pw);
    let (bid_elena, _) = create_and_record_transfer_bundle(
        &anna_state,
        &elena_did,
        &local_elena,
        "10",
        &std_map,
        pw,
    );
    let dep_elena = deposit_transfer_to_post_with_hints_impl(
        bid_elena,
        Some(elena_tok),
        vec![drop_b.clone().into()],
        Some(pw.to_string()),
        &anna_state,
    )
    .await
    .unwrap();
    assert_eq!(dep_elena.deposited_to, 1);
    assert!(
        dep_elena.errors.is_empty(),
        "unrelated deferred outbox entry must not leak noRecipientAddress into current deposit: {:?}",
        dep_elena.errors
    );
    assert_eq!(
        srv_b
            .post_boxes
            .lock()
            .unwrap()
            .values()
            .map(|v| v.len())
            .sum::<usize>(),
        1
    );

    // 3. Periodic PoST sync (P5): deferred Entry A stays queued, but noRecipientAddress is not surfaced in stats.errors.
    let poll_res = sync_post_channels_impl(
        None,
        None,
        Some(&std_map),
        Some(pw.to_string()),
        &anna_state,
    )
    .await
    .unwrap();
    assert!(
        poll_res.deferred_outbox_boxes >= 1,
        "deferred entry for Bob must stay queued"
    );
    assert!(
        !poll_res
            .errors
            .iter()
            .any(|e| e == "error.sync.noRecipientAddress"),
        "periodic PoST poll must suppress deferred noRecipientAddress noise, got {:?}",
        poll_res.errors
    );
}

#[tokio::test]
async fn test_partial_non_contact_sync_hint_persists_when_offline_and_reports_unreachable() {
    let dir_guard = TempDirGuard(temp_test_dir("partial_sync_hint_offline"));
    let pw = "StrongPassword123!";
    let (anna_state, anna_did, _srv_a, _, _, _elena_state, elena_did, _srv_b, _, drop_b) =
        setup_plan07_two_peers_on_separate_servers(&dir_guard.0, pw).await;
    let slot_b = drop_b.slot_id.clone().unwrap();
    let (_, std_map) = load_freetaler_std_map();

    // Closed local loopback port simulates offline / unreachable server when sending with partial hint.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let dead_port = listener.local_addr().unwrap().port();
    drop(listener);
    let dead_url = format!("http://127.0.0.1:{}/sync.php", dead_port);

    let mut offline_hint: FrontendSyncDescriptor = drop_b.clone().into();
    offline_hint.write_url = dead_url.clone();
    offline_hint.read_url = String::new();
    offline_hint.drop_pub = String::new();
    offline_hint.slot_id = Some(slot_b.clone());

    let local_id = create_freetaler_voucher(&anna_state, &anna_did, "20", None, pw);
    let (bid, _) =
        create_and_record_transfer_bundle(&anna_state, &elena_did, &local_id, "10", &std_map, pw);
    let dep = deposit_transfer_to_post_with_hints_impl(
        bid.clone(),
        Some("AAAAAAAAAAAAAAAAAAAAAA".to_string()),
        vec![offline_hint],
        Some(pw.to_string()),
        &anna_state,
    )
    .await
    .unwrap();
    assert_eq!(dep.deposited_to, 0);
    assert!(dep.queued_for_next_flush);
    assert_eq!(
        dep.errors,
        vec!["error.sync.unreachable"],
        "offline partial hint must report unreachable rather than misleading noRecipientAddress"
    );

    // Validated partial hint MUST stay persisted on outbox entry so retries retain it.
    let saved_post = load_post_state(&anna_state, Some(pw)).unwrap();
    let saved_entry = saved_post
        .outbox_entries
        .iter()
        .find(|e| e.bundle_id.as_deref() == Some(bid.as_str()))
        .expect("outbox entry must remain queued");
    assert_eq!(saved_entry.target_syncs.len(), 1);
    assert_eq!(saved_entry.target_syncs[0].write_url, dead_url);
    assert_eq!(
        saved_entry.target_syncs[0].slot_id.as_deref(),
        Some(slot_b.as_str())
    );

    // Retry without re-supplying hints still sees preserved partial hint -> error.sync.unreachable.
    let retry_dep = deposit_transfer_to_post_impl(bid, Some(pw.to_string()), &anna_state)
        .await
        .unwrap();
    assert_eq!(retry_dep.deposited_to, 0);
    assert_eq!(retry_dep.errors, vec!["error.sync.unreachable"]);
}

#[tokio::test]
async fn failed_post_ack_skips_pre_ack_etag_and_recovers_zombie_ack() {
    let dir_guard = TempDirGuard(temp_test_dir("failed_post_ack_etag_recovery"));
    let password = "TestPassword123!";
    let bob_state = create_test_state(setup_test_app(
        &dir_guard.0.join("bob"),
        "Bob",
        BOB_PHRASE,
        password,
    ));
    let charlie_state = create_test_state(setup_test_app(
        &dir_guard.0.join("charlie"),
        "Charlie",
        crate::test_support::CHARLIE_PHRASE,
        password,
    ));
    let bob_did = wallet_user_id(&bob_state);
    let charlie_did = wallet_user_id(&charlie_state);

    let srv = MockSyncServer::start("d".to_string(), ADMIN_A.to_string()).await;
    let (write_url, bob_drop) = setup_test_sync(&srv, DROP_PUB_A, password, &bob_state).await;
    let (_, charlie_drop) = setup_test_sync(&srv, DROP_PUB_A, password, &charlie_state).await;
    save_test_contact(
        &bob_state,
        &charlie_did,
        "Charlie",
        None,
        vec![make_sync_desc(
            &write_url,
            &srv,
            DROP_PUB_A,
            &charlie_drop.access_pubkey,
        )],
        password,
    );
    save_test_contact(&charlie_state, &bob_did, "Bob", None, vec![], password);
    upload_own_post_acl_for_test(&bob_state, password).await;
    upload_own_post_acl_for_test(&charlie_state, password).await;

    let hs1 = build_charlie_handshake_box(
        &charlie_state,
        &charlie_did,
        &bob_state,
        &bob_did,
        "hs-ack-1",
    );
    srv.post_boxes
        .lock()
        .unwrap()
        .entry(bob_drop.access_pubkey.clone())
        .or_default()
        .push(hs1);
    srv.fail_put_channels
        .lock()
        .unwrap()
        .insert("post_ack".to_string(), 500);

    // Poll 1: handshake imported, POST ?post_ack fails -> pre-ack ETag must NOT be cached.
    let res1 = sync_post_channels_impl(None, None, None, Some(password.to_string()), &bob_state)
        .await
        .unwrap();
    assert_eq!(res1.new_wot_handshakes, 1);
    assert!(
        res1.errors.iter().any(|e| e.contains("post_ack")),
        "expected post_ack error, got {:?}",
        res1.errors
    );
    // MockSyncServer increments post_ack_count before returning 500 -> attempt 1 failed on server.
    assert_eq!(*srv.post_ack_count.lock().unwrap(), 1);
    assert_eq!(
        srv.post_boxes
            .lock()
            .unwrap()
            .get(&bob_drop.access_pubkey)
            .map(Vec::len)
            .unwrap_or(0),
        1,
        "failed post_ack must leave hs1 on server for zombie recovery"
    );
    let pc1 = {
        let mut s = bob_state.service.lock().unwrap();
        super::load_post_poll_cache_with_service(&mut s, Some(password)).unwrap()
    };
    assert!(
        !pc1.inbox_etags_by_write_url.contains_key(&write_url),
        "failed post_ack must not leave a cached pre-ack ETag"
    );

    // Poll 2: server recovers -> must fetch 200 (not 304) and complete zombie post_ack without duplicating import.
    srv.fail_put_channels.lock().unwrap().remove("post_ack");
    let res2 = sync_post_channels_impl(None, None, None, Some(password.to_string()), &bob_state)
        .await
        .unwrap();
    assert!(res2.errors.is_empty(), "errors: {:?}", res2.errors);
    assert_eq!(res2.new_wot_handshakes, 0);
    assert_eq!(*srv.post_inbox_304_count.lock().unwrap(), 0);
    assert_eq!(*srv.post_ack_count.lock().unwrap(), 2);
    assert!(srv
        .post_boxes
        .lock()
        .unwrap()
        .get(&bob_drop.access_pubkey)
        .is_none_or(|boxes| boxes.is_empty()));
}

#[tokio::test]
async fn failed_single_post_ack_clears_cached_etag() {
    let dir_guard = TempDirGuard(temp_test_dir("failed_single_post_ack_etag"));
    let password = "TestPassword123!";
    let bob_state = create_test_state(setup_test_app(
        &dir_guard.0.join("bob"),
        "Bob",
        BOB_PHRASE,
        password,
    ));
    let srv = MockSyncServer::start("d".to_string(), ADMIN_A.to_string()).await;
    let (write_url, _) = setup_test_sync(&srv, DROP_PUB_A, password, &bob_state).await;

    let (session, sec_pol, own_fe, sync_ctx) = {
        let mut s = bob_state.service.lock().unwrap();
        let session = bob_state.session_token_for_service(&s).unwrap();
        let mut pc = super::load_post_poll_cache_with_service(&mut s, Some(password)).unwrap();
        pc.inbox_etags_by_write_url.insert(
            write_url.clone(),
            "cached-etag-before-single-ack".to_string(),
        );
        super::save_post_poll_cache_with_service(&bob_state, &mut s, &pc, Some(password)).unwrap();
        let sec_pol = bob_state
            .get_or_load_security_policy(&mut s, Some(password))
            .unwrap();
        let own_fe = crate::services::common::load_own_sync_descriptor_for_inbox_poll(
            &mut s,
            Some(password),
        );
        let sync_ctx =
            crate::services::common::SyncIdentityContext::from_service(&s, Some(password)).unwrap();
        (session, sec_pol, own_fe, sync_ctx)
    };
    srv.fail_put_channels
        .lock()
        .unwrap()
        .insert("post_ack".to_string(), 500);

    let client = crate::sync_client::create_sync_http_client();
    super::inbox_poller::send_best_effort_single_post_ack(
        &client,
        &bob_state,
        &session,
        Some(password),
        &sec_pol,
        own_fe.as_ref(),
        &sync_ctx,
        Some(&write_url),
        "00112233445566778899aabbccddeeff",
        crate::sync_client::current_unix_timestamp(),
    )
    .await;

    let pc_after = {
        let mut s = bob_state.service.lock().unwrap();
        super::load_post_poll_cache_with_service(&mut s, Some(password)).unwrap()
    };
    assert!(
        !pc_after.inbox_etags_by_write_url.contains_key(&write_url),
        "failed best-effort single post_ack must evict cached inbox ETag"
    );
}

#[tokio::test]
async fn handle_post_receipt_prunes_acked_bundle_from_outgoing_store() {
    let dir_guard = TempDirGuard(temp_test_dir("receipt_prunes_outgoing_bundle"));
    let password = "TestPassword123!";
    let fix = setup_two_party_sync_fixture(&dir_guard.0, password, Some(1), true).await;
    let alice_state = &fix.alice_state;
    let signing_ctx = load_post_signing_context(alice_state, Some(password)).unwrap();
    let alice_id = signing_ctx.identity;
    let alice_sk = signing_ctx.sync_ctx.my_ed_sk;
    let bob_did = fix.bob_did.clone();

    let bundle_id = "bundle-ack-prune-1".to_string();
    {
        let mut s = alice_state.service.lock().unwrap();
        let mut outgoing = crate::models::StoredOutgoingBundles::default();
        outgoing.bundles.insert(
            bundle_id.clone(),
            crate::models::StoredOutgoingBundle {
                bundle_id: bundle_id.clone(),
                recipient_id: bob_did.clone(),
                created_at: Utc::now().to_rfc3339(),
                bundle_bytes: vec![0x5Au8; 512],
            },
        );
        outgoing.bundles.insert(
            "bundle-other-keep".to_string(),
            crate::models::StoredOutgoingBundle {
                bundle_id: "bundle-other-keep".to_string(),
                recipient_id: bob_did.clone(),
                created_at: Utc::now().to_rfc3339(),
                bundle_bytes: vec![0x7Bu8; 128],
            },
        );
        let mut batch = crate::state::ProfileBatchCommit::new();
        batch.outgoing_bundles(outgoing);
        batch.commit(alice_state, &mut s, Some(password)).unwrap();
    }

    let receipt = humoco_market::PostDeliveryReceipt {
        acknowledged_msg_id: "msg-ack-1".to_string(),
        acknowledged_tag16_hex: "00112233445566778899aabbccddeeff".to_string(),
        bundle_id: Some(bundle_id.clone()),
        received_at: 1_750_000_000,
    };
    let receipt_bytes = serde_json::to_vec(&receipt).unwrap();
    let env = humoco_market::PostEnvelope {
        msg_id: "rcpt-msg-1".to_string(),
        sender_did: bob_did.clone(),
        recipient_did: alice_id.user_id.clone(),
        created_at: 1_750_000_000,
        reply_drops: Vec::new(),
        reply_open_token_b64: None,
        container_bytes: receipt_bytes.clone(),
        sender_sig_b64: String::new(),
    };
    let session = alice_state.begin_session_op().unwrap();
    let tag16 = [0xEEu8; 16];
    let ctx = super::handlers::PostEnvelopeContext {
        state: alice_state,
        session: &session,
        app: None,
        extra_standards: None,
        password: Some(password),
        my_identity: &alice_id,
        my_ed_sk: &alice_sk,
        own_reply_syncs: &[],
        sender_did: &bob_did,
        envelope: &env,
        tag16: &tag16,
        decrypted_bytes: &receipt_bytes,
        now_secs: 1_750_000_005,
    };
    let mut post_state = crate::state::StoredPostState::default();
    post_state
        .outbox_entries
        .push(crate::state::PostOutboxEntry {
            msg_id: "msg-ack-1".to_string(),
            recipient_did: bob_did.clone(),
            tag16_hex: "00112233445566778899aabbccddeeff".to_string(),
            bundle_id: Some(bundle_id.clone()),
            message_class: crate::state::OutboxMessageClass::ValueTransfer,
            entry: humoco_market::PostBoxEntry {
                ephemeral_pk: [0x01; 32],
                msg_nonce: [0x02; 24],
                tag16: [0x03; 16],
                ciphertext: vec![0x04; humoco_market::POST_BOX_TIERS[0]],
            },
            created_at: 1_750_000_000,
            deposited_server_count: 1,
            target_open_token_b64: None,
            target_syncs: Vec::new(),
            last_attempt_at: None,
            voucher_deadline_at: None,
            manual_received_confirmed_at: None,
            reminded_7d_at: None,
            reminded_335d_at: None,
        });
    let mut stats = super::handlers::PostDispatchStats::default();
    assert!(super::handlers::handle_post_receipt(
        &ctx,
        &mut post_state,
        &mut stats
    ));
    assert!(
        stats.errors.is_empty(),
        "unexpected errors: {:?}",
        stats.errors
    );
    assert!(post_state.outbox_entries.is_empty());

    let remaining = {
        let mut s = alice_state.service.lock().unwrap();
        crate::state::load_outgoing_bundles(&mut s, Some(password)).unwrap()
    };
    assert!(!remaining.bundles.contains_key(&bundle_id));
    assert!(remaining.bundles.contains_key("bundle-other-keep"));
}

#[tokio::test]
async fn flush_post_slots_prunes_deposited_control_entry_and_records_tombstone() {
    let dir_guard = TempDirGuard(temp_test_dir("flush_prunes_control_entry"));
    let password = "TestPassword123!";
    let fix = setup_two_party_sync_fixture(&dir_guard.0, password, Some(1), true).await;
    let alice_state = &fix.alice_state;
    let bob_pk = human_money_core::crypto::get_pubkey_from_user_id(&fix.bob_did).unwrap();

    let signing_ctx = load_post_signing_context(alice_state, Some(password)).unwrap();
    let mut post_state = load_post_state(alice_state, Some(password)).unwrap();
    enqueue_post_envelope(
        &mut post_state,
        &signing_ctx.identity.user_id,
        &signing_ctx.sync_ctx.my_ed_sk,
        &fix.bob_did,
        &bob_pk,
        "msg-ctrl-prune".to_string(),
        None,
        crate::state::OutboxMessageClass::Control,
        &signing_ctx.own_reply_syncs,
        vec![0xAA; 64],
        1_750_000_010,
    )
    .unwrap();
    let ctrl_tag_hex = post_state
        .outbox_entries
        .iter()
        .find(|e| e.msg_id == "msg-ctrl-prune")
        .unwrap()
        .tag16_hex
        .clone();
    save_post_state(alice_state, &post_state, Some(password)).unwrap();

    let session = alice_state.begin_session_op().unwrap();
    let outcome = flush_post_slots_impl(
        alice_state,
        &session,
        &mut post_state,
        None,
        &[],
        Some(password),
    )
    .await;
    assert!(
        outcome.deposited_to >= 1,
        "control entry must deposit first"
    );
    assert!(
        !post_state
            .outbox_entries
            .iter()
            .any(|e| e.msg_id == "msg-ctrl-prune"),
        "deposited Control entry must be pruned immediately"
    );
    assert!(
        post_state.pruned_outbox_tag16s.contains(&ctrl_tag_hex),
        "pruned Control entry must record its tag16 tombstone"
    );
}

#[test]
fn club_slot_discovery_supports_multi_hint_vec_roundtrip() {
    let mut cache = crate::state::StoredPostPollCache::default();
    let hints = vec![
        crate::state::StoredClubSlotHint {
            did: "carol:test".to_string(),
            descriptor: humoco_market::DropDescriptor {
                write_url: "https://pb1-new.example/sync".to_string(),
                read_url: "https://pb1-new.example/d".to_string(),
                slot_id: Some("11".repeat(32)),
                drop_pub: "aa".repeat(32),
            },
            observed_at: 200,
        },
        crate::state::StoredClubSlotHint {
            did: "carol:test".to_string(),
            descriptor: humoco_market::DropDescriptor {
                write_url: "https://pb2.example/sync".to_string(),
                read_url: "https://pb2.example/d".to_string(),
                slot_id: Some("22".repeat(32)),
                drop_pub: "bb".repeat(32),
            },
            observed_at: 100,
        },
    ];
    cache
        .club_slot_discovery
        .insert("carol:test".to_string(), hints);
    let json = serde_json::to_vec(&cache).expect("serialize poll cache");
    let decoded: crate::state::StoredPostPollCache =
        serde_json::from_slice(&json).expect("deserialize poll cache");
    assert_eq!(decoded.club_slot_discovery["carol:test"].len(), 2);
    assert_eq!(
        decoded.club_slot_discovery["carol:test"][0]
            .descriptor
            .write_url,
        "https://pb1-new.example/sync"
    );
    assert_eq!(
        decoded.club_slot_discovery["carol:test"][1]
            .descriptor
            .write_url,
        "https://pb2.example/sync"
    );
}

#[tokio::test]
async fn try_follow_post_410_relocation_accepts_valid_1hop_and_rejects_single_faults() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let client = crate::sync_client::create_sync_http_client();
    let admin_sk = ed25519_dalek::SigningKey::from_bytes(&[0x44; 32]);
    let drop_pub = hex::encode(admin_sk.verifying_key().as_bytes());
    let slot_lower = "11".repeat(32);
    let rep_server = MockSyncServer::start("d-rep".to_string(), drop_pub.clone()).await;
    let rep_write = format!("{}/sync.php", rep_server.base_url);
    let rep_read = format!("{}/d-rep", rep_server.base_url);
    let old_write = "http://127.0.0.1:1/old/sync.php".to_string();
    let old_target = humoco_market::DropDescriptor {
        write_url: old_write.clone(),
        read_url: "http://127.0.0.1:1/old/d".to_string(),
        slot_id: Some(slot_lower.clone()),
        drop_pub: drop_pub.clone(),
    };
    let sk = ed25519_dalek::SigningKey::from_bytes(&[0x33; 32]);
    let pk = sk.verifying_key();
    let open_tok = [0x01; 16];
    rep_server.post_acls.lock().unwrap().insert(
        slot_lower.clone(),
        crate::test_support::MockPostAcl {
            ticket_hashes: vec![],
            open_token_hashes: vec![hex::encode(humoco_market::hash_post_ticket_16(&open_tok))],
            salt_b64: base64::Engine::encode(
                &base64::engine::general_purpose::URL_SAFE_NO_PAD,
                [0x55u8; 16],
            ),
        },
    );
    let raw_entry = humoco_market::encode_post_box_entry(&humoco_market::PostBoxEntry {
        ephemeral_pk: [0x22; 32],
        msg_nonce: [0x33; 24],
        tag16: [0x44; 16],
        ciphertext: vec![0xAA; 4_096],
    })
    .unwrap();
    let valid_notice = crate::sync_client::sign_revocation_notice(
        &admin_sk,
        &old_write,
        1_750_000_000,
        1_750_000_000,
        Some("moved".to_string()),
        Some(crate::sync_client::SyncReplacementTarget {
            write_url: rep_write.clone(),
            read_url: rep_read.clone(),
            drop_pub: drop_pub.clone(),
        }),
    )
    .unwrap();
    // Positive baseline: valid signed notice + live replacement server succeeds in 1 hop.
    let ok = super::outbox::try_follow_post_410_relocation(
        &client,
        &old_target,
        &valid_notice,
        &slot_lower,
        Some(open_tok),
        None,
        &sk,
        &pk,
        &raw_entry,
    )
    .await;
    let (new_w, new_r, relocated_ticket_kind, _) =
        ok.expect("valid signed 1-hop 410 relocation must succeed");
    assert_eq!(new_w, rep_write);
    assert_eq!(new_r, rep_read);
    assert_eq!(relocated_ticket_kind, "open_token");

    // Fault 1: forged drop_pub on notice.
    let mut forged = valid_notice.clone();
    forged.drop_pub = "ff".repeat(32);
    assert!(super::outbox::try_follow_post_410_relocation(
        &client,
        &old_target,
        &forged,
        &slot_lower,
        Some(open_tok),
        None,
        &sk,
        &pk,
        &raw_entry
    )
    .await
    .is_none());

    // Fault 2: self-redirect to same normalized write URL.
    let mut self_redir = valid_notice.clone();
    self_redir.replacement.as_mut().unwrap().write_url = old_write.clone();
    assert!(super::outbox::try_follow_post_410_relocation(
        &client,
        &old_target,
        &self_redir,
        &slot_lower,
        Some(open_tok),
        None,
        &sk,
        &pk,
        &raw_entry
    )
    .await
    .is_none());

    // Fault 3: replacement server reports itself revoked in ?info.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let rev_port = listener.local_addr().unwrap().port();
    let rev_write = format!("http://127.0.0.1:{rev_port}/sync.php");
    let rev_read = format!("http://127.0.0.1:{rev_port}/d");
    let rev_notice_for_rep = crate::sync_client::sign_revocation_notice(
        &admin_sk,
        &rev_write,
        1_750_000_000,
        1_750_000_000,
        Some("dead".to_string()),
        None,
    )
    .unwrap();
    let info_body = serde_json::json!({
        "drop_pub": drop_pub,
        "read_url": rev_read,
        "channels": ["card", "wot", "backup", "post"],
        "revocation": rev_notice_for_rep,
    })
    .to_string();
    let rev_srv = tokio::spawn(async move {
        let (mut s, _) = listener
            .accept()
            .await
            .expect("accept revoked info request");
        let mut b = [0u8; 2048];
        let n = s.read(&mut b).await.expect("read revoked info request");
        assert!(n > 0, "expected non-empty ?info request");
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",
            info_body.len(),
            info_body
        );
        s.write_all(resp.as_bytes())
            .await
            .expect("write revoked info");
    });
    let point_to_revoked = crate::sync_client::sign_revocation_notice(
        &admin_sk,
        &old_write,
        1_750_000_000,
        1_750_000_000,
        Some("moved".to_string()),
        Some(crate::sync_client::SyncReplacementTarget {
            write_url: rev_write,
            read_url: rev_read,
            drop_pub,
        }),
    )
    .unwrap();
    assert!(super::outbox::try_follow_post_410_relocation(
        &client,
        &old_target,
        &point_to_revoked,
        &slot_lower,
        Some(open_tok),
        None,
        &sk,
        &pk,
        &raw_entry
    )
    .await
    .is_none());
    rev_srv.abort();
}

fn render_test_standard_toml(
    base_toml: &str,
    def: &human_money_core::models::voucher_standard_definition::VoucherStandardDefinition,
) -> String {
    let sig = &def.signature.as_ref().expect("signed standard").signature;
    base_toml
        .lines()
        .map(|line| {
            if line.starts_with("issuer_id = ") {
                format!("issuer_id = \"{}\"", def.immutable.identity.issuer_id)
            } else if line.starts_with("uuid = ") {
                format!("uuid = \"{}\"", def.immutable.identity.uuid)
            } else if line.starts_with("unit = ") {
                format!("unit = \"{}\"", def.immutable.blueprint.unit)
            } else if line.starts_with("test_only = ") {
                format!("test_only = {}", def.immutable.features.test_only)
            } else if line.starts_with("revision = ") {
                format!("revision = {}", def.mutable.revision)
            } else if line.starts_with("signature = ") {
                format!("signature = \"{}\"", sig)
            } else {
                line.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[tokio::test]
async fn incoming_contact_payment_standard_hash_mismatch_surfaces_banner_and_acks_without_retry_loop(
) {
    let dir_guard = TempDirGuard(temp_test_dir("post_std_hash_mismatch"));
    let password = "TestPassword123!";
    let fix = setup_two_party_sync_fixture(&dir_guard.0, password, Some(2), true).await;

    let base_toml = human_money_core::BUILTIN_FREETALER_V1_TOML;
    let (base_def, base_hash) =
        human_money_core::models::voucher_standard_definition::VoucherStandardDefinition::from_toml(
            base_toml,
        )
        .unwrap();
    let (stale_def, stale_hash) =
        human_money_core::test_utils::create_custom_standard(&base_def, |s| {
            s.immutable.blueprint.unit = "OldTaler".to_string();
        });
    assert_eq!(
        stale_def.immutable.identity.uuid,
        base_def.immutable.identity.uuid
    );
    assert_ne!(stale_hash, base_hash);
    let stale_toml = render_test_standard_toml(base_toml, &stale_def);
    let mut alice_std_map = HashMap::new();
    alice_std_map.insert(
        stale_def.immutable.identity.uuid.clone(),
        stale_toml.clone(),
    );

    let local_id = {
        let mut s = fix.alice_state.service.lock().unwrap();
        let voucher = s
            .create_new_voucher(
                &stale_toml,
                human_money_core::NewVoucherData {
                    creator_profile: human_money_core::models::profile::PublicProfile {
                        id: Some(fix.alice_did.clone()),
                        first_name: Some("Alice".to_string()),
                        ..Default::default()
                    },
                    nominal_value: human_money_core::models::voucher::ValueDefinition {
                        amount: "25".to_string(),
                        unit: "OldTaler".to_string(),
                        ..Default::default()
                    },
                    validity_duration: Some("P1M".to_string()),
                    non_redeemable_test_voucher: true,
                    collateral: None,
                    layer2_anchor: None,
                    required_signatures: std::collections::BTreeMap::new(),
                },
                Some(password),
            )
            .unwrap();
        human_money_core::Wallet::calculate_local_instance_id(&voucher, &fix.alice_did).unwrap()
    };

    let bundle_res = crate::services::transfer_service::create_transfer_bundle_impl(
        None,
        fix.bob_did.clone(),
        vec![crate::models::FrontendSourceTransfer {
            local_instance_id: local_id,
            amount_to_send: "10".to_string(),
        }],
        Some("Old standard test".to_string()),
        Some("Alice".to_string()),
        alice_std_map,
        Some(false),
        Some(false),
        None,
        Some(password.to_string()),
        &fix.alice_state,
    )
    .await
    .unwrap();

    let dep_res = deposit_transfer_to_post_impl(
        bundle_res.bundle_id,
        Some(password.to_string()),
        &fix.alice_state,
    )
    .await
    .unwrap();
    assert!(
        dep_res.recipient_deposited_to >= 1 || dep_res.deposited_to >= 1,
        "Deposit must succeed: {:?}",
        dep_res
    );

    let bob_sync1 =
        sync_post_channels_impl(None, None, None, Some(password.to_string()), &fix.bob_state)
            .await
            .unwrap();
    assert_eq!(bob_sync1.imported_payments, 0);
    assert_eq!(bob_sync1.new_unsupported_messages, 1);
    assert!(
        bob_sync1.errors.is_empty(),
        "standard mismatch must surface as unsupported banner item, not offline sync error: {:?}",
        bob_sync1.errors
    );

    let summary = get_post_inbox_summary_impl(Some(password.to_string()), &fix.bob_state).unwrap();
    assert_eq!(summary.unsupported_messages.len(), 1);
    assert_eq!(
        summary.unsupported_messages[0].payload_type,
        "payment_standard_mismatch"
    );
    assert_eq!(summary.unsupported_messages[0].sender_did, fix.alice_did);
    assert!(
        fix.server_b
            .post_boxes
            .lock()
            .unwrap()
            .values()
            .all(|v| v.is_empty()),
        "standard mismatch message must be ACKed and deleted off Postbox"
    );

    // Server box must be ACKed so subsequent polls do not enter a 90-day retry loop.
    let bob_sync2 =
        sync_post_channels_impl(None, None, None, Some(password.to_string()), &fix.bob_state)
            .await
            .unwrap();
    assert_eq!(bob_sync2.imported_payments, 0);
    assert_eq!(bob_sync2.new_unsupported_messages, 0);
    assert!(bob_sync2.errors.is_empty());
}

#[tokio::test]
async fn incoming_contact_payment_missing_standard_retries_and_imports_once_installed() {
    let dir_guard = TempDirGuard(temp_test_dir("post_std_not_found_retry"));
    let password = "TestPassword123!";
    let fix = setup_two_party_sync_fixture(&dir_guard.0, password, Some(2), true).await;

    let base_toml = human_money_core::BUILTIN_FREETALER_V1_TOML;
    let (base_def, _) =
        human_money_core::models::voucher_standard_definition::VoucherStandardDefinition::from_toml(
            base_toml,
        )
        .unwrap();
    let custom_uuid = "99999999-8888-4777-8666-555555555555";
    let (custom_def, _) = human_money_core::test_utils::create_custom_standard(&base_def, |s| {
        s.immutable.identity.uuid = custom_uuid.to_string();
        s.immutable.blueprint.unit = "CustomTaler".to_string();
    });
    let custom_toml = render_test_standard_toml(base_toml, &custom_def);
    let mut custom_std_map = HashMap::new();
    custom_std_map.insert(custom_uuid.to_string(), custom_toml.clone());

    let local_id = {
        let mut s = fix.alice_state.service.lock().unwrap();
        let voucher = s
            .create_new_voucher(
                &custom_toml,
                human_money_core::NewVoucherData {
                    creator_profile: human_money_core::models::profile::PublicProfile {
                        id: Some(fix.alice_did.clone()),
                        first_name: Some("Alice".to_string()),
                        ..Default::default()
                    },
                    nominal_value: human_money_core::models::voucher::ValueDefinition {
                        amount: "20".to_string(),
                        unit: "CustomTaler".to_string(),
                        ..Default::default()
                    },
                    validity_duration: Some("P1M".to_string()),
                    non_redeemable_test_voucher: true,
                    collateral: None,
                    layer2_anchor: None,
                    required_signatures: std::collections::BTreeMap::new(),
                },
                Some(password),
            )
            .unwrap();
        human_money_core::Wallet::calculate_local_instance_id(&voucher, &fix.alice_did).unwrap()
    };

    let bundle_res = crate::services::transfer_service::create_transfer_bundle_impl(
        None,
        fix.bob_did.clone(),
        vec![crate::models::FrontendSourceTransfer {
            local_instance_id: local_id,
            amount_to_send: "10".to_string(),
        }],
        Some("Missing standard retry test".to_string()),
        Some("Alice".to_string()),
        custom_std_map.clone(),
        Some(false),
        Some(false),
        None,
        Some(password.to_string()),
        &fix.alice_state,
    )
    .await
    .unwrap();

    let dep_res = deposit_transfer_to_post_impl(
        bundle_res.bundle_id,
        Some(password.to_string()),
        &fix.alice_state,
    )
    .await
    .unwrap();
    assert!(
        dep_res.recipient_deposited_to >= 1 || dep_res.deposited_to >= 1,
        "Deposit must succeed: {:?}",
        dep_res
    );

    // Poll 1: missing standard -> RetryLater, stays un-ACKed on server, NOT pushed to unsupported_messages
    let bob_sync1 =
        sync_post_channels_impl(None, None, None, Some(password.to_string()), &fix.bob_state)
            .await
            .unwrap();
    assert_eq!(bob_sync1.imported_payments, 0);
    assert_eq!(bob_sync1.new_unsupported_messages, 0);
    assert!(
        !bob_sync1.errors.is_empty()
            && bob_sync1
                .errors
                .iter()
                .any(|e| e.contains(custom_uuid) || e.to_ascii_lowercase().contains("standard")),
        "missing standard must report a retryable standard error: {:?}",
        bob_sync1.errors
    );
    let summary1 = get_post_inbox_summary_impl(Some(password.to_string()), &fix.bob_state).unwrap();
    assert!(summary1.unsupported_messages.is_empty());

    // Poll 2: once missing standard is installed/provided, payment auto-imports cleanly
    let bob_sync2 = sync_post_channels_impl(
        None,
        None,
        Some(&custom_std_map),
        Some(password.to_string()),
        &fix.bob_state,
    )
    .await
    .unwrap();
    assert_eq!(bob_sync2.imported_payments, 1, "bob_sync2: {:?}", bob_sync2);
    assert_eq!(bob_sync2.new_unsupported_messages, 0);
    assert!(bob_sync2.errors.is_empty());
}

#[test]
fn format_error_preview_masks_did_key_and_drop_data_dir() {
    let raw = vec![
        "Peer did:key:z6MkhaXgBZDvotDkL5257faiztiGiC2QtKLGpbnnEGta2doK failed at https://box.example/d-0123abcd9876/inbox".to_string(),
    ];
    let preview = super::format_error_preview(&raw, 3, 240);
    assert!(
        preview.contains("did:key:…ta2doK"),
        "DID must keep only redacted tail: {preview}"
    );
    assert!(
        !preview.contains("z6MkhaXgBZDvotDkL5257faiztiGiC2QtKLGpbnnEGta2doK"),
        "full DID must be scrubbed: {preview}"
    );
    assert!(
        preview.contains("/d-***"),
        "drop data dir hex path must be redacted: {preview}"
    );
    assert!(
        !preview.contains("0123abcd9876"),
        "raw drop data dir hex must be scrubbed: {preview}"
    );
}

#[tokio::test]
async fn incoming_non_contact_payment_standard_hash_mismatch_surfaces_banner_and_acks() {
    let dir_guard = TempDirGuard(temp_test_dir("nc_std_hash_mismatch"));
    let pw = "StrongPassword123!";
    let (anna_state, anna_did, _srv_a, _, _, elena_state, elena_did, srv_b, _, drop_b) =
        setup_plan07_two_peers_on_separate_servers(&dir_guard.0, pw).await;
    setup_3hop_wot_for_sender(&elena_state, &anna_did, pw);
    upload_own_post_acl_for_test(&anna_state, pw).await;
    upload_own_post_acl_for_test(&elena_state, pw).await;
    store_peer_card_with_sync(
        &anna_state,
        &elena_state,
        &elena_did,
        vec![drop_b],
        None,
        pw,
    );

    let l2_srv = spawn_plan07_online_lock_server(&anna_state, 68, pw).await;
    {
        let mut s = elena_state.service.lock().unwrap();
        s.update_l2_anchor_manifest(l2_srv.manifest.clone(), Some(pw))
            .unwrap();
    }

    let base_toml = human_money_core::BUILTIN_FREETALER_V1_TOML;
    let (base_def, _) =
        human_money_core::models::voucher_standard_definition::VoucherStandardDefinition::from_toml(
            base_toml,
        )
        .unwrap();
    let (stale_def, _) = human_money_core::test_utils::create_custom_standard(&base_def, |s| {
        s.immutable.blueprint.unit = "OldNcTaler".to_string();
    });
    let stale_toml = render_test_standard_toml(base_toml, &stale_def);
    let mut anna_std_map = HashMap::new();
    anna_std_map.insert(
        stale_def.immutable.identity.uuid.clone(),
        stale_toml.clone(),
    );

    let local_id = {
        let mut s = anna_state.service.lock().unwrap();
        let voucher = s
            .create_new_voucher(
                &stale_toml,
                human_money_core::NewVoucherData {
                    creator_profile: human_money_core::models::profile::PublicProfile {
                        id: Some(anna_did.clone()),
                        first_name: Some("Anna".to_string()),
                        ..Default::default()
                    },
                    nominal_value: human_money_core::models::voucher::ValueDefinition {
                        amount: "25".to_string(),
                        unit: "OldNcTaler".to_string(),
                        ..Default::default()
                    },
                    validity_duration: Some("P1M".to_string()),
                    non_redeemable_test_voucher: true,
                    collateral: None,
                    layer2_anchor: Some(l2_srv.anchor_id),
                    required_signatures: std::collections::BTreeMap::new(),
                },
                Some(pw),
            )
            .unwrap();
        human_money_core::Wallet::calculate_local_instance_id(&voucher, &anna_did).unwrap()
    };

    let bundle_res = crate::services::transfer_service::create_transfer_bundle_impl(
        None,
        elena_did.clone(),
        vec![crate::models::FrontendSourceTransfer {
            local_instance_id: local_id,
            amount_to_send: "10".to_string(),
        }],
        Some("Old nc standard test".to_string()),
        Some("Anna".to_string()),
        anna_std_map,
        Some(false),
        Some(false),
        None,
        Some(pw.to_string()),
        &anna_state,
    )
    .await
    .unwrap();
    let dep =
        deposit_transfer_to_post_impl(bundle_res.bundle_id, Some(pw.to_string()), &anna_state)
            .await
            .unwrap();
    assert_eq!(dep.deposited_to, 1);

    let sync1 = sync_post_channels_impl(None, None, None, Some(pw.to_string()), &elena_state)
        .await
        .unwrap();
    assert_eq!(sync1.imported_payments, 0);
    assert_eq!(
        sync1.new_unsupported_messages,
        1,
        "sync1={sync1:?} l2_reqs={} boxes_left={} summary={:?}",
        l2_srv
            .lock_req_count
            .load(std::sync::atomic::Ordering::SeqCst),
        srv_b
            .post_boxes
            .lock()
            .unwrap()
            .values()
            .map(|v| v.len())
            .sum::<usize>(),
        get_post_inbox_summary_impl(Some(pw.to_string()), &elena_state)
            .unwrap()
            .pending_non_contact_payments
            .len()
    );
    let summary = get_post_inbox_summary_impl(Some(pw.to_string()), &elena_state).unwrap();
    assert_eq!(summary.unsupported_messages.len(), 1);
    assert_eq!(
        summary.unsupported_messages[0].payload_type,
        "payment_standard_mismatch"
    );
    assert!(
        srv_b
            .post_boxes
            .lock()
            .unwrap()
            .values()
            .all(|v| v.is_empty()),
        "non-contact standard mismatch must be ACKed off Postbox"
    );
}

#[test]
fn todo_0118_sent_sign_request_cache_roundtrip_and_channel_validation() {
    let dir = TempDirGuard(crate::test_support::temp_test_dir("sent_sign_req_cache"));
    let pw = "TestPassword123!";
    let mut alice_svc =
        crate::test_support::setup_test_app(&dir.0, "Alice", crate::test_support::ALICE_PHRASE, pw);
    alice_svc.unlock_session(pw, 600).unwrap();
    let bob_did = human_money_core::test_utils::ACTORS.bob.user_id.to_string();
    let alice_state = crate::test_support::create_test_state(alice_svc);

    // Invalid channel is rejected with exact error message
    let bad = super::record_sent_sign_request_impl("voucher-1", &bob_did, "sms", Some(pw), &alice_state);
    assert_eq!(
        bad.unwrap_err().message,
        "Invalid signing request channel"
    );

    // Positive baseline: empty before any send
    assert!(super::get_sent_sign_requests_impl("voucher-1", &alice_state).unwrap().is_empty());

    // File export recorded, then overwritten cleanly by postbox send for same (voucher, recipient)
    super::record_sent_sign_request_impl("voucher-1", &bob_did, "file", Some(pw), &alice_state)
        .unwrap();
    let first = super::get_sent_sign_requests_impl("voucher-1", &alice_state).unwrap();
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].channel, "file");
    assert_eq!(first[0].recipient_did, bob_did);

    super::record_sent_sign_request_impl("voucher-1", &bob_did, "postbox", Some(pw), &alice_state)
        .unwrap();
    let updated = super::get_sent_sign_requests_impl("voucher-1", &alice_state).unwrap();
    assert_eq!(updated.len(), 1);
    assert_eq!(updated[0].channel, "postbox");

    // Oversized voucher_id is rejected on write and returns empty on read
    let too_long = "x".repeat(129);
    let len_err = super::record_sent_sign_request_impl(&too_long, &bob_did, "file", Some(pw), &alice_state);
    assert_eq!(len_err.unwrap_err().message, "Invalid voucher ID");
    assert!(super::get_sent_sign_requests_impl(&too_long, &alice_state).unwrap().is_empty());

    // Isolated per voucher_id
    assert!(super::get_sent_sign_requests_impl("voucher-other", &alice_state).unwrap().is_empty());
}

#[test]
fn open_sent_sign_requests_live_filter_delete_and_draft_tombstone() {
    let dir = TempDirGuard(crate::test_support::temp_test_dir("open_sent_sign_req"));
    let pw = "TestPassword123!";
    let mut alice_svc =
        crate::test_support::setup_test_app(&dir.0, "Alice", crate::test_support::ALICE_PHRASE, pw);
    alice_svc.unlock_session(pw, 600).unwrap();
    let bob_did = human_money_core::test_utils::ACTORS.bob.user_id.to_string();
    let carol_did = human_money_core::test_utils::ACTORS.guarantor1.user_id.to_string();

    let std_toml = human_money_core::BUILTIN_MINUTO_V1_TOML;
    let new_data = human_money_core::NewVoucherData {
        validity_duration: Some("P3Y".to_string()),
        non_redeemable_test_voucher: true,
        nominal_value: human_money_core::models::voucher::ValueDefinition {
            amount: "100".to_string(),
            unit: "Minuten".to_string(),
            abbreviation: Some("Min".to_string()),
            description: None,
        },
        collateral: None,
        creator_profile: human_money_core::models::profile::PublicProfile {
            gender: Some("2".to_string()),
            first_name: Some("Alice".to_string()),
            last_name: Some("Example".to_string()),
            ..Default::default()
        },
        layer2_anchor: None,
        required_signatures: std::collections::BTreeMap::new(),
    };
    let created = alice_svc
        .create_new_voucher(std_toml, new_data, Some(pw))
        .expect("incomplete Minuto draft must be created");
    let draft_vid = created.voucher_id.clone();
    let draft_lid = alice_svc
        .with_wallet(|w| {
            w.voucher_store
                .vouchers
                .values()
                .find(|inst| inst.voucher.voucher_id == draft_vid)
                .map(|inst| inst.local_instance_id.clone())
                .expect("created draft must exist in voucher_store")
        })
        .unwrap();
    let alice_state = crate::test_support::create_test_state(alice_svc);

    // Record requests for Bob and Carol + one unrelated voucher_id that is NOT an Incomplete voucher
    super::record_sent_sign_request_impl(&draft_vid, &bob_did, "postbox", Some(pw), &alice_state)
        .unwrap();
    super::record_sent_sign_request_impl(&draft_vid, &carol_did, "file", Some(pw), &alice_state)
        .unwrap();
    super::record_sent_sign_request_impl("non-existent-vid", &bob_did, "postbox", Some(pw), &alice_state)
        .unwrap();

    // Live filter shows only the two entries belonging to the open Incomplete draft
    let open = super::get_all_open_sent_sign_requests_impl(&alice_state).unwrap();
    assert_eq!(open.len(), 2);
    assert!(open.iter().all(|r| r.voucher_id == draft_vid && r.local_instance_id == draft_lid));

    // Deleting one recipient leaves the other intact
    super::delete_sent_sign_request_impl(&draft_vid, &bob_did, Some(pw), &alice_state).unwrap();
    let after_del = super::get_all_open_sent_sign_requests_impl(&alice_state).unwrap();
    assert_eq!(after_del.len(), 1);
    assert_eq!(after_del[0].recipient_did, carol_did);

    // Failed delete of missing local_instance_id must leave sent_sign_requests and tombstones intact
    let fail_del = crate::commands::vouchers::delete_incomplete_voucher_impl(
        "does-not-exist",
        Some(pw),
        &alice_state,
    );
    assert!(
        fail_del
            .unwrap_err()
            .message
            .contains("Cannot delete circulating, endorsed, quarantined, or foreign voucher")
    );
    assert_eq!(
        super::get_all_open_sent_sign_requests_impl(&alice_state)
            .unwrap()
            .len(),
        1
    );
    {
        let mut s = alice_state.service.lock().unwrap();
        assert!(!super::is_deleted_draft_voucher_id(&mut s, &draft_vid, Some(pw)));
    }

    // Deleting the draft clears its sent_sign_requests AND records a tombstone only for its voucher_id
    crate::commands::vouchers::delete_incomplete_voucher_impl(&draft_lid, Some(pw), &alice_state)
        .expect("own unused draft must delete cleanly");
    assert!(
        super::get_all_open_sent_sign_requests_impl(&alice_state)
            .unwrap()
            .is_empty()
    );
    assert!(
        super::get_sent_sign_requests_impl(&draft_vid, &alice_state)
            .unwrap()
            .is_empty()
    );
    {
        let mut s = alice_state.service.lock().unwrap();
        assert!(super::is_deleted_draft_voucher_id(&mut s, &draft_vid, Some(pw)));
        assert!(!super::is_deleted_draft_voucher_id(&mut s, "other-unknown-vid", Some(pw)));
    }
}

fn store_own_private_sync_admin(
    state: &AppState,
    server: &MockSyncServer,
    drop_pub: &str,
    pw: &str,
) {
    let write_url = format!("{}/sync.php", server.base_url);
    let read_url = format!("{}/{}", server.base_url, server.data_dir);
    let mut s = state.service.lock().unwrap();
    let admin = crate::state::StoredSyncAdmin {
        descriptor: humoco_market::DropDescriptor {
            write_url,
            read_url,
            drop_pub: drop_pub.to_string(),
            slot_id: None,
        },
        sync_index: 0,
        data_dir: server.data_dir.clone(),
        max_members: 50,
        max_total_storage_mb: 100,
        max_user_storage_mb: 10,
        policies: std::collections::BTreeMap::new(),
        allow: Vec::new(),
        last_members_hash: std::collections::BTreeMap::new(),
        revocation: None,
        relocation: None,
    };
    crate::state::save_store(&mut s, crate::state::STORE_SYNC_ADMIN, &Some(admin), Some(pw))
        .unwrap();
}

fn import_signed_wot_edge(
    host_state: &AppState,
    issuer_state: &AppState,
    target_did: &str,
    trust_level: u8,
    pw: &str,
) {
    let (issuer_sk, issuer_did) = {
        let s = issuer_state.service.lock().unwrap();
        s.with_wallet_and_identity(|_, id| (id.signing_key.clone(), id.user_id.clone()))
            .unwrap()
    };
    let jwt = build_signed_wot_list_for_peer(&issuer_sk, &issuer_did, target_did, trust_level);
    let can_issuer = crate::state::canonicalize_did(&issuer_did).unwrap();
    let now = crate::sync_client::current_unix_timestamp();
    let mut s = host_state.service.lock().unwrap();
    let mut reg = host_state.get_or_load_wot_register(&mut s, Some(pw)).unwrap();
    reg.import_sync_package(
        &humoco_wot::WotSyncPackage {
            format_version: 1,
            lists: vec![jwt],
            server_equivocations: Vec::new(),
            hmnn_server_equivocations: Vec::new(),
        },
        Some(&can_issuer),
        now,
    )
    .unwrap();
    host_state.save_wot_register(&mut s, &reg, Some(pw)).unwrap();
}

#[tokio::test]
async fn postbox_update_first_postbox_updates_contact_and_enables_return_delivery() {
    let dir = TempDirGuard(temp_test_dir("pbupd_first_postbox"));
    let pw = "pw-pbupd-1";
    let mut alice_svc = setup_test_app(&dir.0.join("alice"), "Alice", ALICE_PHRASE, pw);
    let mut bob_svc = setup_test_app(&dir.0.join("bob"), "Bob", BOB_PHRASE, pw);
    alice_svc.unlock_session(pw, 3600).unwrap();
    bob_svc.unlock_session(pw, 3600).unwrap();
    let alice_state = create_test_state(alice_svc);
    let bob_state = create_test_state(bob_svc);
    let alice_did = wallet_user_id(&alice_state);
    let bob_did = wallet_user_id(&bob_state);

    let server_a = MockSyncServer::start("d-alice".to_string(), ADMIN_A.to_string()).await;
    let server_b = MockSyncServer::start("d-bob".to_string(), ADMIN_B.to_string()).await;
    let (alice_write, alice_saved) = setup_test_sync(&server_a, DROP_PUB_A, pw, &alice_state).await;
    let alice_sync_desc =
        make_sync_desc(&alice_write, &server_a, DROP_PUB_A, &alice_saved.access_pubkey);

    // Alice saves Bob WITHOUT any postbox URL; Bob already knows Alice's server_a.
    save_test_contact(&alice_state, &bob_did, "Bob", Some(1), vec![], pw);
    // Alice syncs once so her post_acl on server_a includes Bob's personal DH ticket.
    let alice_init = sync_post_channels_impl(None, None, None, Some(pw.to_string()), &alice_state)
        .await
        .unwrap();
    assert!(alice_init.errors.is_empty(), "alice init errors: {:?}", alice_init.errors);
    save_test_contact(
        &bob_state,
        &alice_did,
        "Alice",
        Some(1),
        vec![alice_sync_desc],
        pw,
    );

    // Baseline: Alice cannot send to Bob yet (no recipient address).
    let baseline_err = start_message_thread_via_post_impl(
        bob_did.clone(),
        FrontendThreadContext::Direct,
        "Hello before postbox".to_string(),
        vec![],
        Some(pw.to_string()),
        &alice_state,
    )
    .await
    .unwrap_err();
    assert_eq!(baseline_err.code, "error.post.recipientUnreachable");
    assert!(
        baseline_err.message.contains("error.sync.noRecipientAddress"),
        "expected noRecipientAddress before Bob has a postbox, got {}",
        baseline_err.message
    );

    // Bob configures his FIRST postbox (server_b) and runs normal post sync (single gatekeeper).
    let (bob_write, bob_saved) = setup_test_sync(&server_b, DROP_PUB_B, pw, &bob_state).await;
    let bob_sync = sync_post_channels_impl(None, None, None, Some(pw.to_string()), &bob_state)
        .await
        .unwrap();
    assert!(
        bob_sync.uploaded_to >= 1,
        "Bob must flush silent postbox_update_v1 to Alice's server_a"
    );

    // Alice polls her inbox: receives Bob's update silently (zero popups/handshakes).
    let alice_sync = sync_post_channels_impl(None, None, None, Some(pw.to_string()), &alice_state)
        .await
        .unwrap();
    assert_eq!(alice_sync.updated_contact_syncs, 1);
    assert_eq!(alice_sync.new_wot_handshakes, 0);
    assert_eq!(alice_sync.new_message_threads, 0);
    assert_eq!(alice_sync.new_thread_messages, 0);
    assert_eq!(alice_sync.new_unsupported_messages, 0);

    // Alice's address book now carries Bob's server_b WITH a valid 64-hex slot_id.
    let bob_entry = {
        let mut s = alice_state.service.lock().unwrap();
        alice_state
            .load_contacts(&mut s, Some(pw))
            .unwrap()
            .into_iter()
            .find(|c| c.did == bob_did)
            .unwrap()
    };
    assert_eq!(bob_entry.syncs.len(), 1);
    assert_eq!(
        normalize_sync_url(&bob_entry.syncs[0].write_url),
        normalize_sync_url(&bob_write)
    );
    assert_eq!(
        bob_entry.syncs[0].slot_id.as_deref(),
        Some(bob_saved.access_pubkey.as_str())
    );

    // Return delivery Alice -> Bob now succeeds via server_b (ACL was uploaded before announce).
    let msg_thread = start_message_thread_via_post_impl(
        bob_did.clone(),
        FrontendThreadContext::Direct,
        "Welcome online!".to_string(),
        vec![],
        Some(pw.to_string()),
        &alice_state,
    )
    .await
    .unwrap();
    assert_eq!(msg_thread.counterparty_did, bob_did);

    let bob_recv = sync_post_channels_impl(None, None, None, Some(pw.to_string()), &bob_state)
        .await
        .unwrap();
    assert_eq!(bob_recv.new_message_threads, 1);
}

#[tokio::test]
async fn postbox_update_private_own_server_reply_drops_include_slot_id() {
    let dir = TempDirGuard(temp_test_dir("pbupd_private_slot"));
    let pw = "pw-pbupd-priv";
    let mut alice_svc = setup_test_app(&dir.0.join("alice"), "Alice", ALICE_PHRASE, pw);
    let mut bob_svc = setup_test_app(&dir.0.join("bob"), "Bob", BOB_PHRASE, pw);
    alice_svc.unlock_session(pw, 3600).unwrap();
    bob_svc.unlock_session(pw, 3600).unwrap();
    let alice_state = create_test_state(alice_svc);
    let bob_state = create_test_state(bob_svc);
    let alice_did = wallet_user_id(&alice_state);
    let bob_did = wallet_user_id(&bob_state);

    let server_a = MockSyncServer::start("d-alice".to_string(), ADMIN_A.to_string()).await;
    let server_b = MockSyncServer::start("d-bob".to_string(), ADMIN_B.to_string()).await;
    let (alice_write, alice_saved) = setup_test_sync(&server_a, DROP_PUB_A, pw, &alice_state).await;
    let alice_sync_desc =
        make_sync_desc(&alice_write, &server_a, DROP_PUB_A, &alice_saved.access_pubkey);

    // Bob uses a private/own server whose stored descriptor has slot_id == None.
    store_own_private_sync_admin(&bob_state, &server_b, DROP_PUB_B, pw);
    let expected_bob_slot = {
        let mut s = bob_state.service.lock().unwrap();
        let ctx = crate::services::common::SyncIdentityContext::from_service(&mut s, Some(pw))
            .unwrap();
        let desc = humoco_market::DropDescriptor {
            write_url: format!("{}/sync.php", server_b.base_url),
            read_url: format!("{}/{}", server_b.base_url, server_b.data_dir),
            drop_pub: DROP_PUB_B.to_string(),
            slot_id: None,
        };
        crate::services::common::DropChannelSigner::from_identity(&ctx, &desc)
            .derive_slot_pubkey()
            .unwrap()
    };

    // Assert Knot 1 invariant directly: collect_own_reply_syncs always resolves private slot_id.
    {
        let mut s = bob_state.service.lock().unwrap();
        let ctx = crate::services::common::SyncIdentityContext::from_service(&mut s, Some(pw))
            .unwrap();
        let policy = bob_state
            .get_or_load_security_policy(&mut s, Some(pw))
            .unwrap();
        let own =
            crate::services::common::load_active_own_sync_descriptor(&bob_state, &mut s, Some(pw));
        let replies = super::collect_own_reply_syncs(&ctx, &policy, own.as_ref());
        assert_eq!(replies.len(), 1);
        assert_eq!(
            replies[0].slot_id.as_deref(),
            Some(expected_bob_slot.as_str()),
            "private own server reply_drops must include derived 64-hex slot_id"
        );
    }

    // Alice knows Bob without syncs; Bob sends initial WoT handshake.
    save_test_contact(&alice_state, &bob_did, "Bob", Some(1), vec![], pw);
    let alice_init = sync_post_channels_impl(None, None, None, Some(pw.to_string()), &alice_state)
        .await
        .unwrap();
    assert!(alice_init.errors.is_empty(), "alice init errors: {:?}", alice_init.errors);
    save_test_contact(
        &bob_state,
        &alice_did,
        "Alice",
        Some(1),
        vec![alice_sync_desc],
        pw,
    );
    let hs_res = send_wot_handshake_via_post_impl(
        alice_did.clone(),
        1,
        false,
        Some(pw.to_string()),
        &bob_state,
    )
    .await
    .unwrap();
    assert!(hs_res.recipient_deposited_to >= 1);

    // Alice processes Bob's handshake and learns Bob's private server WITH derived slot_id.
    let alice_poll = sync_post_channels_impl(None, None, None, Some(pw.to_string()), &alice_state)
        .await
        .unwrap();
    assert_eq!(alice_poll.updated_contact_syncs, 1);

    let bob_in_alice = {
        let mut s = alice_state.service.lock().unwrap();
        alice_state
            .load_contacts(&mut s, Some(pw))
            .unwrap()
            .into_iter()
            .find(|c| c.did == bob_did)
            .unwrap()
    };
    assert_eq!(bob_in_alice.syncs.len(), 1);
    assert_eq!(
        bob_in_alice.syncs[0].slot_id.as_deref(),
        Some(expected_bob_slot.as_str())
    );
}

#[tokio::test]
async fn postbox_update_per_contact_dedup_new_contact_acl_gate_and_move() {
    let dir = TempDirGuard(temp_test_dir("pbupd_dedup_acl_move"));
    let pw = "pw-pbupd-dedup";
    let mut alice_svc = setup_test_app(&dir.0.join("alice"), "Alice", ALICE_PHRASE, pw);
    let mut bob_svc = setup_test_app(&dir.0.join("bob"), "Bob", BOB_PHRASE, pw);
    let mut charlie_svc = setup_test_app(
        &dir.0.join("charlie"),
        "Charlie",
        crate::test_support::CHARLIE_PHRASE,
        pw,
    );
    alice_svc.unlock_session(pw, 3600).unwrap();
    bob_svc.unlock_session(pw, 3600).unwrap();
    charlie_svc.unlock_session(pw, 3600).unwrap();
    let alice_state = create_test_state(alice_svc);
    let bob_state = create_test_state(bob_svc);
    let charlie_state = create_test_state(charlie_svc);
    let alice_did = wallet_user_id(&alice_state);
    let bob_did = wallet_user_id(&bob_state);
    let charlie_did = wallet_user_id(&charlie_state);

    let server_a = MockSyncServer::start("d-alice".to_string(), ADMIN_A.to_string()).await;
    let server_b = MockSyncServer::start("d-bob".to_string(), ADMIN_B.to_string()).await;
    let server_c = MockSyncServer::start(
        "d-charlie".to_string(),
        "c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3".to_string(),
    )
    .await;
    let (alice_write, alice_saved) = setup_test_sync(&server_a, DROP_PUB_A, pw, &alice_state).await;
    let (charlie_write, charlie_saved) =
        setup_test_sync(&server_c, "c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3", pw, &charlie_state).await;
    let alice_desc =
        make_sync_desc(&alice_write, &server_a, DROP_PUB_A, &alice_saved.access_pubkey);
    let charlie_desc = make_sync_desc(
        &charlie_write,
        &server_c,
        "c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3",
        &charlie_saved.access_pubkey,
    );

    save_test_contact(&alice_state, &bob_did, "Bob", Some(1), vec![], pw);
    let alice_init = sync_post_channels_impl(None, None, None, Some(pw.to_string()), &alice_state)
        .await
        .unwrap();
    assert!(alice_init.errors.is_empty(), "alice init errors: {:?}", alice_init.errors);
    save_test_contact(&charlie_state, &bob_did, "Bob", Some(1), vec![], pw);
    let charlie_init =
        sync_post_channels_impl(None, None, None, Some(pw.to_string()), &charlie_state)
            .await
            .unwrap();
    assert!(charlie_init.errors.is_empty(), "charlie init errors: {:?}", charlie_init.errors);
    save_test_contact(&bob_state, &alice_did, "Alice", Some(1), vec![alice_desc], pw);

    let (_bob_write, _bob_saved) = setup_test_sync(&server_b, DROP_PUB_B, pw, &bob_state).await;
    {
        let session = bob_state.begin_session_op().unwrap();
        let signing_ctx =
            super::load_post_signing_context_for_session(&bob_state, &session, Some(pw)).unwrap();
        let mut ps = load_post_state(&bob_state, Some(pw)).unwrap();
        let empty_cache = crate::state::StoredPostPollCache::default();
        let enq = super::postbox_update::reconcile_own_postbox_announcements(
            &bob_state,
            &session,
            &signing_ctx,
            &empty_cache,
            &mut ps,
            crate::sync_client::current_unix_timestamp(),
            Some(pw),
        );
        assert_eq!(enq, 0, "must not announce endpoint before its post_acl is confirmed");
        assert!(ps.announced_own_syncs_hash_by_did.is_empty());
    }

    // 2. Normal sync uploads ACL, announces once to Alice, and flushes.
    let r1 = sync_post_channels_impl(None, None, None, Some(pw.to_string()), &bob_state)
        .await
        .unwrap();
    assert_eq!(r1.uploaded_to, 1);

    // Second sync with unchanged endpoints must enqueue 0 new updates (no noise).
    let r2 = sync_post_channels_impl(None, None, None, Some(pw.to_string()), &bob_state)
        .await
        .unwrap();
    assert_eq!(r2.uploaded_to, 0);

    // 3. Adding a NEW contact (trust_level: None) while Bob already has a postbox MUST still notify Charlie.
    save_test_contact(
        &bob_state,
        &charlie_did,
        "Charlie",
        None,
        vec![charlie_desc],
        pw,
    );
    let r3 = sync_post_channels_impl(None, None, None, Some(pw.to_string()), &bob_state)
        .await
        .unwrap();
    assert_eq!(
        r3.uploaded_to, 1,
        "new contact without trust_level must receive exactly 1 postbox update"
    );

    // 4. Replacing unsent pbupd- on endpoint change: two rapid calls before flush leave only 1 entry for Alice.
    let now = crate::sync_client::current_unix_timestamp();
    let session = bob_state.begin_session_op().unwrap();
    let signing_ctx =
        super::load_post_signing_context_for_session(&bob_state, &session, Some(pw)).unwrap();
    let mut ps = load_post_state(&bob_state, Some(pw)).unwrap();
    let mut poll_cache = {
        let mut s = bob_state.service.lock().unwrap();
        super::load_post_poll_cache_with_service(&mut s, Some(pw)).unwrap()
    };
    let norm_c = normalize_sync_url(&charlie_write);
    poll_cache
        .post_acl_hash_by_write_url
        .insert(norm_c, "hash-c".to_string());
    let mut ctx_moved = super::PostSigningContext {
        identity: signing_ctx.identity.clone(),
        sync_ctx: crate::services::common::SyncIdentityContext {
            my_did: signing_ctx.sync_ctx.my_did.clone(),
            my_ed_sk: signing_ctx.sync_ctx.my_ed_sk.clone(),
            master_seed: signing_ctx.sync_ctx.master_seed,
        },
        own_reply_syncs: vec![make_sync_desc(
            &charlie_write,
            &server_c,
            "c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3",
            &charlie_saved.access_pubkey,
        )],
    };
    super::postbox_update::reconcile_own_postbox_announcements(
        &bob_state,
        &session,
        &ctx_moved,
        &poll_cache,
        &mut ps,
        now + 1,
        Some(pw),
    );
    ctx_moved.own_reply_syncs[0].write_url = format!("{}/moved/sync.php", server_c.base_url);
    poll_cache.post_acl_hash_by_write_url.insert(
        normalize_sync_url(&ctx_moved.own_reply_syncs[0].write_url),
        "hash-c2".to_string(),
    );
    super::postbox_update::reconcile_own_postbox_announcements(
        &bob_state,
        &session,
        &ctx_moved,
        &poll_cache,
        &mut ps,
        now + 2,
        Some(pw),
    );
    let alice_pbupds = ps
        .outbox_entries
        .iter()
        .filter(|e| {
            are_dids_equal(&e.recipient_did, &alice_did)
                && e.msg_id
                    .starts_with(super::postbox_update::POSTBOX_UPDATE_DIRECT_PREFIX)
        })
        .count();
    assert_eq!(
        alice_pbupds, 1,
        "newer unsent pbupd- must replace older unsent pbupd- for the same recipient"
    );
}

#[tokio::test]
async fn postbox_update_move_puts_newer_endpoint_first() {
    let dir = TempDirGuard(temp_test_dir("pbupd_move_first"));
    let pw = "pw-pbupd-move";
    let mut alice_svc = setup_test_app(&dir.0.join("alice"), "Alice", ALICE_PHRASE, pw);
    let mut bob_svc = setup_test_app(&dir.0.join("bob"), "Bob", BOB_PHRASE, pw);
    alice_svc.unlock_session(pw, 3600).unwrap();
    bob_svc.unlock_session(pw, 3600).unwrap();
    let alice_state = create_test_state(alice_svc);
    let bob_state = create_test_state(bob_svc);
    let alice_did = wallet_user_id(&alice_state);
    let bob_did = wallet_user_id(&bob_state);

    let old_desc = FrontendSyncDescriptor {
        write_url: "https://old-bob.example/sync.php".to_string(),
        read_url: "https://old-bob.example/d".to_string(),
        slot_id: Some(crate::test_support::test_ed25519_pub_hex(0x21)),
        drop_pub: crate::test_support::test_ed25519_pub_hex(0x2b),
        status: "active".to_string(),
        ..Default::default()
    };
    save_test_contact(&alice_state, &bob_did, "Bob", Some(1), vec![old_desc], pw);

    let now_move = crate::sync_client::current_unix_timestamp();
    let (bob_sk, bob_did_real) = {
        let s = bob_state.service.lock().unwrap();
        s.with_wallet_and_identity(|_, id| (id.signing_key.clone(), id.user_id.clone()))
            .unwrap()
    };
    let moved_notice = humoco_market::sign_postbox_notice(
        &bob_did_real,
        &bob_sk,
        vec![humoco_market::DropDescriptor {
            write_url: "https://new-bob.example/sync.php".to_string(),
            read_url: "https://new-bob.example/d".to_string(),
            drop_pub: crate::test_support::test_ed25519_pub_hex(0x2b),
            slot_id: Some(crate::test_support::test_ed25519_pub_hex(0x22)),
        }],
        now_move,
        now_move + 3600,
    )
    .unwrap();
    let payload_bytes = serde_json::to_vec(&humoco_market::PostboxUpdateEnvelope {
        relayed: false,
        notice: moved_notice,
    })
    .unwrap();
    let env = humoco_market::PostEnvelope::new_signed(
        &bob_sk,
        &bob_did_real,
        &human_money_core::crypto::get_pubkey_from_user_id(&alice_did).unwrap(),
        "pbupd-move-test".to_string(),
        now_move,
        vec![],
        None,
        payload_bytes.clone(),
    )
    .unwrap();
    let session_a = alice_state.begin_session_op().unwrap();
    let signing_a =
        super::load_post_signing_context_for_session(&alice_state, &session_a, Some(pw)).unwrap();
    let mut ps_a = load_post_state(&alice_state, Some(pw)).unwrap();
    let mut stats = super::handlers::PostDispatchStats::default();
    let ctx = super::handlers::PostEnvelopeContext {
        state: &alice_state,
        session: &session_a,
        app: None,
        extra_standards: None,
        password: Some(pw),
        my_identity: &signing_a.identity,
        my_ed_sk: &signing_a.sync_ctx.my_ed_sk,
        own_reply_syncs: &signing_a.own_reply_syncs,
        sender_did: &bob_did_real,
        envelope: &env,
        tag16: &[7u8; 16],
        decrypted_bytes: &payload_bytes,
        now_secs: now_move,
    };
    assert_eq!(
        super::postbox_update::handle_postbox_update(&ctx, &mut ps_a, &mut stats),
        super::handlers::PostDispatchOutcome::Handled
    );
    assert_eq!(stats.updated_contact_syncs, 1);
    let bob_after = {
        let mut s = alice_state.service.lock().unwrap();
        alice_state
            .load_contacts(&mut s, Some(pw))
            .unwrap()
            .into_iter()
            .find(|c| c.did == bob_did)
            .unwrap()
    };
    assert_eq!(
        normalize_sync_url(&bob_after.syncs[0].write_url),
        "https://new-bob.example/sync.php",
        "newer postbox endpoint must move to syncs[0]"
    );
}

#[tokio::test]
async fn postbox_update_triangle_1hop_relay_mutual_wot() {
    let dir = TempDirGuard(temp_test_dir("pbupd_triangle_relay"));
    let pw = "pw-pbupd-tri";
    let mut alice_svc = setup_test_app(&dir.0.join("alice"), "Alice", ALICE_PHRASE, pw);
    let mut bob_svc = setup_test_app(&dir.0.join("bob"), "Bob", BOB_PHRASE, pw);
    let mut charlie_svc = setup_test_app(
        &dir.0.join("charlie"),
        "Charlie",
        crate::test_support::CHARLIE_PHRASE,
        pw,
    );
    alice_svc.unlock_session(pw, 3600).unwrap();
    bob_svc.unlock_session(pw, 3600).unwrap();
    charlie_svc.unlock_session(pw, 3600).unwrap();
    let alice_state = create_test_state(alice_svc);
    let bob_state = create_test_state(bob_svc);
    let charlie_state = create_test_state(charlie_svc);
    let alice_did = wallet_user_id(&alice_state);
    let bob_did = wallet_user_id(&bob_state);
    let charlie_did = wallet_user_id(&charlie_state);

    let server_a = MockSyncServer::start("d-alice".to_string(), ADMIN_A.to_string()).await;
    let server_b = MockSyncServer::start("d-bob".to_string(), ADMIN_B.to_string()).await;
    let drop_c = "c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3";
    let server_c = MockSyncServer::start("d-charlie".to_string(), drop_c.to_string()).await;
    let (alice_write, alice_saved) = setup_test_sync(&server_a, DROP_PUB_A, pw, &alice_state).await;
    let (charlie_write, charlie_saved) =
        setup_test_sync(&server_c, drop_c, pw, &charlie_state).await;
    let alice_desc =
        make_sync_desc(&alice_write, &server_a, DROP_PUB_A, &alice_saved.access_pubkey);
    let charlie_desc =
        make_sync_desc(&charlie_write, &server_c, drop_c, &charlie_saved.access_pubkey);

    // Upload initial post_acls for Alice and Charlie before cross-linking syncs.
    save_test_contact(&alice_state, &bob_did, "Bob", Some(1), vec![], pw);
    save_test_contact(&alice_state, &charlie_did, "Charlie", Some(1), vec![], pw);
    save_test_contact(&charlie_state, &alice_did, "Alice", Some(1), vec![], pw);
    save_test_contact(&charlie_state, &bob_did, "Bob", Some(1), vec![], pw);

    // Mutual WoT in Charlie's register: Alice -> Bob AND Bob -> Alice.
    // Bob also trusts Alice locally (without knowing Alice's postbox URL), so Bob's post_acl accepts Alice.
    save_test_contact(&bob_state, &alice_did, "Alice", Some(2), vec![], pw);
    import_signed_wot_edge(&charlie_state, &alice_state, &bob_did, 2, pw);
    import_signed_wot_edge(&charlie_state, &bob_state, &alice_did, 2, pw);

    let alice_init = sync_post_channels_impl(None, None, None, Some(pw.to_string()), &alice_state)
        .await
        .unwrap();
    assert!(alice_init.errors.is_empty(), "alice init errors: {:?}", alice_init.errors);
    let charlie_init =
        sync_post_channels_impl(None, None, None, Some(pw.to_string()), &charlie_state)
            .await
            .unwrap();
    assert!(charlie_init.errors.is_empty(), "charlie init errors: {:?}", charlie_init.errors);

    // Now link Alice<->Charlie postboxes (already ACL-ready), while Bob knows ONLY Charlie.
    save_test_contact(
        &alice_state,
        &charlie_did,
        "Charlie",
        Some(1),
        vec![charlie_desc.clone()],
        pw,
    );
    save_test_contact(&bob_state, &charlie_did, "Charlie", Some(1), vec![charlie_desc], pw);
    save_test_contact(&charlie_state, &alice_did, "Alice", Some(1), vec![alice_desc], pw);

    // Let Alice and Charlie exchange their own direct postbox notices first, so the
    // subsequent relay check isolates Bob's 1-hop relayed notice cleanly.
    let charlie_warmup =
        sync_post_channels_impl(None, None, None, Some(pw.to_string()), &charlie_state)
            .await
            .unwrap();
    assert_eq!(charlie_warmup.uploaded_to, 1);
    let alice_warmup =
        sync_post_channels_impl(None, None, None, Some(pw.to_string()), &alice_state)
            .await
            .unwrap();
    assert_eq!(alice_warmup.uploaded_to, 1);
    let charlie_after_alice =
        sync_post_channels_impl(None, None, None, Some(pw.to_string()), &charlie_state)
            .await
            .unwrap();
    assert_eq!(charlie_after_alice.uploaded_to, 0);

    // Bob sets up server_b and sends direct notice ONLY to Charlie.
    let (bob_write, bob_saved) = setup_test_sync(&server_b, DROP_PUB_B, pw, &bob_state).await;
    let bob_sync = sync_post_channels_impl(None, None, None, Some(pw.to_string()), &bob_state)
        .await
        .unwrap();
    assert_eq!(bob_sync.uploaded_to, 1);

    // Charlie receives Bob's direct notice (relayed=false), updates Bob, AND relays 1-hop to Alice!
    let charlie_sync =
        sync_post_channels_impl(None, None, None, Some(pw.to_string()), &charlie_state)
            .await
            .unwrap();
    assert_eq!(charlie_sync.updated_contact_syncs, 1);
    assert_eq!(
        charlie_sync.uploaded_to, 1,
        "Charlie must relay Bob's notice to mutually trusted Alice"
    );

    // Alice receives the relayed notice (relayed=true), updates Bob, and MUST NOT re-relay!
    let alice_sync = sync_post_channels_impl(None, None, None, Some(pw.to_string()), &alice_state)
        .await
        .unwrap();
    assert_eq!(alice_sync.updated_contact_syncs, 1);
    assert_eq!(alice_sync.new_wot_handshakes, 0);
    assert_eq!(alice_sync.uploaded_to, 0, "Alice must NEVER re-relay a relayed notice");

    let bob_in_alice = {
        let mut s = alice_state.service.lock().unwrap();
        alice_state
            .load_contacts(&mut s, Some(pw))
            .unwrap()
            .into_iter()
            .find(|c| c.did == bob_did)
            .unwrap()
    };
    assert_eq!(bob_in_alice.syncs.len(), 1);
    assert_eq!(
        normalize_sync_url(&bob_in_alice.syncs[0].write_url),
        normalize_sync_url(&bob_write)
    );
    assert_eq!(
        bob_in_alice.syncs[0].slot_id.as_deref(),
        Some(bob_saved.access_pubkey.as_str())
    );

    // End-to-end proof: Alice -> Bob message now arrives on Bob's server_b!
    let send_thread = start_message_thread_via_post_impl(
        bob_did.clone(),
        FrontendThreadContext::Direct,
        "Found you via Charlie!".to_string(),
        vec![],
        Some(pw.to_string()),
        &alice_state,
    )
    .await
    .unwrap();
    assert_eq!(send_thread.counterparty_did, bob_did);
    let bob_recv = sync_post_channels_impl(None, None, None, Some(pw.to_string()), &bob_state)
        .await
        .unwrap();
    assert_eq!(bob_recv.new_message_threads, 1);
}

#[tokio::test]
async fn postbox_update_triangle_one_way_wot_does_not_relay() {
    let dir = TempDirGuard(temp_test_dir("pbupd_oneway_privacy"));
    let pw = "pw-pbupd-priv-tri";
    let mut alice_svc = setup_test_app(&dir.0.join("alice"), "Alice", ALICE_PHRASE, pw);
    let mut bob_svc = setup_test_app(&dir.0.join("bob"), "Bob", BOB_PHRASE, pw);
    let mut charlie_svc = setup_test_app(
        &dir.0.join("charlie"),
        "Charlie",
        crate::test_support::CHARLIE_PHRASE,
        pw,
    );
    alice_svc.unlock_session(pw, 3600).unwrap();
    bob_svc.unlock_session(pw, 3600).unwrap();
    charlie_svc.unlock_session(pw, 3600).unwrap();
    let alice_state = create_test_state(alice_svc);
    let bob_state = create_test_state(bob_svc);
    let charlie_state = create_test_state(charlie_svc);
    let alice_did = wallet_user_id(&alice_state);
    let bob_did = wallet_user_id(&bob_state);
    let charlie_did = wallet_user_id(&charlie_state);

    let server_a = MockSyncServer::start("d-alice".to_string(), ADMIN_A.to_string()).await;
    let server_b = MockSyncServer::start("d-bob".to_string(), ADMIN_B.to_string()).await;
    let drop_c = "c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3";
    let server_c = MockSyncServer::start("d-charlie".to_string(), drop_c.to_string()).await;
    let (alice_write, alice_saved) = setup_test_sync(&server_a, DROP_PUB_A, pw, &alice_state).await;
    let (charlie_write, charlie_saved) =
        setup_test_sync(&server_c, drop_c, pw, &charlie_state).await;
    let alice_desc =
        make_sync_desc(&alice_write, &server_a, DROP_PUB_A, &alice_saved.access_pubkey);
    let charlie_desc =
        make_sync_desc(&charlie_write, &server_c, drop_c, &charlie_saved.access_pubkey);

    // Upload initial post_acls for Alice and Charlie before linking their sync URLs.
    save_test_contact(&alice_state, &bob_did, "Bob", Some(1), vec![], pw);
    save_test_contact(&charlie_state, &alice_did, "Alice", Some(1), vec![], pw);
    save_test_contact(&charlie_state, &bob_did, "Bob", Some(1), vec![], pw);

    // One-way WoT ONLY: Alice -> Bob, but Bob does NOT trust Alice!
    import_signed_wot_edge(&charlie_state, &alice_state, &bob_did, 2, pw);

    let alice_init = sync_post_channels_impl(None, None, None, Some(pw.to_string()), &alice_state)
        .await
        .unwrap();
    assert!(alice_init.errors.is_empty(), "alice init errors: {:?}", alice_init.errors);
    let charlie_init =
        sync_post_channels_impl(None, None, None, Some(pw.to_string()), &charlie_state)
            .await
            .unwrap();
    assert!(charlie_init.errors.is_empty(), "charlie init errors: {:?}", charlie_init.errors);

    save_test_contact(&bob_state, &charlie_did, "Charlie", Some(1), vec![charlie_desc], pw);
    save_test_contact(&charlie_state, &alice_did, "Alice", Some(1), vec![alice_desc], pw);

    let (bob_oneway_write, _bob_oneway_saved) =
        setup_test_sync(&server_b, DROP_PUB_B, pw, &bob_state).await;
    assert!(!bob_oneway_write.is_empty());
    let bob_sync = sync_post_channels_impl(None, None, None, Some(pw.to_string()), &bob_state)
        .await
        .unwrap();
    assert_eq!(bob_sync.uploaded_to, 1);

    let charlie_sync =
        sync_post_channels_impl(None, None, None, Some(pw.to_string()), &charlie_state)
            .await
            .unwrap();
    assert_eq!(charlie_sync.updated_contact_syncs, 1);
    assert_eq!(
        charlie_sync.uploaded_to, 0,
        "Charlie MUST NOT relay Bob's address when WoT trust is only one-way"
    );
    let charlie_ps = load_post_state(&charlie_state, Some(pw)).unwrap();
    assert!(
        charlie_ps.outbox_entries.iter().all(|e| {
            !e.msg_id
                .starts_with(super::postbox_update::POSTBOX_UPDATE_RELAY_PREFIX)
        }),
        "Charlie MUST NOT enqueue any pbrel- relay entry for one-way WoT"
    );
    assert!(
        server_a
            .post_boxes
            .lock()
            .unwrap()
            .values()
            .all(Vec::is_empty),
        "Alice's postbox MUST receive nothing from Charlie for one-way WoT"
    );

    let alice_sync = sync_post_channels_impl(None, None, None, Some(pw.to_string()), &alice_state)
        .await
        .unwrap();
    assert_eq!(alice_sync.updated_contact_syncs, 0);
}

#[tokio::test]
async fn postbox_update_rejects_stranger_and_tampered_sig() {
    let dir = TempDirGuard(temp_test_dir("pbupd_sec_stranger_sig"));
    let pw = "pw-pbupd-sec1";
    let mut alice_svc = setup_test_app(&dir.0.join("alice"), "Alice", ALICE_PHRASE, pw);
    let mut bob_svc = setup_test_app(&dir.0.join("bob"), "Bob", BOB_PHRASE, pw);
    let mut charlie_svc = setup_test_app(
        &dir.0.join("charlie"),
        "Charlie",
        crate::test_support::CHARLIE_PHRASE,
        pw,
    );
    alice_svc.unlock_session(pw, 3600).unwrap();
    bob_svc.unlock_session(pw, 3600).unwrap();
    charlie_svc.unlock_session(pw, 3600).unwrap();
    let alice_state = create_test_state(alice_svc);
    let bob_state = create_test_state(bob_svc);
    let charlie_state = create_test_state(charlie_svc);
    let alice_did = wallet_user_id(&alice_state);
    let bob_did = wallet_user_id(&bob_state);
    let charlie_did = wallet_user_id(&charlie_state);

    let bob_sk = bob_state
        .service
        .lock()
        .unwrap()
        .with_wallet_and_identity(|_, id| id.signing_key.clone())
        .unwrap();
    let charlie_sk = charlie_state
        .service
        .lock()
        .unwrap()
        .with_wallet_and_identity(|_, id| id.signing_key.clone())
        .unwrap();
    let alice_pk = human_money_core::crypto::get_pubkey_from_user_id(&alice_did).unwrap();

    save_test_contact(&alice_state, &bob_did, "Bob", Some(1), vec![], pw);
    save_test_contact(&alice_state, &charlie_did, "Charlie", Some(1), vec![], pw);

    let now = crate::sync_client::current_unix_timestamp();
    let valid_drop = humoco_market::DropDescriptor {
        write_url: "https://bob.example/sync.php".to_string(),
        read_url: "https://bob.example/d".to_string(),
        drop_pub: DROP_PUB_B.to_string(),
        slot_id: Some(hex::encode([0x22u8; 32])),
    };
    let good_notice = humoco_market::sign_postbox_notice(
        &bob_did,
        &bob_sk,
        vec![valid_drop],
        now,
        now + 3600,
    )
    .unwrap();
    let good_bytes = serde_json::to_vec(&humoco_market::PostboxUpdateEnvelope {
        relayed: true,
        notice: good_notice.clone(),
    })
    .unwrap();
    let env = humoco_market::PostEnvelope::new_signed(
        &charlie_sk,
        &charlie_did,
        &alice_pk,
        "pbrel-test-1".to_string(),
        now,
        vec![],
        None,
        good_bytes.clone(),
    )
    .unwrap();
    let session_a = alice_state.begin_session_op().unwrap();
    let signing_a =
        super::load_post_signing_context_for_session(&alice_state, &session_a, Some(pw)).unwrap();
    let mut ps_a = load_post_state(&alice_state, Some(pw)).unwrap();
    let mut baseline_a = ps_a.clone();
    let payload_type = human_money_core::models::secure_container::PayloadType::Generic(
        humoco_market::PAYLOAD_POSTBOX_UPDATE_V1.to_string(),
    );

    let mut stats_stranger = super::handlers::PostDispatchStats::default();
    let mut discard_cache = Vec::new();
    let mut discard_dirty = false;
    let stranger_ctx = super::handlers::PostEnvelopeContext {
        state: &alice_state,
        session: &session_a,
        app: None,
        extra_standards: None,
        password: Some(pw),
        my_identity: &signing_a.identity,
        my_ed_sk: &signing_a.sync_ctx.my_ed_sk,
        own_reply_syncs: &signing_a.own_reply_syncs,
        sender_did: &charlie_did,
        envelope: &env,
        tag16: &[1u8; 16],
        decrypted_bytes: &good_bytes,
        now_secs: now,
    };
    let out_stranger = super::handlers::dispatch_post_payload_with_routing(
        &stranger_ctx,
        &payload_type,
        super::handlers::SenderTrustClass::UnknownStranger,
        "",
        true,
        &mut ps_a,
        &mut baseline_a,
        &mut stats_stranger,
        &mut discard_cache,
        &mut discard_dirty,
    )
    .await;
    assert_eq!(
        out_stranger,
        super::handlers::PostDispatchOutcome::DiscardedAndAck
    );
    assert_eq!(stats_stranger.updated_contact_syncs, 0);

    let mut bad_notice = good_notice;
    bad_notice.drops[0].write_url = "https://evil.example/sync.php".to_string();
    let bad_bytes = serde_json::to_vec(&humoco_market::PostboxUpdateEnvelope {
        relayed: true,
        notice: bad_notice,
    })
    .unwrap();
    let mut stats_bad = super::handlers::PostDispatchStats::default();
    let bad_ctx = super::handlers::PostEnvelopeContext {
        decrypted_bytes: &bad_bytes,
        ..stranger_ctx
    };
    assert_eq!(
        super::postbox_update::handle_postbox_update(&bad_ctx, &mut ps_a, &mut stats_bad),
        super::handlers::PostDispatchOutcome::Handled
    );
    assert_eq!(stats_bad.updated_contact_syncs, 0);
    assert!(ps_a.accepted_postbox_notice_at_by_did.is_empty());
}

#[tokio::test]
async fn postbox_update_rejects_duplicate_and_stale_replay() {
    let dir = TempDirGuard(temp_test_dir("pbupd_sec_replay"));
    let pw = "pw-pbupd-replay";
    let mut alice_svc = setup_test_app(&dir.0.join("alice"), "Alice", ALICE_PHRASE, pw);
    let mut bob_svc = setup_test_app(&dir.0.join("bob"), "Bob", BOB_PHRASE, pw);
    let mut charlie_svc = setup_test_app(
        &dir.0.join("charlie"),
        "Charlie",
        crate::test_support::CHARLIE_PHRASE,
        pw,
    );
    alice_svc.unlock_session(pw, 3600).unwrap();
    bob_svc.unlock_session(pw, 3600).unwrap();
    charlie_svc.unlock_session(pw, 3600).unwrap();
    let alice_state = create_test_state(alice_svc);
    let bob_state = create_test_state(bob_svc);
    let charlie_state = create_test_state(charlie_svc);
    let alice_did = wallet_user_id(&alice_state);
    let bob_did = wallet_user_id(&bob_state);
    let charlie_did = wallet_user_id(&charlie_state);

    let bob_sk = bob_state
        .service
        .lock()
        .unwrap()
        .with_wallet_and_identity(|_, id| id.signing_key.clone())
        .unwrap();
    let charlie_sk = charlie_state
        .service
        .lock()
        .unwrap()
        .with_wallet_and_identity(|_, id| id.signing_key.clone())
        .unwrap();
    let alice_pk = human_money_core::crypto::get_pubkey_from_user_id(&alice_did).unwrap();

    save_test_contact(&alice_state, &bob_did, "Bob", Some(1), vec![], pw);
    save_test_contact(&alice_state, &charlie_did, "Charlie", Some(1), vec![], pw);

    let now = crate::sync_client::current_unix_timestamp();
    let good_notice = humoco_market::sign_postbox_notice(
        &bob_did,
        &bob_sk,
        vec![humoco_market::DropDescriptor {
            write_url: "https://bob.example/sync.php".to_string(),
            read_url: "https://bob.example/d".to_string(),
            drop_pub: DROP_PUB_B.to_string(),
            slot_id: Some(hex::encode([0x22u8; 32])),
        }],
        now,
        now + 3600,
    )
    .unwrap();
    let good_bytes = serde_json::to_vec(&humoco_market::PostboxUpdateEnvelope {
        relayed: true,
        notice: good_notice,
    })
    .unwrap();
    let env = humoco_market::PostEnvelope::new_signed(
        &charlie_sk,
        &charlie_did,
        &alice_pk,
        "pbrel-test-replay".to_string(),
        now,
        vec![],
        None,
        good_bytes.clone(),
    )
    .unwrap();
    let session_a = alice_state.begin_session_op().unwrap();
    let signing_a =
        super::load_post_signing_context_for_session(&alice_state, &session_a, Some(pw)).unwrap();
    let mut ps_a = load_post_state(&alice_state, Some(pw)).unwrap();
    let ctx = super::handlers::PostEnvelopeContext {
        state: &alice_state,
        session: &session_a,
        app: None,
        extra_standards: None,
        password: Some(pw),
        my_identity: &signing_a.identity,
        my_ed_sk: &signing_a.sync_ctx.my_ed_sk,
        own_reply_syncs: &signing_a.own_reply_syncs,
        sender_did: &charlie_did,
        envelope: &env,
        tag16: &[2u8; 16],
        decrypted_bytes: &good_bytes,
        now_secs: now,
    };

    let mut stats_ok = super::handlers::PostDispatchStats::default();
    assert_eq!(
        super::postbox_update::handle_postbox_update(&ctx, &mut ps_a, &mut stats_ok),
        super::handlers::PostDispatchOutcome::Handled
    );
    assert_eq!(stats_ok.updated_contact_syncs, 1);

    let mut stats_dup = super::handlers::PostDispatchStats::default();
    assert_eq!(
        super::postbox_update::handle_postbox_update(&ctx, &mut ps_a, &mut stats_dup),
        super::handlers::PostDispatchOutcome::Handled
    );
    assert_eq!(stats_dup.updated_contact_syncs, 0);

    let older_notice = humoco_market::sign_postbox_notice(
        &bob_did,
        &bob_sk,
        vec![humoco_market::DropDescriptor {
            write_url: "https://old-bob.example/sync.php".to_string(),
            read_url: "https://old-bob.example/d".to_string(),
            drop_pub: DROP_PUB_B.to_string(),
            slot_id: Some(hex::encode([0x22u8; 32])),
        }],
        now - 10,
        now + 3600,
    )
    .unwrap();
    let older_bytes = serde_json::to_vec(&humoco_market::PostboxUpdateEnvelope {
        relayed: true,
        notice: older_notice,
    })
    .unwrap();
    let mut stats_old = super::handlers::PostDispatchStats::default();
    let old_ctx = super::handlers::PostEnvelopeContext {
        decrypted_bytes: &older_bytes,
        ..ctx
    };
    assert_eq!(
        super::postbox_update::handle_postbox_update(&old_ctx, &mut ps_a, &mut stats_old),
        super::handlers::PostDispatchOutcome::Handled
    );
    assert_eq!(stats_old.updated_contact_syncs, 0);

    let bob_in_alice = {
        let mut s = alice_state.service.lock().unwrap();
        alice_state
            .load_contacts(&mut s, Some(pw))
            .unwrap()
            .into_iter()
            .find(|c| c.did == bob_did)
            .unwrap()
    };
    assert_eq!(bob_in_alice.syncs.len(), 1);
    assert_eq!(
        normalize_sync_url(&bob_in_alice.syncs[0].write_url),
        "https://bob.example/sync.php"
    );
}

#[tokio::test]
async fn control_message_thread_start_does_not_queue_dead_ack_receipt() {
    let dir_guard = TempDirGuard(temp_test_dir("control_no_dead_ack"));
    let pw = "TestPassword123!";
    let alice_svc = setup_test_app(&dir_guard.0.join("alice"), "Alice", ALICE_PHRASE, pw);
    let bob_svc = setup_test_app(&dir_guard.0.join("bob"), "Bob", BOB_PHRASE, pw);
    let (bob_did, bob_sk) = bob_svc
        .with_wallet_and_identity(|_, id| (id.user_id.clone(), id.signing_key.clone()))
        .unwrap();
    let (alice_id, alice_sk) = alice_svc
        .with_wallet_and_identity(|_, id| (id.clone(), id.signing_key.clone()))
        .unwrap();
    let state = create_test_state(alice_svc);
    save_test_contact(&state, &bob_did, "Bob", Some(2), Vec::new(), pw);
    let session = state
        .authorize_session(crate::state::RequiredAccess::Full, Some(pw))
        .unwrap()
        .token;
    let now = crate::sync_client::current_unix_timestamp();
    let start = humoco_market::MessageThreadStart {
        thread_id: "thread-no-ack-1".to_string(),
        context: humoco_market::ThreadContext::Direct,
        text: "Hello without dead ack".to_string(),
        created_at: now,
    };
    let bytes = serde_json::to_vec(&start).unwrap();
    let env = humoco_market::PostEnvelope::new_signed(
        &bob_sk,
        &bob_did,
        &alice_sk.verifying_key(),
        "msg-thread-no-ack-1".to_string(),
        now,
        Vec::new(),
        None,
        bytes.clone(),
    )
    .unwrap();
    let mut ps = StoredPostState::default();
    let mut baseline = ps.clone();
    let mut stats = super::handlers::PostDispatchStats::default();
    let tag16 = [0x55u8; 16];
    let ctx = super::handlers::PostEnvelopeContext {
        state: &state,
        session: &session,
        app: None,
        extra_standards: None,
        password: Some(pw),
        my_identity: &alice_id,
        my_ed_sk: &alice_sk,
        own_reply_syncs: &[],
        sender_did: &bob_did,
        envelope: &env,
        decrypted_bytes: &bytes,
        tag16: &tag16,
        now_secs: now,
    };
    let outcome = super::handlers::dispatch_post_payload(
        &ctx,
        &human_money_core::models::secure_container::PayloadType::Generic(
            humoco_market::PAYLOAD_MESSAGE_THREAD_START_V1.to_string(),
        ),
        &mut ps,
        &mut baseline,
        &mut stats,
    )
    .await;
    assert_eq!(outcome, super::handlers::PostDispatchOutcome::Handled);
    assert!(stats.errors.is_empty(), "unexpected errors: {:?}", stats.errors);
    assert_eq!(stats.new_message_threads, 1);
    assert!(
        ps.outbox_entries.is_empty(),
        "Control message must not queue dead ack receipt, got {:?}",
        ps.outbox_entries.iter().map(|e| &e.msg_id).collect::<Vec<_>>()
    );
}

#[test]
fn confirm_outgoing_payment_offline_received_keeps_outbox_and_separates_crypto_ack() {
    let dir = temp_test_dir("confirm_offline_received");
    let _dir_guard = TempDirGuard(dir.clone());
    let password = "pw-offline-confirm";
    let svc = setup_test_app(&dir, "Alice", ALICE_PHRASE, password);
    let state = create_test_state(svc);
    let bob_did = "did:key:z6MkhaXgBZDvotDkL5257faiztiGiC2QtKLGpbnnEGta2doK".to_string();
    let bundle_id = "bundle-offline-confirm-1".to_string();
    let created_at = crate::sync_client::current_unix_timestamp().saturating_sub(10 * 86_400);

    {
        let mut s = state.service.lock().unwrap();
        state
            .save_history(
                &mut s,
                vec![TransactionRecord {
                    id: "tx-off-1".to_string(),
                    direction: "sent".to_string(),
                    sender_id: "did:alice".to_string(),
                    recipient_id: bob_did.clone(),
                    timestamp: "2026-12-22T10:00:00Z".to_string(),
                    summable_amounts: Default::default(),
                    countable_items: Default::default(),
                    involved_vouchers: Vec::new(),
                    involved_sources_details: None,
                    bundle_data: Vec::new(),
                    bundle_id: bundle_id.clone(),
                    notes: None,
                    sender_profile_name: None,
                    acknowledged_at: None,
                    manual_received_confirmed_at: None,
                }],
                Some(password),
            )
            .unwrap();
        let mut ps = StoredPostState::default();
        ps.outbox_entries.push(crate::state::PostOutboxEntry {
            msg_id: "msg-off-1".to_string(),
            recipient_did: bob_did,
            tag16_hex: "aa".repeat(16),
            bundle_id: Some(bundle_id.clone()),
            message_class: crate::state::OutboxMessageClass::ValueTransfer,
            entry: humoco_market::PostBoxEntry {
                ephemeral_pk: [1u8; 32],
                msg_nonce: [2u8; 24],
                tag16: [0xAAu8; 16],
                ciphertext: vec![1, 2, 3],
            },
            created_at,
            deposited_server_count: 0,
            target_open_token_b64: None,
            target_syncs: Vec::new(),
            last_attempt_at: None,
            voucher_deadline_at: None,
            manual_received_confirmed_at: None,
            reminded_7d_at: Some(created_at + 7 * 86_400),
            reminded_335d_at: None,
        });
        save_post_state_with_service(&state, &mut s, &ps, Some(password)).unwrap();
        state.save_app_notices(
            &mut s,
            &crate::models::StoredAppNotices {
                last_sync_at: Some(created_at),
                notices: vec![crate::models::FrontendAppNotice {
                    id: "out-stalled-1".to_string(),
                    kind: "outgoing_stalled".to_string(),
                    created_at: created_at + 7 * 86_400,
                    read: false,
                    imported_payments: 0,
                    imported_receipts: 0,
                    imported_signatures: 0,
                    new_sign_requests: 0,
                    new_wot_handshakes: 0,
                    new_message_threads: 0,
                    new_thread_messages: 0,
                    imported_cards: 0,
                    new_ads: 0,
                    counterparty_name: Some("Bob".to_string()),
                    thread_id: None,
                    bundle_id: Some(bundle_id.clone()),
                }],
            },
            Some(password),
        ).unwrap();
    }

    let confirmed_at =
        super::confirm_outgoing_payment_offline_received_impl(&bundle_id, Some(password), &state)
            .unwrap();
    assert!(confirmed_at > created_at);

    // Repeating confirmation preserves the original manual timestamp (idempotent).
    let confirmed_again =
        super::confirm_outgoing_payment_offline_received_impl(&bundle_id, Some(password), &state)
            .unwrap();
    assert_eq!(confirmed_again, confirmed_at);

    let mut s = state.service.lock().unwrap();
    let hist = state.load_history_from_disk(&mut s, Some(password)).unwrap();
    assert_eq!(hist[0].acknowledged_at, None);
    assert_eq!(hist[0].manual_received_confirmed_at, Some(confirmed_at));

    let ps = load_post_state_with_service(&mut s, Some(password)).unwrap();
    assert_eq!(
        ps.outbox_entries.len(),
        1,
        "outbox entry must remain active for 90d so a genuine duplicate receipt can arrive"
    );
    assert_eq!(
        ps.outbox_entries[0].manual_received_confirmed_at,
        Some(confirmed_at)
    );
    assert_eq!(
        super::effective_outgoing_payment_deadline(&ps.outbox_entries[0]),
        confirmed_at + 90 * 86_400
    );
    let notices: crate::models::StoredAppNotices = crate::state::load_store_or_default(
        &mut s,
        crate::state::STORE_APP_NOTICES,
        Some(password),
    )
    .unwrap();
    assert!(
        notices.notices.iter().all(|n| n.read),
        "manual offline confirmation must mark outgoing_stalled notice as read"
    );
}
