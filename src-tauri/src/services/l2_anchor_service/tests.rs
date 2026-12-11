use std::collections::BTreeMap;
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::Duration;

use ed25519_dalek::{Signer, SigningKey};
use human_money_core::humoco_proto::{
    crypto::DEFAULT_LOCK_POW_BASE_BITS,
    decode_hex_fixed, encode_quarter,
    manifest::{AnchorAuthority, AnchorManifest, GenesisTicket, NominatedBy},
};
use human_money_core::models::layer2_api::{LockEntry, VoucherReconciliationResult};
use human_money_core::models::profile::PublicProfile;
use human_money_core::models::voucher::{NewVoucherData, ValueDefinition};
use human_money_core::services::l2_gateway;

use crate::{
    models::FrontendVoucherL2StatusDto,
    services::common::{resolve_verified_server_locator, upsert_verified_lock_probe},
    settings::{InternalLifecycleState, SecurityPolicy},
    sync_client::{self, FrontendLockServerProbeResult},
    AppState,
};

use super::committee::*;
use super::overview::*;
use super::sources::*;
use super::static_reconcile::*;

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(name: &str) -> Self {
        Self(crate::test_support::temp_test_dir(name))
    }
}

impl Deref for TempDirGuard {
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
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct MockServerHandle {
    stop: Arc<AtomicBool>,
    join: Option<tokio::task::JoinHandle<()>>,
}

impl MockServerHandle {
    async fn shutdown(mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(join) = self.join.take() {
            let _ = join.await;
        }
    }
}

impl Drop for MockServerHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(join) = self.join.take() {
            join.abort();
        }
    }
}

fn build_signed_probe_info_parts(
    admin_sk: &SigningKey,
    lock_sk: &SigningKey,
    write_url: &str,
    read_url: &str,
) -> (
    sync_client::SyncLockDelegationDto,
    sync_client::SyncLockSelftestReportDto,
) {
    use sha2::Digest;

    let admin_hex = hex::encode(admin_sk.verifying_key().as_bytes());
    let lock_hex = hex::encode(lock_sk.verifying_key().as_bytes());
    let issued_at = 1_760_000_000u64;
    let del_msg = humoco_market::format_lock_delegate_signature_message(
        &admin_hex, &lock_hex, write_url, read_url, issued_at,
    );
    let del = sync_client::SyncLockDelegationDto {
        admin_pub: admin_hex,
        lock_pub: lock_hex.clone(),
        write_url: write_url.to_string(),
        read_url: read_url.to_string(),
        issued_at,
        sig: hex::encode(admin_sk.sign(del_msg.as_bytes()).to_bytes()),
    };

    let checks = sync_client::SyncLockSelftestChecksDto {
        ext_sodium: "pass".into(),
        sha3_256: "pass".into(),
        atomic_link_eexist: "pass".into(),
        fsync: "pass".into(),
        ignore_user_abort: "pass".into(),
        storage_writable: "pass".into(),
        inode_budget: "pass".into(),
        fastcgi_finish_request: "pass".into(),
    };
    let line = format!(
        "{},{},{},{},{},{},{},{},{}",
        checks.ext_sodium,
        checks.sha3_256,
        checks.atomic_link_eexist,
        checks.fsync,
        checks.ignore_user_abort,
        checks.storage_writable,
        checks.inode_budget,
        checks.fastcgi_finish_request,
        50_000u64
    );
    let digest = hex::encode(sha2::Sha256::digest(line.as_bytes()));
    let st_msg = format!(
        "HUMOCO-LOCK-SELFTEST-V1\nrust\n{}\n{}\n1\n{}",
        issued_at, lock_hex, digest
    );
    let selftest = sync_client::SyncLockSelftestReportDto {
        runtime: "rust".into(),
        checked_at: issued_at,
        lock_pub: lock_hex,
        php_version: None,
        checks,
        free_inodes: 50_000,
        all_passed: true,
        sig: hex::encode(lock_sk.sign(st_msg.as_bytes()).to_bytes()),
    };
    (del, selftest)
}

fn build_signed_probe_dto(
    admin_sk: &SigningKey,
    lock_sk: &SigningKey,
    write_url: &str,
    read_url: &str,
    probed_at_secs: u64,
) -> FrontendLockServerProbeResult {
    let admin_hex = hex::encode(admin_sk.verifying_key().as_bytes());
    let lock_hex = hex::encode(lock_sk.verifying_key().as_bytes());
    let (del, _) = build_signed_probe_info_parts(admin_sk, lock_sk, write_url, read_url);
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
        latency_ms: 10,
        max_retention_quarter: 8200,
        pow_base_bits: 12,
        allow_pow_tickets: true,
        ticket_pow_bits: 16,
        inode_warning: false,
        used_inodes: 1,
        max_inodes: 1000,
        probed_at_secs,
        delegation: Some(del),
        error: None,
        max_entries_per_bucket: None,
        max_entries_per_bound_bucket: None,
    }
}

fn make_rev1_manifest_and_tickets(
    svc: &human_money_core::app_service::AppService,
    anchor_nonce: &[u8; 32],
    threshold: u8,
    retain_q: u16,
    cosigner_mig_pubs: Vec<[u8; 32]>,
    server_specs: &[(&SigningKey, String, String, NominatedBy)],
) -> ([u8; 32], AnchorManifest, Vec<GenesisTicket>) {
    let creator_mig_pub = svc
        .with_wallet_and_identity(|_, id| {
            l2_gateway::derive_anchor_mig_signing_key(id, anchor_nonce)
                .map(|k| k.verifying_key().to_bytes())
        })
        .unwrap()
        .unwrap();
    let servers = server_specs
        .iter()
        .map(|(sk, write_url, read_url, nominated_by)| {
            crate::sync_client::signed_server_entry_for_test(
                write_url.clone(),
                read_url.clone(),
                sk,
                sk.verifying_key().to_bytes(),
                *nominated_by,
            )
        })
        .collect();
    let manifest = AnchorManifest {
        revision: 1,
        threshold,
        servers,
        authority: AnchorAuthority {
            creator_mig_pub,
            cosigner_mig_pubs,
        },
        migration_chain: vec![],
        issued_at_ms: 1_760_000_000_000,
        retain_until_quarter: retain_q,
    };
    let anchor_id = manifest.rev1_anchor_id().unwrap();
    let tickets = server_specs
        .iter()
        .map(|(sk, _, _, _)| {
            let mut t = GenesisTicket {
                anchor_id,
                retain_until_quarter: retain_q,
                issued_at: 1_760_000_000,
                lock_pub: sk.verifying_key().to_bytes(),
                sig: [0u8; 64],
                bound_root_slot: None,
            };
            t.sig = sk.sign(&t.digest()).to_bytes();
            t
        })
        .collect();
    (anchor_id, manifest, tickets)
}

fn spawn_mock_lock_committee_server(
    listener: tokio::net::TcpListener,
    admin_sk: SigningKey,
    lock_sk: SigningKey,
    wurl: String,
    rurl: String,
    retain_q: u16,
    fail_ticket: bool,
) -> MockServerHandle {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let (del, selftest) = build_signed_probe_info_parts(&admin_sk, &lock_sk, &wurl, &rurl);
    let admin_hex = hex::encode(admin_sk.verifying_key().as_bytes());
    let lock_pub = lock_sk.verifying_key().to_bytes();
    let lock_hex = hex::encode(lock_pub);
    let stop = Arc::new(AtomicBool::new(false));
    let stop_flag = Arc::clone(&stop);

    let join = tokio::spawn(async move {
        loop {
            let accept = tokio::time::timeout(Duration::from_millis(40), listener.accept()).await;
            let Ok(Ok((mut stream, _))) = accept else {
                if stop_flag.load(Ordering::Relaxed) {
                    break;
                }
                continue;
            };
            let mut buf = [0u8; 16_384];
            let n = stream.read(&mut buf).await.unwrap_or(0);
            let raw = String::from_utf8_lossy(&buf[..n]);
            let (head, body) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
            let path = head
                .lines()
                .next()
                .unwrap_or("")
                .split_whitespace()
                .nth(1)
                .unwrap_or("");

            let (status, resp_body) = if path.contains(".lock_key.php") {
                ("404 Not Found", String::new())
            } else if path.contains("info") {
                (
                    "200 OK",
                    serde_json::json!({
                        "drop_pub": admin_hex,
                        "read_url": rurl,
                        "lock": {
                            "lock_pub": lock_hex,
                            "max_retention_quarter": retain_q,
                            "pow_base_bits": 16,
                            "allow_pow_tickets": false,
                            "ticket_pow_bits": 16,
                            "used_inodes": 10,
                            "max_inodes": 50_000,
                            "inode_warning": false,
                            "delegation": del,
                            "selftest": selftest,
                        }
                    })
                    .to_string(),
                )
            } else if path.contains("lock_selftest") {
                ("200 OK", serde_json::to_string(&selftest).unwrap())
            } else if path.contains("lock_ticket") {
                if fail_ticket {
                    (
                        "500 Internal Server Error",
                        r#"{"error":"ticket_boom"}"#.to_string(),
                    )
                } else {
                    let req: serde_json::Value = serde_json::from_str(body).unwrap();
                    let req_aid =
                        decode_hex_fixed::<32>(req["anchor_id"].as_str().unwrap()).unwrap();
                    let req_q = req["retain_until_quarter"].as_u64().unwrap() as u16;
                    let mut ticket = GenesisTicket {
                        anchor_id: req_aid,
                        retain_until_quarter: req_q,
                        issued_at: 1_760_000_000,
                        lock_pub,
                        sig: [0u8; 64],
                        bound_root_slot: None,
                    };
                    ticket.sig = lock_sk.sign(&ticket.digest()).to_bytes();
                    (
                        "200 OK",
                        serde_json::json!({ "ticket": ticket }).to_string(),
                    )
                }
            } else if path.contains("?lock") {
                let req: serde_json::Value = serde_json::from_str(body).unwrap();
                let nonce = req["client_nonce"]
                    .as_str()
                    .unwrap()
                    .trim()
                    .to_ascii_lowercase();
                let server_time = 1_760_000_050u64;
                let msg = format!(
                    "HUMOCO-LOCK-PROBE-V1\n{}\n{}\n{}",
                    lock_hex, nonce, server_time
                );
                let resp = sync_client::SyncLockProbeResponseDto {
                    probe_ok: true,
                    lock_pub: lock_hex.clone(),
                    client_nonce: nonce,
                    server_time,
                    sig: hex::encode(lock_sk.sign(msg.as_bytes()).to_bytes()),
                };
                ("200 OK", serde_json::to_string(&resp).unwrap())
            } else {
                ("404 Not Found", String::new())
            };
            let http = format!(
                "HTTP/1.1 {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                status,
                resp_body.len(),
                resp_body
            );
            let _ = stream.write_all(http.as_bytes()).await;
        }
    });

    MockServerHandle {
        stop,
        join: Some(join),
    }
}

fn spawn_404_server(listener: tokio::net::TcpListener) -> MockServerHandle {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let stop = Arc::new(AtomicBool::new(false));
    let stop_bg = Arc::clone(&stop);
    let join = tokio::spawn(async move {
        while !stop_bg.load(Ordering::Relaxed) {
            let Ok(Ok((mut stream, _))) =
                tokio::time::timeout(Duration::from_millis(50), listener.accept()).await
            else {
                continue;
            };
            let mut buf = [0u8; 2048];
            let _ = stream.read(&mut buf).await;
            let _ = stream
                .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n")
                .await;
        }
    });
    MockServerHandle {
        stop,
        join: Some(join),
    }
}

fn spawn_manifest_discovery_server(
    listener: tokio::net::TcpListener,
    manifest_path: String,
    manifest_bytes: Vec<u8>,
    info_body: String,
) -> MockServerHandle {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let stop = Arc::new(AtomicBool::new(false));
    let stop_c = Arc::clone(&stop);
    let join = tokio::spawn(async move {
        while !stop_c.load(Ordering::Relaxed) {
            let Ok(Ok((mut stream, _))) =
                tokio::time::timeout(Duration::from_millis(50), listener.accept()).await
            else {
                continue;
            };
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).await.unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            let first_line = req.lines().next().unwrap_or("");
            if first_line.contains(&manifest_path) {
                let hdr = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    manifest_bytes.len()
                );
                let _ = stream.write_all(hdr.as_bytes()).await;
                let _ = stream.write_all(&manifest_bytes).await;
            } else if first_line.contains("?info") {
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    info_body.len(),
                    info_body
                );
                let _ = stream.write_all(resp.as_bytes()).await;
            } else {
                let _ = stream
                    .write_all(
                        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    )
                    .await;
            }
        }
    });
    MockServerHandle {
        stop,
        join: Some(join),
    }
}

#[test]
fn test_frontend_voucher_l2_status_dto_serialization() {
    let dto = FrontendVoucherL2StatusDto {
        status: "spent".to_string(),
        archived: true,
        successor_t_id: Some("succ123".to_string()),
        reduced_guarantor_protection: true,
        manifest_revision: Some(2),
    };
    let json = serde_json::to_string(&dto).unwrap();
    assert!(json.contains("\"status\":\"spent\""));
    assert!(json.contains("\"archived\":true"));
    assert!(json.contains("\"successorTId\":\"succ123\""));
    assert!(json.contains("\"reducedGuarantorProtection\":true"));
    assert!(json.contains("\"manifestRevision\":2"));

    let unspent_dto = FrontendVoucherL2StatusDto {
        status: "unspent".to_string(),
        archived: false,
        successor_t_id: None,
        reduced_guarantor_protection: false,
        manifest_revision: None,
    };
    let unspent_json = serde_json::to_string(&unspent_dto).unwrap();
    assert!(unspent_json.contains("\"status\":\"unspent\""));
    assert!(unspent_json.contains("\"archived\":false"));
    assert!(!unspent_json.contains("successorTId"));
}

#[test]
fn k1_reconcile_requires_quorum_404_and_survives_corrupt_candidate_entry() {
    let dir = TempDirGuard::new("k1_quorum_404");
    let pw = "pw-k1-test";
    let std_toml = human_money_core::test_utils::REGULAR_TEST_STANDARD_TOML.clone();
    let mut svc =
        crate::test_support::setup_test_app(&dir, "Alice", crate::test_support::ALICE_PHRASE, pw);
    svc.unlock_session(pw, 600).unwrap();

    let sk1 = SigningKey::from_bytes(&[11u8; 32]);
    let sk2 = SigningKey::from_bytes(&[12u8; 32]);
    let sk3 = SigningKey::from_bytes(&[13u8; 32]);
    let anchor_nonce = [41u8; 32];
    let retain_q = encode_quarter(2035, 4).unwrap();
    let specs = vec![
        (
            &sk1,
            "http://127.0.0.1:18081/sync.php".to_string(),
            "http://127.0.0.1:18081/d".to_string(),
            NominatedBy::Cosigner(0),
        ),
        (
            &sk2,
            "http://127.0.0.1:18082/sync.php".to_string(),
            "http://127.0.0.1:18082/d".to_string(),
            NominatedBy::Cosigner(0),
        ),
        (
            &sk3,
            "http://127.0.0.1:18083/sync.php".to_string(),
            "http://127.0.0.1:18083/d".to_string(),
            NominatedBy::Cosigner(0),
        ),
    ];
    let (anchor_id, manifest, tickets) = make_rev1_manifest_and_tickets(
        &svc,
        &anchor_nonce,
        2, // N=3, Q=2 -> quorum 404 requires N - Q + 1 = 2 servers returning 404
        retain_q,
        vec![SigningKey::from_bytes(&[99u8; 32])
            .verifying_key()
            .to_bytes()],
        &specs,
    );
    svc.register_l2_anchor_template_with_nonce(manifest, tickets, Some(&anchor_nonce), Some(pw))
        .unwrap();

    let my_id = svc.with_wallet(|w| w.get_user_id().to_string()).unwrap();
    svc.create_new_voucher(
        &std_toml,
        NewVoucherData {
            creator_profile: PublicProfile {
                id: Some(my_id),
                ..Default::default()
            },
            nominal_value: ValueDefinition {
                amount: "50".into(),
                ..Default::default()
            },
            layer2_anchor: Some(anchor_id),
            ..Default::default()
        },
        Some(pw),
    )
    .unwrap();
    let local_id = svc
        .with_wallet_and_identity(|w, id| w.list_vouchers(id, None, None, None))
        .unwrap()[0]
        .local_instance_id
        .clone();

    // 1. Only 1 of 3 servers answered 404 (2 unreachable) -> MUST stay Inconclusive
    let insufficient_404 = StaticSlotProbeResult {
        candidate_entries: vec![],
        responded_404: 1,
        total_servers: 3,
        threshold: 2,
        any_server_answered: true,
    };
    let out1 = reconcile_static_probe_on_service(
        &mut svc,
        &local_id,
        &insufficient_404,
        DEFAULT_LOCK_POW_BASE_BITS,
        Some(pw),
    )
    .unwrap();
    assert!(matches!(
        out1,
        StaticVoucherReconcileOutcome::Inconclusive {
            any_reachable: true,
            ..
        }
    ));

    // 2. Corrupt candidate entry + 1 of 3 404 -> ignores corrupt entry and stays Inconclusive
    let bogus_entry = LockEntry {
        slot: [9u8; 32],
        parent_slot: [0u8; 32],
        output_branch: 0,
        depth: 0,
        child_lock: [8u8; 32],
        sender_pubkey: [7u8; 32],
        receiver_pubkey_hash: [6u8; 32],
        change_pubkey_hash: None,
        causal_sig: [5u8; 64],
        root_mig_sig: Some([4u8; 64]),
        encrypted_payload: [3u8; human_money_core::humoco_proto::causal::HOP_ENCRYPTED_PAYLOAD_LEN],
        pow_nonce: 0,
    };
    let corrupt_plus_one_404 = StaticSlotProbeResult {
        candidate_entries: vec![bogus_entry.clone()],
        responded_404: 1,
        total_servers: 3,
        threshold: 2,
        any_server_answered: true,
    };
    let out2 = reconcile_static_probe_on_service(
        &mut svc,
        &local_id,
        &corrupt_plus_one_404,
        DEFAULT_LOCK_POW_BASE_BITS,
        Some(pw),
    )
    .unwrap();
    assert!(matches!(
        out2,
        StaticVoucherReconcileOutcome::Inconclusive {
            any_reachable: true,
            ..
        }
    ));

    // 3. Quorum-intersecting 404 (2 of 3 == N - Q + 1) resolves UnspentSafe even past corrupt entry
    let quorum_404 = StaticSlotProbeResult {
        candidate_entries: vec![bogus_entry],
        responded_404: 2,
        total_servers: 3,
        threshold: 2,
        any_server_answered: true,
    };
    let out3 = reconcile_static_probe_on_service(
        &mut svc,
        &local_id,
        &quorum_404,
        DEFAULT_LOCK_POW_BASE_BITS,
        Some(pw),
    )
    .unwrap();
    assert!(matches!(
        out3,
        StaticVoucherReconcileOutcome::Resolved(res)
            if matches!(*res, VoucherReconciliationResult::UnspentSafe)
    ));
}

#[tokio::test]
async fn test_auto_committee_retry_offline_cache_and_fallback_n0() {
    let dir = TempDirGuard::new("auto_committee_fallback");
    let pw = "pw-auto-committee";
    let mut svc =
        crate::test_support::setup_test_app(&dir, "Alice", crate::test_support::ALICE_PHRASE, pw);
    svc.unlock_session(pw, 600).unwrap();

    let admin1_sk = SigningKey::from_bytes(&[91u8; 32]);
    let lock1_sk = SigningKey::from_bytes(&[92u8; 32]);
    let admin2_sk = SigningKey::from_bytes(&[93u8; 32]);
    let lock2_sk = SigningKey::from_bytes(&[94u8; 32]);

    let l1 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let p1 = l1.local_addr().unwrap().port();
    let l2 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let p2 = l2.local_addr().unwrap().port();

    let w1 = format!("http://127.0.0.1:{}/sync.php", p1);
    let r1 = format!("http://127.0.0.1:{}/d", p1);
    let w2 = format!("http://127.0.0.1:{}/sync.php", p2);
    let r2 = format!("http://127.0.0.1:{}/d", p2);

    let retain_q = encode_quarter(2035, 4).unwrap();
    let h1 = spawn_mock_lock_committee_server(
        l1,
        admin1_sk.clone(),
        lock1_sk,
        w1.clone(),
        r1.clone(),
        retain_q,
        true,
    );
    let h2 = spawn_mock_lock_committee_server(
        l2,
        admin2_sk.clone(),
        lock2_sk.clone(),
        w2.clone(),
        r2.clone(),
        retain_q,
        false,
    );

    let state = AppState::new(svc);
    {
        let mut s = state.lock_service().unwrap();
        let make_pub =
            |w: &str, r: &str, admin_sk: &SigningKey| crate::settings::StoredPublicSync {
                write_url: w.into(),
                read_url: r.into(),
                drop_pub: hex::encode(admin_sk.verifying_key().as_bytes()),
                register_url: None,
                access_pubkey: "00".repeat(32),
                enabled: true,
                authorized_channels: vec!["lock".into()],
                status: "active".into(),
                sunset_at: None,
                revocation_reason: None,
                replacement: None,
                ..Default::default()
            };
        state
            .mutate_security_policy(&mut s, Some(pw), |p| {
                p.public_syncs = vec![
                    make_pub(&w1, &r1, &admin1_sk),
                    make_pub(&w2, &r2, &admin2_sk),
                ];
            })
            .unwrap();
    }
    let session = {
        let s = state.lock_service().unwrap();
        state.session_token_for_service(&s).unwrap()
    };

    // 1. S1 fails ticket with 500 -> single retry succeeds cleanly with S2 (N = 1)
    let deletable_ms = 1_760_000_000_000u64;
    let aid_retry =
        assemble_auto_committee_for_voucher(&state, &session, deletable_ms, false, Some(pw))
            .await
            .unwrap()
            .expect("retry with surviving server should register N=1 committee")
            .anchor_id;
    let saved_manifest = state
        .lock_service()
        .unwrap()
        .with_wallet(|w| {
            w.profile
                .l2_anchor_manifests
                .get(&hex::encode(aid_retry))
                .cloned()
        })
        .unwrap()
        .unwrap();
    assert_eq!(saved_manifest.servers.len(), 1);
    assert_eq!(saved_manifest.threshold, 1);
    assert_eq!(
        saved_manifest.servers[0].lock_pub,
        lock2_sk.verifying_key().to_bytes()
    );

    // 2. Both servers unreachable + cache invalidated -> reuses cached offline anchor!
    h1.shutdown().await;
    h2.shutdown().await;
    {
        let mut s = state.lock_service().unwrap();
        state
            .mutate_internal_lifecycle(&mut s, Some(pw), |lc| {
                lc.l2_probe_cache.clear();
            })
            .unwrap();
    }
    let aid_offline_cached =
        assemble_auto_committee_for_voucher(&state, &session, deletable_ms, false, Some(pw))
            .await
            .unwrap()
            .expect("offline fallback must reuse cached rev1 creator anchor")
            .anchor_id;
    assert_eq!(aid_offline_cached, aid_retry);

    // 3. Offline with no matching cache (future quarter 2045 beyond 2035) -> clean N = 0 (Ok(None))
    let far_future_ms = 2_380_000_000_000u64;
    let aid_none =
        assemble_auto_committee_for_voucher(&state, &session, far_future_ms, false, Some(pw))
            .await
            .unwrap();
    assert!(aid_none.is_none());
}

#[tokio::test]
async fn test_k1_unverified_404_never_populates_verified_locator() {
    // Invariant: Without a verified 5-field delegation in probe_cache or from ?info,
    // resolve_verified_server_locator and verify_and_cache_static_read_locator must return None;
    // when a verified signed delegation exists in cache, resolve_verified_server_locator returns it.
    let admin_sk = SigningKey::from_bytes(&[61u8; 32]);
    let lock_sk = SigningKey::from_bytes(&[62u8; 32]);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let srv = spawn_404_server(listener);

    let read_url = format!("http://127.0.0.1:{}/d", port);
    let write_url = format!("http://127.0.0.1:{}/sync.php", port);
    let srv_entry = crate::sync_client::signed_server_entry_for_test(
        write_url.clone(),
        read_url.clone(),
        &admin_sk,
        lock_sk.verifying_key().to_bytes(),
        NominatedBy::Creator,
    );

    let mut cache = BTreeMap::new();
    let mut learned = Vec::new();
    assert!(resolve_verified_server_locator(&srv_entry, &cache).is_none());
    let client = sync_client::create_sync_probe_client();
    assert!(
        verify_and_cache_static_read_locator(&client, &srv_entry, &mut cache, &mut learned)
            .await
            .is_none(),
        "K1: 404 on unverified ?info/read_url must never populate verified locator"
    );
    assert!(learned.is_empty());

    // Positive baseline: verified signed delegation in cache resolves the verified locator
    let verified_probe =
        build_signed_probe_dto(&admin_sk, &lock_sk, &write_url, &read_url, 1_760_000_010);
    assert!(upsert_verified_lock_probe(&mut cache, verified_probe));
    let resolved = resolve_verified_server_locator(&srv_entry, &cache)
        .expect("verified cached delegation must resolve server locator");
    assert_eq!(resolved, (write_url, read_url));

    srv.shutdown().await;
}

#[test]
fn test_h9_negative_health_probe_overwrites_stale_passed_preserving_delegation() {
    // Invariant: A newer failed health probe marks passed=false while preserving verified delegation
    // and capability metadata, whereas an older failed probe does not downgrade a newer healthy cache entry.
    let admin_sk = SigningKey::from_bytes(&[63u8; 32]);
    let lock_sk = SigningKey::from_bytes(&[64u8; 32]);
    let lock_hex = hex::encode(lock_sk.verifying_key().as_bytes());
    let write_url = "https://lock.example/sync.php";
    let read_url = "https://lock.example/d";

    let mut cache = BTreeMap::new();
    let healthy = build_signed_probe_dto(&admin_sk, &lock_sk, write_url, read_url, 1_760_000_010);
    assert!(upsert_verified_lock_probe(&mut cache, healthy.clone()));

    let stale_older_fail = FrontendLockServerProbeResult {
        passed: false,
        delegation_valid: false,
        probed_at_secs: 1_760_000_005,
        delegation: None,
        error: Some("stale timeout".into()),
        ..healthy.clone()
    };
    assert!(
        !upsert_verified_lock_probe(&mut cache, stale_older_fail),
        "older failed probe must not downgrade newer healthy probe"
    );
    assert!(cache.get(&lock_hex).unwrap().passed);

    let failed_later = FrontendLockServerProbeResult {
        write_url: write_url.to_string(),
        read_url: String::new(),
        drop_pub: String::new(),
        admin_pub: String::new(),
        lock_pub: lock_hex.clone(),
        delegation_valid: false,
        waf_probe_passed: false,
        selftest_passed: false,
        key_leak_safe: false,
        passed: false,
        latency_ms: 500,
        max_retention_quarter: 0,
        pow_base_bits: 0,
        allow_pow_tickets: false,
        ticket_pow_bits: 0,
        inode_warning: false,
        used_inodes: 0,
        max_inodes: 0,
        probed_at_secs: 1_760_000_100,
        delegation: None,
        error: Some("connection refused".into()),
        max_entries_per_bucket: None,
        max_entries_per_bound_bucket: None,
    };
    assert!(upsert_verified_lock_probe(&mut cache, failed_later));
    let cached = cache.get(&lock_hex).unwrap();
    assert!(
        !cached.passed,
        "H9: newer failed probe must mark passed=false"
    );
    assert!(
        cached.delegation_valid,
        "H9: verified delegation must remain intact"
    );
    assert_eq!(cached.pow_base_bits, 12);
    assert_eq!(cached.error.as_deref(), Some("connection refused"));
}

#[test]
fn test_h9_lock_protection_overview_excludes_revoked_offender_server() {
    use human_money_core::humoco_proto::types::{EquivocationProof, LockReceipt, LockReceiptKind};

    // Invariant: A healthy trusted cached lock server reports ready/ok before revocation, and once
    // an equivocation proof revokes the operator's admin_pub via record_equivocation_and_refresh_cache,
    // a sibling lock server under that admin_pub is downgraded to unverified and ready_trusted_count=0.
    let dir = TempDirGuard::new("h9_offender_overview");
    let pw = "StrongPassword123!";
    let mut svc =
        crate::test_support::setup_test_app(&dir, "Alice", crate::test_support::ALICE_PHRASE, pw);
    svc.unlock_session(pw, 600).unwrap();

    let admin_sk = SigningKey::from_bytes(&[65u8; 32]);
    let lock_sk = SigningKey::from_bytes(&[66u8; 32]);
    let sibling_lock_sk = SigningKey::from_bytes(&[67u8; 32]);
    let sibling_lock_pub = sibling_lock_sk.verifying_key().to_bytes();
    let lock_hex = hex::encode(lock_sk.verifying_key().as_bytes());
    let healthy = build_signed_probe_dto(
        &admin_sk,
        &lock_sk,
        "https://lock-h9.example/sync.php",
        "https://lock-h9.example/d",
        1_760_000_010,
    );
    let sibling_probe = build_signed_probe_dto(
        &admin_sk,
        &sibling_lock_sk,
        "https://lock-h9-sibling.example/sync.php",
        "https://lock-h9-sibling.example/d",
        1_760_000_010,
    );
    let lc = InternalLifecycleState {
        l2_probe_cache: BTreeMap::from([(lock_hex.clone(), healthy.clone())]),
        ..Default::default()
    };

    let state = AppState::new(svc);
    let mut s = state.lock_service().unwrap();
    let policy = state.get_or_load_security_policy(&mut s, Some(pw)).unwrap();

    // Negative check before revocation: passed=true without valid delegation must NOT be ready/ok
    let lc_unsigned = InternalLifecycleState {
        l2_probe_cache: BTreeMap::from([(
            lock_hex,
            FrontendLockServerProbeResult {
                delegation_valid: false,
                delegation: None,
                ..healthy
            },
        )]),
        ..Default::default()
    };
    let overview_unsigned = build_lock_protection_overview_from_service(
        &state,
        &mut s,
        &policy,
        &lc_unsigned,
        None,
        None,
        Some(pw),
    )
    .unwrap();
    assert_eq!(overview_unsigned.ready_trusted_count, 0);
    assert_eq!(overview_unsigned.servers[0].status, "unverified");

    // Positive baseline before revocation
    let overview_before = build_lock_protection_overview_from_service(
        &state,
        &mut s,
        &policy,
        &lc,
        None,
        None,
        Some(pw),
    )
    .unwrap();
    assert_eq!(overview_before.ready_trusted_count, 1);
    assert_eq!(overview_before.status, "ready");
    assert_eq!(overview_before.servers[0].status, "ok");

    // Revoke admin_pub via real EquivocationProof on sibling lock server (refreshing offender cache)
    let make_rcpt = |child: [u8; 32], eh: [u8; 32]| {
        let mut r = LockReceipt {
            kind: LockReceiptKind::FirstWrite,
            lock_pub: sibling_lock_pub,
            bucket: [1u8; 32],
            slot: [2u8; 32],
            child_lock: child,
            entry_hash: eh,
            retain_until_quarter: 8159,
            manifest_revision: 1,
            write_seq: 1,
            bucket_head: [3u8; 32],
            recipient_nonce: [4u8; 32],
            sig: [0u8; 64],
        };
        r.sig = sibling_lock_sk.sign(&r.digest()).to_bytes();
        r
    };
    let eq = EquivocationProof {
        receipt_a: make_rcpt([0xAAu8; 32], [0x11u8; 32]),
        receipt_b: make_rcpt([0xBBu8; 32], [0x22u8; 32]),
    };
    let sibling_cache = BTreeMap::from([(sibling_probe.lock_pub.clone(), sibling_probe)]);
    assert!(crate::l2_lifecycle::record_equivocation_and_refresh_cache(
        &state,
        &mut s,
        &sibling_cache,
        &eq,
        1_760_000_020,
        Some(pw),
    )
    .unwrap());

    let overview_after = build_lock_protection_overview_from_service(
        &state,
        &mut s,
        &policy,
        &lc,
        None,
        None,
        Some(pw),
    )
    .unwrap();
    assert_eq!(
        overview_after.ready_trusted_count, 0,
        "H9: revoked server must not count as ready"
    );
    assert_eq!(overview_after.status, "degraded");
    assert_eq!(overview_after.servers[0].status, "unverified");
    assert!(overview_after.servers[0]
        .error
        .as_deref()
        .is_some_and(|e| e.contains("permanently revoked on ServerOffenderList")));
}

#[test]
fn test_s05_f8_get_lock_protection_overview_succeeds_with_zero_timeout() {
    let dir = TempDirGuard::new("s05_f8_zero_timeout");
    let pw = "pw-s05-f8";
    let mut svc =
        crate::test_support::setup_test_app(&dir, "Alice", crate::test_support::ALICE_PHRASE, pw);
    svc.unlock_session(pw, 600).unwrap();
    let state = AppState::new(svc);
    {
        let mut s = state.lock_service().unwrap();
        let mut sp = state.get_or_load_security_policy(&mut s, Some(pw)).unwrap();
        sp.session_timeout_seconds = 0;
        state.save_security_policy(&mut s, sp, Some(pw)).unwrap();
        s.lock_session();
        state.initialize_profile_session(&mut s, pw).unwrap();
    }
    let overview = get_lock_protection_overview_impl(None, None, &state)
        .expect("S05-F8: get_lock_protection_overview_impl must succeed when timeout == 0 using ActiveProfileCaches");
    assert_eq!(overview.status, "none");
}

#[test]
fn test_s05_f12_ticket_auth_rejects_mismatched_admin_pub_on_same_url() {
    // Invariant: Circle sync stealth ticket auth MUST succeed when probe admin_pub matches
    // the configured circle drop_pub, and MUST fail closed when admin_pub on the same URL mismatches.
    let dir = TempDirGuard::new("s05_f12_endpoint_match");
    let pw = "pw-s05-f12";
    let mut svc =
        crate::test_support::setup_test_app(&dir, "Alice", crate::test_support::ALICE_PHRASE, pw);
    svc.unlock_session(pw, 600).unwrap();
    let mut policy = SecurityPolicy::default();
    let expected_admin_sk = SigningKey::from_bytes(&[0xAAu8; 32]);
    let expected_drop_pub = hex::encode(expected_admin_sk.verifying_key().as_bytes());
    let hijacked_admin_pub = hex::encode(
        SigningKey::from_bytes(&[0xBBu8; 32])
            .verifying_key()
            .as_bytes(),
    );
    let lock_pub = hex::encode(
        SigningKey::from_bytes(&[0xCCu8; 32])
            .verifying_key()
            .as_bytes(),
    );
    policy.market_selected_syncs.push(
        humoco_market::DropDescriptor {
            write_url: "https://sync.example/sync.php".to_string(),
            read_url: "https://sync.example/d".to_string(),
            slot_id: None,
            drop_pub: expected_drop_pub.clone(),
        }
        .into(),
    );
    let base_probe = FrontendLockServerProbeResult {
        write_url: "https://sync.example/sync.php".to_string(),
        read_url: "https://sync.example/d".to_string(),
        drop_pub: expected_drop_pub.clone(),
        admin_pub: expected_drop_pub.clone(),
        lock_pub,
        delegation_valid: true,
        waf_probe_passed: true,
        selftest_passed: true,
        key_leak_safe: true,
        passed: true,
        latency_ms: 10,
        max_retention_quarter: 8159,
        pow_base_bits: 8,
        allow_pow_tickets: false,
        ticket_pow_bits: 16,
        inode_warning: false,
        used_inodes: 0,
        max_inodes: 1000,
        probed_at_secs: 1_760_000_000,
        delegation: None,
        error: None,
        max_entries_per_bucket: None,
        max_entries_per_bound_bucket: None,
    };

    let state = AppState::new(svc);
    let mut s = state.lock_service().unwrap();

    // Positive baseline: matching admin_pub resolves Stealth ticket auth
    assert!(
        has_usable_ticket_auth(&state, &mut s, &policy, &base_probe, Some(pw)).unwrap(),
        "matching admin_pub on circle sync must have usable ticket auth"
    );
    assert!(matches!(
        resolve_ticket_auth_for_server(&mut s, &policy, &base_probe, Some(pw)).unwrap(),
        Some(sync_client::LockTicketAuth::Stealth { ref drop_pub_hex, .. })
            if drop_pub_hex == &expected_drop_pub
    ));

    // Negative invariant: mismatched non-empty admin_pub on exact same URL is rejected
    let hijacked_probe = FrontendLockServerProbeResult {
        drop_pub: hijacked_admin_pub.clone(),
        admin_pub: hijacked_admin_pub,
        ..base_probe
    };
    assert!(
        !has_usable_ticket_auth(&state, &mut s, &policy, &hijacked_probe, Some(pw)).unwrap(),
        "S05-F12: mismatched non-empty admin_pub on same URL must NOT match circle sync"
    );
    assert!(
        resolve_ticket_auth_for_server(&mut s, &policy, &hijacked_probe, Some(pw))
            .unwrap()
            .is_none(),
        "S05-F12: resolve_ticket_auth_for_server must NOT sign stealth auth for mismatched admin_pub"
    );

    // URL fallback when at least one pubkey is empty, and strict rejection when both URLs empty
    assert!(matches_sync_endpoint(
        "",
        "https://sync.example/sync.php",
        &expected_drop_pub,
        "https://sync.example/sync.php/"
    ));
    assert!(matches_sync_endpoint(
        &expected_drop_pub,
        "https://sync.example/sync.php",
        "",
        "https://sync.example/sync.php"
    ));
    assert!(!matches_sync_endpoint(
        "",
        "https://sync.example/sync.php",
        &expected_drop_pub,
        "https://other.example/sync.php"
    ));
    assert!(!matches_sync_endpoint("", "", "", ""));
}

#[test]
fn test_s05_f14_has_offline_cached_anchor_requires_preview_deletable_coverage() {
    // Invariant: has_offline_cached_anchor must stay false when cached anchor retention falls
    // short of preview deletable_ms ("P2Y"), and flip true once a covering anchor is registered.
    let dir = TempDirGuard::new("s05_f14_preview_del");
    let pw = "pw-s05-f14";
    let mut svc =
        crate::test_support::setup_test_app(&dir, "Alice", crate::test_support::ALICE_PHRASE, pw);
    svc.unlock_session(pw, 600).unwrap();

    let now_secs = sync_client::current_unix_timestamp();
    let short_ms = now_secs.saturating_add(30 * 86_400).saturating_mul(1000);
    let short_quarter = required_retention_quarter(short_ms).unwrap();

    let sk1 = SigningKey::from_bytes(&[131u8; 32]);
    let specs_short = vec![(
        &sk1,
        "https://short.example/sync.php".to_string(),
        "https://short.example/d".to_string(),
        NominatedBy::Creator,
    )];
    let nonce_short = [132u8; 32];
    let (_, short_manifest, short_tickets) =
        make_rev1_manifest_and_tickets(&svc, &nonce_short, 1, short_quarter, vec![], &specs_short);
    svc.register_l2_anchor_template_with_nonce(
        short_manifest,
        short_tickets,
        Some(&nonce_short),
        Some(pw),
    )
    .unwrap();

    let std_toml = human_money_core::test_utils::REGULAR_TEST_STANDARD_TOML.clone();
    let state = AppState::new(svc);
    {
        let mut s = state.lock_service().unwrap();
        let policy = state.get_or_load_security_policy(&mut s, Some(pw)).unwrap();
        let lc = InternalLifecycleState::default();
        let overview = build_lock_protection_overview_from_service(
            &state,
            &mut s,
            &policy,
            &lc,
            Some(&std_toml),
            Some("P2Y"),
            Some(pw),
        )
        .unwrap();
        assert!(
            !overview.has_offline_cached_anchor,
            "S05-F14: anchor covering only 30 days must NOT report has_offline_cached_anchor for P2Y voucher"
        );
        assert_eq!(overview.expected_source, "none");

        // Positive baseline: register a second rev1 creator anchor covering P2Y + retention
        let covering_ms = estimate_deletable_ms(now_secs, Some(&std_toml), Some("P2Y"));
        let covering_quarter = required_retention_quarter(covering_ms).unwrap();
        let nonce_long = [133u8; 32];
        let specs_long = vec![(
            &sk1,
            "https://long.example/sync.php".to_string(),
            "https://long.example/d".to_string(),
            NominatedBy::Creator,
        )];
        let (_, long_manifest, long_tickets) = make_rev1_manifest_and_tickets(
            &s,
            &nonce_long,
            1,
            covering_quarter,
            vec![],
            &specs_long,
        );
        s.register_l2_anchor_template_with_nonce(
            long_manifest,
            long_tickets,
            Some(&nonce_long),
            Some(pw),
        )
        .unwrap();

        let overview_covered = build_lock_protection_overview_from_service(
            &state,
            &mut s,
            &policy,
            &lc,
            Some(&std_toml),
            Some("P2Y"),
            Some(pw),
        )
        .unwrap();
        assert!(
            overview_covered.has_offline_cached_anchor,
            "covering P2Y anchor must be reported as offline cached anchor"
        );
        assert_eq!(overview_covered.expected_source, "cached");
    }
}

#[tokio::test]
async fn test_s05_f4_reconcile_restored_wallet_preserves_fork_or_stale_alert() {
    let dir = TempDirGuard::new("s05_f4_atomic_restore");
    let pw = "pw-s05-f4";
    let mut svc =
        crate::test_support::setup_test_app(&dir, "Alice", crate::test_support::ALICE_PHRASE, pw);
    svc.unlock_session(pw, 600).unwrap();
    let state = AppState::new(svc);
    let session = {
        let mut s = state.lock_service().unwrap();
        let mut lc = state
            .get_or_load_internal_lifecycle(&mut s, Some(pw))
            .unwrap();
        lc.pending_restore_l2_reconciliation = true;
        lc.wallet_sync_alert = Some(crate::settings::WalletSyncAlert {
            kind: "stale_local_backup".to_string(),
            mirror_write_url: "https://mirror.example/sync.php".to_string(),
            remote_epoch: Some(5),
            remote_tx_nonce: Some(12),
            local_epoch: 5,
            local_tx_nonce: 8,
            detected_at: "2026-11-21T12:00:00Z".to_string(),
            has_signed_ack_proof: true,
        });
        state.save_internal_lifecycle(&mut s, lc, Some(pw)).unwrap();
        state.session_token_for_service(&s).unwrap()
    };

    let cleared = reconcile_restored_wallet_if_pending(&state, &session, Some(pw))
        .await
        .unwrap();
    assert!(
        !cleared,
        "S05-F4: must NOT auto-clear pending_restore_l2_reconciliation while stale_local_backup alert is active"
    );
    let lc_after = state
        .get_or_load_internal_lifecycle_locked(Some(pw))
        .unwrap();
    assert!(lc_after.pending_restore_l2_reconciliation);
    assert_eq!(
        lc_after.wallet_sync_alert.as_ref().map(|a| a.kind.as_str()),
        Some("stale_local_backup"),
        "S05-F4: must preserve wallet_sync_alert"
    );

    // Positive baseline: clearing only the stale_local_backup alert lets reconciliation finish
    {
        let mut s = state.lock_service().unwrap();
        let mut lc = state
            .get_or_load_internal_lifecycle(&mut s, Some(pw))
            .unwrap();
        lc.wallet_sync_alert = None;
        state.save_internal_lifecycle(&mut s, lc, Some(pw)).unwrap();
    }
    let cleared_clean = reconcile_restored_wallet_if_pending(&state, &session, Some(pw))
        .await
        .unwrap();
    assert!(
        cleared_clean,
        "reconciliation must clear pending flag once alert is resolved"
    );
    let lc_final = state
        .get_or_load_internal_lifecycle_locked(Some(pw))
        .unwrap();
    assert!(!lc_final.pending_restore_l2_reconciliation);
}

#[tokio::test]
async fn test_s05_f5_check_voucher_l2_status_discovers_missing_manifest() {
    let dir = TempDirGuard::new("s05_f5_discover_missing");
    let pw = "pw-s05-f5";
    let std_toml = human_money_core::test_utils::REGULAR_TEST_STANDARD_TOML.clone();
    let mut svc =
        crate::test_support::setup_test_app(&dir, "Alice", crate::test_support::ALICE_PHRASE, pw);
    svc.unlock_session(pw, 600).unwrap();

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let write_url = format!("{base_url}/sync.php");
    let read_url = format!("{base_url}/d");

    let admin_sk = SigningKey::from_bytes(&[171u8; 32]);
    let lock_sk = SigningKey::from_bytes(&[172u8; 32]);
    let admin_pub = admin_sk.verifying_key().to_bytes();
    let lock_pub = lock_sk.verifying_key().to_bytes();
    let anchor_nonce = [173u8; 32];
    let retain_q = encode_quarter(2035, 4).unwrap();
    let creator_mig_pub = svc
        .with_wallet_and_identity(|_, id| {
            l2_gateway::derive_anchor_mig_signing_key(id, &anchor_nonce)
                .map(|k| k.verifying_key().to_bytes())
        })
        .unwrap()
        .unwrap();
    let manifest = AnchorManifest {
        revision: 1,
        threshold: 1,
        servers: vec![crate::sync_client::signed_server_entry_for_test(
            write_url.clone(),
            read_url.clone(),
            &admin_sk,
            lock_pub,
            NominatedBy::Creator,
        )],
        authority: AnchorAuthority {
            creator_mig_pub,
            cosigner_mig_pubs: vec![],
        },
        migration_chain: vec![],
        issued_at_ms: 1_760_000_000_000,
        retain_until_quarter: retain_q,
    };
    let anchor_id = manifest.rev1_anchor_id().unwrap();
    let anchor_hex = hex::encode(anchor_id);

    let my_id = svc.with_wallet(|w| w.get_user_id().to_string()).unwrap();
    // Intentionally do NOT register the manifest locally so disk & memory both lack it
    svc.create_new_voucher(
        &std_toml,
        NewVoucherData {
            creator_profile: PublicProfile {
                id: Some(my_id),
                ..Default::default()
            },
            nominal_value: ValueDefinition {
                amount: "25".into(),
                ..Default::default()
            },
            layer2_anchor: Some(anchor_id),
            ..Default::default()
        },
        Some(pw),
    )
    .unwrap();
    let local_id = svc
        .with_wallet_and_identity(|w, id| w.list_vouchers(id, None, None, None))
        .unwrap()[0]
        .local_instance_id
        .clone();

    let (del, _) = build_signed_probe_info_parts(&admin_sk, &lock_sk, &write_url, &read_url);
    let admin_hex = hex::encode(admin_pub);
    let lock_hex = hex::encode(lock_pub);
    let info_body = serde_json::json!({
        "version": 1,
        "drop_pub": admin_hex,
        "read_url": read_url,
        "channels": ["card", "wot", "backup", "post", "lock"],
        "lock": {
            "lock_pub": lock_hex,
            "max_retention_quarter": retain_q,
            "pow_base_bits": 8,
            "allow_pow_tickets": true,
            "ticket_pow_bits": 16,
            "delegation": del
        }
    })
    .to_string();

    let srv = spawn_manifest_discovery_server(
        listener,
        format!("/anchors/{anchor_hex}.bin"),
        serde_json::to_vec(&manifest).unwrap(),
        info_body,
    );

    let state = AppState::new(svc);
    {
        let mut s = state.lock_service().unwrap();
        let mut sp = state.get_or_load_security_policy(&mut s, Some(pw)).unwrap();
        sp.market_selected_syncs.push(
            humoco_market::DropDescriptor {
                write_url,
                read_url,
                slot_id: None,
                drop_pub: admin_hex,
            }
            .into(),
        );
        state.save_security_policy(&mut s, sp, Some(pw)).unwrap();
    }

    let dto = check_voucher_l2_status_impl(local_id, Some(pw.to_string()), &state)
        .await
        .expect("S05-F5: check_voucher_l2_status_impl must discover missing manifest instead of failing");
    assert_eq!(dto.status, "unspent");
    assert_eq!(dto.manifest_revision, Some(1));
    assert!(!dto.reduced_guarantor_protection);

    srv.shutdown().await;
}

#[test]
fn test_tiered_committee_sizing_and_guarantor_priority_sorting() {
    assert_eq!(tiered_committee_size_and_threshold(0), None);
    assert_eq!(tiered_committee_size_and_threshold(1), Some((1, 1)));
    assert_eq!(tiered_committee_size_and_threshold(2), Some((2, 2)));
    assert_eq!(tiered_committee_size_and_threshold(3), Some((3, 2)));
    assert_eq!(tiered_committee_size_and_threshold(4), Some((4, 3)));
    assert_eq!(tiered_committee_size_and_threshold(5), Some((5, 4)));
    assert_eq!(tiered_committee_size_and_threshold(8), Some((5, 4)));

    // 8 distinct candidates -> capped at 5 active servers (threshold 4), zero standby successors
    let candidates: Vec<(u8, [u8; 32], [u8; 32])> = (1u8..=8)
        .map(|i| (i, [i; 32], [i.saturating_add(100); 32]))
        .collect();
    let (active, threshold) = select_active_committee(candidates).unwrap();
    assert_eq!(active.len(), 5);
    assert_eq!(threshold, 4);
    assert_eq!(active[4].0, 5);

    // Law 3 app-level sorting rule: guarantors precede witness/notary co-signers stably
    let mut cosigners = vec![
        ("witness", 1),
        ("guarantor", 2),
        ("notary", 3),
        ("guarantor", 4),
    ];
    sort_cosigner_entries_guarantor_first(&mut cosigners, |(role, _)| *role == "guarantor");
    assert_eq!(
        cosigners,
        vec![
            ("guarantor", 2),
            ("guarantor", 4),
            ("witness", 1),
            ("notary", 3)
        ]
    );
}

#[test]
fn test_online_reuse_first_boundary_capacity_and_507_exclusion() {
    let dir = TempDirGuard::new("online_reuse_first");
    let pw = "pw-online-reuse";
    let mut svc =
        crate::test_support::setup_test_app(&dir, "Alice", crate::test_support::ALICE_PHRASE, pw);
    svc.unlock_session(pw, 600).unwrap();

    let retain_q = encode_quarter(2035, 4).unwrap();
    let deletable_ms = 1_760_000_000_000;
    let admin_sk1 = SigningKey::from_bytes(&[31u8; 32]);
    let lock_sk1 = SigningKey::from_bytes(&[32u8; 32]);
    let admin_sk2 = SigningKey::from_bytes(&[33u8; 32]);
    let lock_sk2 = SigningKey::from_bytes(&[34u8; 32]);
    let write1 = "https://reuse1.example/sync.php".to_string();
    let read1 = "https://reuse1.example/d".to_string();
    let write2 = "https://reuse2.example/sync.php".to_string();
    let read2 = "https://reuse2.example/d".to_string();

    let (del1, sig1) = build_signed_probe_info_parts(&admin_sk1, &lock_sk1, &write1, &read1);
    let (del2, sig2) = build_signed_probe_info_parts(&admin_sk2, &lock_sk2, &write2, &read2);
    let _ = (sig1, sig2);

    let creator_nonce = [0x77u8; 32];
    let creator_mig_pub = svc
        .with_authorized_identity(human_money_core::AccessMode::Full, Some(pw), |_, id| {
            Ok::<_, crate::models::FrontendError>(
                human_money_core::services::l2_gateway::derive_anchor_mig_signing_key(
                    id,
                    &creator_nonce,
                )
                .unwrap()
                .verifying_key()
                .to_bytes(),
            )
        })
        .unwrap()
        .unwrap();
    let manifest = AnchorManifest {
        revision: 1,
        threshold: 2,
        servers: vec![
            crate::sync_client::signed_server_entry_for_test(
                write1.clone(),
                read1.clone(),
                &admin_sk1,
                lock_sk1.verifying_key().to_bytes(),
                NominatedBy::Creator,
            ),
            crate::sync_client::signed_server_entry_for_test(
                write2.clone(),
                read2.clone(),
                &admin_sk2,
                lock_sk2.verifying_key().to_bytes(),
                NominatedBy::Creator,
            ),
        ],
        authority: AnchorAuthority {
            creator_mig_pub,
            cosigner_mig_pubs: vec![],
        },
        migration_chain: vec![],
        issued_at_ms: 1_760_000_000_000,
        retain_until_quarter: retain_q,
    };
    let aid = manifest.rev1_anchor_id().unwrap();
    let aid_hex = hex::encode(aid);

    let signed_ticket = |lck_sk: &SigningKey| {
        let mut t = GenesisTicket {
            anchor_id: aid,
            retain_until_quarter: retain_q,
            issued_at: 1_760_000_000,
            lock_pub: lck_sk.verifying_key().to_bytes(),
            bound_root_slot: None,
            sig: [0u8; 64],
        };
        t.sig = lck_sk.sign(&t.digest()).to_bytes();
        t
    };

    svc.register_l2_anchor_template_with_nonce(
        manifest.clone(),
        vec![signed_ticket(&lock_sk1), signed_ticket(&lock_sk2)],
        Some(&creator_nonce),
        Some(pw),
    )
    .unwrap();

    let mut policy = SecurityPolicy::default();
    let mut lc = InternalLifecycleState::default();
    let mut insert_probe =
        |adm_sk: &SigningKey, lck_sk: &SigningKey, del: sync_client::SyncLockDelegationDto| {
            let adm_hex = hex::encode(adm_sk.verifying_key().to_bytes());
            let lck_hex = hex::encode(lck_sk.verifying_key().to_bytes());
            policy.lock_trust_by_admin_pub.insert(adm_hex.clone(), true);
            let probe = FrontendLockServerProbeResult {
                write_url: del.write_url.clone(),
                read_url: del.read_url.clone(),
                drop_pub: adm_hex.clone(),
                admin_pub: adm_hex,
                lock_pub: lck_hex,
                delegation_valid: true,
                waf_probe_passed: true,
                selftest_passed: true,
                key_leak_safe: true,
                passed: true,
                latency_ms: 5,
                max_retention_quarter: retain_q,
                pow_base_bits: 0,
                allow_pow_tickets: true,
                ticket_pow_bits: 0,
                inode_warning: false,
                used_inodes: 1,
                max_inodes: 1000,
                max_entries_per_bucket: Some(1024),
                max_entries_per_bound_bucket: Some(512),
                probed_at_secs: 1_760_000_000,
                delegation: Some(del),
                error: None,
            };
            assert!(upsert_verified_lock_probe(&mut lc.l2_probe_cache, probe));
        };
    insert_probe(&admin_sk1, &lock_sk1, del1);
    insert_probe(&admin_sk2, &lock_sk2, del2);
    let offenders = humoco_wot::ServerOffenderList::new();

    // Positive baseline: 818/1024 entries (<80% = 819) IS reused when committee size >= min_active_servers
    let mut l2_lc = crate::l2_lifecycle::load_lifecycle_state(&mut svc, Some(pw)).unwrap();
    l2_lc
        .series_anchor_entries_used
        .insert(aid_hex.clone(), 818);
    crate::l2_lifecycle::save_lifecycle_state(&mut svc, &l2_lc, Some(pw)).unwrap();
    let reused = find_reusable_online_series_anchor(
        &mut svc,
        &policy,
        &lc,
        &offenders,
        deletable_ms,
        2,
        Some(pw),
    );
    assert_eq!(reused.as_ref().map(|(id, _)| *id), Some(aid));

    // Boundary: stronger committee (min_active_servers=3) refuses 2-server anchor
    assert!(
        find_reusable_online_series_anchor(
            &mut svc,
            &policy,
            &lc,
            &offenders,
            deletable_ms,
            3,
            Some(pw)
        )
        .is_none(),
        "stronger committee must trigger fresh anchor minting"
    );

    // Boundary: 819/1024 entries (>=80%) rolls over to None
    l2_lc
        .series_anchor_entries_used
        .insert(aid_hex.clone(), 819);
    crate::l2_lifecycle::save_lifecycle_state(&mut svc, &l2_lc, Some(pw)).unwrap();
    assert!(
        find_reusable_online_series_anchor(
            &mut svc,
            &policy,
            &lc,
            &offenders,
            deletable_ms,
            2,
            Some(pw)
        )
        .is_none(),
        "series anchor at >=80% capacity must not be reused"
    );

    // Boundary: reset usage below 80%, mark 507 full -> rolls over to None
    l2_lc.series_anchor_entries_used.insert(aid_hex.clone(), 10);
    l2_lc.full_series_anchors.insert(aid_hex);
    crate::l2_lifecycle::save_lifecycle_state(&mut svc, &l2_lc, Some(pw)).unwrap();
    assert!(
        find_reusable_online_series_anchor(
            &mut svc,
            &policy,
            &lc,
            &offenders,
            deletable_ms,
            2,
            Some(pw)
        )
        .is_none(),
        "series anchor marked 507 full must never be reused"
    );
}

struct F7RestoredFixture {
    restored: human_money_core::app_service::AppService,
    split_lid: String,
    hop_entry: LockEntry,
    hop_eh: [u8; 32],
    anchor_id: [u8; 32],
    rev1_manifest: AnchorManifest,
    creator_mig_sk: SigningKey,
}

#[allow(clippy::too_many_arguments)]
fn setup_restored_split_change_with_specs(
    dir_a: &TempDirGuard,
    dir_b: &TempDirGuard,
    pw: &str,
    sk1: &SigningKey,
    sk2: &SigningKey,
    sk3: &SigningKey,
    urls: [(String, String); 3],
) -> F7RestoredFixture {
    use human_money_core::models::backup::{BackupProtection, BackupRestoreCredentials};
    use human_money_core::models::signature::DetachedSignature;
    use human_money_core::test_utils::{self, setup_in_memory_wallet, ACTORS};
    use human_money_core::wallet::types::{MultiTransferRequest, SourceTransfer};
    use std::collections::HashMap;

    let std_toml = human_money_core::test_utils::REGULAR_TEST_STANDARD_TOML.clone();
    let std_uuid = human_money_core::test_utils::REGULAR_TEST_STANDARD
        .0
        .immutable
        .identity
        .uuid
        .clone();
    let standards = HashMap::from([(std_uuid, std_toml.clone())]);

    let mut svc =
        crate::test_support::setup_test_app(dir_a, "Alice", crate::test_support::ALICE_PHRASE, pw);
    svc.unlock_session(pw, 600).unwrap();

    let anchor_nonce = [47u8; 32];
    let creator_mig_sk = svc
        .with_wallet_and_identity(|_, id| {
            l2_gateway::derive_anchor_mig_signing_key(id, &anchor_nonce)
        })
        .unwrap()
        .unwrap();
    let retain_q = encode_quarter(2035, 4).unwrap();
    let specs = vec![
        (
            sk1,
            urls[0].0.clone(),
            urls[0].1.clone(),
            NominatedBy::Creator,
        ),
        (
            sk2,
            urls[1].0.clone(),
            urls[1].1.clone(),
            NominatedBy::Cosigner(0),
        ),
        (
            sk3,
            urls[2].0.clone(),
            urls[2].1.clone(),
            NominatedBy::Cosigner(0),
        ),
    ];
    let (anchor_id, manifest, tickets) = make_rev1_manifest_and_tickets(
        &svc,
        &anchor_nonce,
        2,
        retain_q,
        vec![SigningKey::from_bytes(&[99u8; 32])
            .verifying_key()
            .to_bytes()],
        &specs,
    );
    svc.register_l2_anchor_template_with_nonce(
        manifest.clone(),
        tickets,
        Some(&anchor_nonce),
        Some(pw),
    )
    .unwrap();

    let my_id = svc.with_wallet(|w| w.get_user_id().to_string()).unwrap();
    let v = svc
        .create_new_voucher(
            &std_toml,
            NewVoucherData {
                creator_profile: PublicProfile {
                    id: Some(my_id),
                    ..Default::default()
                },
                nominal_value: ValueDefinition {
                    amount: "50".into(),
                    ..Default::default()
                },
                layer2_anchor: Some(anchor_id),
                ..Default::default()
            },
            Some(pw),
        )
        .unwrap();
    let gsig = test_utils::create_guarantor_signature_with_time(
        &v,
        &ACTORS.male_guarantor.identity,
        "Martin",
        "guarantor",
        "1",
        &v.creation_date,
    );
    let gwallet = setup_in_memory_wallet(&ACTORS.male_guarantor.identity);
    let gsig_bytes = gwallet
        .create_detached_signature_response(
            &ACTORS.male_guarantor.identity,
            &v,
            DetachedSignature::new(gsig),
            None,
            human_money_core::ContainerConfig::Cleartext,
        )
        .unwrap();
    svc.process_and_attach_signature(&gsig_bytes, &standards, None, Some(pw))
        .unwrap();

    let v0_lid = svc
        .with_wallet(|w| w.voucher_store.vouchers.keys().next().unwrap().clone())
        .unwrap();
    svc.create_transfer_bundle_with_l2_intents(
        MultiTransferRequest::new(
            ACTORS.bob.identity.user_id.clone(),
            vec![SourceTransfer {
                local_instance_id: v0_lid,
                amount_to_send: "20".into(),
            }],
        ),
        &standards,
        None,
        Some(pw),
        0,
    )
    .unwrap();
    let intent = svc.unresolved_l2_send_intents().unwrap().remove(0);
    let split_lid = intent.created_change_local_id.clone().unwrap();
    let hop_entry = intent.entries.last().unwrap().clone();
    let hop_eh = hop_entry.entry_hash().unwrap();

    let backup = svc
        .create_differential_backup(None, BackupProtection::CustomBackupPassword(pw), Some(pw))
        .unwrap();
    let mut restored =
        crate::test_support::setup_test_app(dir_b, "Dummy", crate::test_support::BOB_PHRASE, pw);
    restored
        .restore_backup(
            &backup.encrypted_manifest_bytes,
            &backup.put_blobs,
            BackupRestoreCredentials::BackupPassword(pw),
            "pw-restored",
            "dev-f7".into(),
        )
        .unwrap();
    F7RestoredFixture {
        restored,
        split_lid,
        hop_entry,
        hop_eh,
        anchor_id,
        rev1_manifest: manifest,
        creator_mig_sk,
    }
}

fn setup_restored_split_change_for_f7(
    dir_a: &TempDirGuard,
    dir_b: &TempDirGuard,
    pw: &str,
) -> (
    human_money_core::app_service::AppService,
    String,
    LockEntry,
    [u8; 32],
) {
    let sk1 = SigningKey::from_bytes(&[21u8; 32]);
    let sk2 = SigningKey::from_bytes(&[22u8; 32]);
    let sk3 = SigningKey::from_bytes(&[23u8; 32]);
    let fx = setup_restored_split_change_with_specs(
        dir_a,
        dir_b,
        pw,
        &sk1,
        &sk2,
        &sk3,
        [
            (
                "http://127.0.0.1:18081/sync.php".into(),
                "http://127.0.0.1:18081/d".into(),
            ),
            (
                "http://127.0.0.1:18082/sync.php".into(),
                "http://127.0.0.1:18082/d".into(),
            ),
            (
                "http://127.0.0.1:18083/sync.php".into(),
                "http://127.0.0.1:18083/d".into(),
            ),
        ],
    );
    (fx.restored, fx.split_lid, fx.hop_entry, fx.hop_eh)
}

#[allow(clippy::too_many_arguments)]
fn spawn_mock_rotation_static_server(
    listener: tokio::net::TcpListener,
    admin_sk: SigningKey,
    lock_sk: SigningKey,
    wurl: String,
    rurl: String,
    retain_q: u16,
    hop_slot_hex: String,
    hop_wire: Option<Vec<u8>>,
    anchor_hex: String,
    rev2_manifest_json: Option<String>,
) -> MockServerHandle {
    use ed25519_dalek::Signer;
    use human_money_core::humoco_proto::{
        causal::LOCK_ENTRY_WIRE_LEN, decode_hex_fixed, derive_bucket, LockEntry, LockReceipt,
        LockReceiptKind,
    };
    use human_money_core::models::layer2_api::{SyncLockBatchRequest, SyncLockBatchResponse};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let (del, selftest) = build_signed_probe_info_parts(&admin_sk, &lock_sk, &wurl, &rurl);
    let admin_hex = hex::encode(admin_sk.verifying_key().as_bytes());
    let lock_pub = lock_sk.verifying_key().to_bytes();
    let lock_hex = hex::encode(lock_pub);
    let anchor_id_bytes = decode_hex_fixed::<32>(&anchor_hex).unwrap();
    let bucket = derive_bucket(&anchor_id_bytes, &lock_pub);
    let stop = Arc::new(AtomicBool::new(false));
    let stop_flag = Arc::clone(&stop);

    let join = tokio::spawn(async move {
        loop {
            let accept = tokio::time::timeout(Duration::from_millis(40), listener.accept()).await;
            let Ok(Ok((mut stream, _))) = accept else {
                if stop_flag.load(Ordering::Relaxed) {
                    break;
                }
                continue;
            };
            let mut raw_buf = Vec::with_capacity(8192);
            let mut tmp = [0u8; 8192];
            let mut expected_total: Option<usize> = None;
            loop {
                let n = stream.read(&mut tmp).await.unwrap_or(0);
                if n == 0 {
                    break;
                }
                raw_buf.extend_from_slice(&tmp[..n]);
                if expected_total.is_none() {
                    if let Some(hdr_end) = raw_buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head_str = String::from_utf8_lossy(&raw_buf[..hdr_end]);
                        let content_len = head_str
                            .lines()
                            .find_map(|line| {
                                let (k, v) = line.split_once(':')?;
                                k.trim()
                                    .eq_ignore_ascii_case("content-length")
                                    .then(|| v.trim().parse::<usize>().ok())
                                    .flatten()
                            })
                            .unwrap_or(0);
                        expected_total = Some(hdr_end + 4 + content_len);
                    }
                }
                if let Some(total) = expected_total {
                    if raw_buf.len() >= total {
                        break;
                    }
                }
                if raw_buf.len() >= 262_144 {
                    break;
                }
            }
            let raw = String::from_utf8_lossy(&raw_buf);
            let (head, body) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
            let first_line = head.lines().next().unwrap_or("");
            let method = first_line.split_whitespace().next().unwrap_or("");
            let path = first_line.split_whitespace().nth(1).unwrap_or("");

            if path.contains("info") {
                let body = serde_json::json!({
                    "drop_pub": admin_hex,
                    "read_url": rurl,
                    "lock": {
                        "lock_pub": lock_hex,
                        "max_retention_quarter": retain_q,
                        "pow_base_bits": 0,
                        "allow_pow_tickets": false,
                        "ticket_pow_bits": 16,
                        "used_inodes": 10,
                        "max_inodes": 50_000,
                        "inode_warning": false,
                        "delegation": del,
                        "selftest": selftest,
                    }
                })
                .to_string();
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(resp.as_bytes()).await;
            } else if path.contains(&format!("anchors/{anchor_hex}.bin")) {
                if let Some(ref m_json) = rev2_manifest_json {
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                        m_json.len(),
                        m_json
                    );
                    let _ = stream.write_all(resp.as_bytes()).await;
                } else {
                    let _ = stream
                        .write_all(
                            b"HTTP/1.1 404 Not Found\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
                        )
                        .await;
                }
            } else if method == "POST" && path.contains("?lock") {
                if hop_wire.is_none() {
                    let _ = stream
                        .write_all(
                            b"HTTP/1.1 404 Not Found\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
                        )
                        .await;
                } else {
                    let req: SyncLockBatchRequest = serde_json::from_str(body).unwrap();
                    let req_rev = req
                        .manifest
                        .as_ref()
                        .map(|m| m.revision)
                        .or_else(|| req.known_head_receipt.as_ref().map(|r| r.manifest_revision))
                        .unwrap_or(1);
                    if rev2_manifest_json.is_some() && req_rev < 2 {
                        let err_body = r#"{"error":"epoch_frozen"}"#;
                        let resp = format!(
                            "HTTP/1.1 409 Conflict\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                            err_body.len(),
                            err_body
                        );
                        let _ = stream.write_all(resp.as_bytes()).await;
                    } else {
                        let receipts: Vec<LockReceipt> = req
                            .entries
                            .iter()
                            .enumerate()
                            .map(|(i, hex_str)| {
                                let wire =
                                    decode_hex_fixed::<LOCK_ENTRY_WIRE_LEN>(hex_str).unwrap();
                                let entry = LockEntry::from_wire_bytes(&wire).unwrap();
                                let mut r = LockReceipt {
                                    kind: LockReceiptKind::FirstWrite,
                                    lock_pub,
                                    bucket,
                                    slot: entry.slot,
                                    child_lock: entry.child_lock,
                                    entry_hash: entry.entry_hash().unwrap(),
                                    retain_until_quarter: retain_q,
                                    manifest_revision: req_rev,
                                    write_seq: (i as u64) + 1,
                                    bucket_head: [9u8; 32],
                                    recipient_nonce: req.recipient_nonce,
                                    sig: [0u8; 64],
                                };
                                r.sig = lock_sk.sign(&r.digest()).to_bytes();
                                r
                            })
                            .collect();
                        let resp_body = serde_json::to_string(&SyncLockBatchResponse {
                            status: "ok".into(),
                            bucket,
                            retain_until_quarter: retain_q,
                            receipts,
                            conflict: None,
                        })
                        .unwrap();
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                            resp_body.len(),
                            resp_body
                        );
                        let _ = stream.write_all(resp.as_bytes()).await;
                    }
                }
            } else if path.contains(&hop_slot_hex) {
                if let Some(ref wire) = hop_wire {
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\n\r\n",
                        wire.len()
                    );
                    let _ = stream.write_all(head.as_bytes()).await;
                    let _ = stream.write_all(wire).await;
                } else {
                    let _ = stream
                        .write_all(
                            b"HTTP/1.1 404 Not Found\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
                        )
                        .await;
                }
            } else {
                let _ = stream
                    .write_all(
                        b"HTTP/1.1 404 Not Found\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
                    )
                    .await;
            }
        }
    });

    MockServerHandle {
        stop,
        join: Some(join),
    }
}

fn build_rev2_manifest_for_rotation_test(
    fx: &F7RestoredFixture,
    sk2: &SigningKey,
    sk3: &SigningKey,
    sk4: &SigningKey,
    u4: (String, String),
) -> AnchorManifest {
    use human_money_core::humoco_proto::{
        CommitteeSignature, ImportAck, MigrationCert, MigrationProposal, ProposalInitiator,
    };

    let s4_entry = crate::sync_client::signed_server_entry_for_test(
        u4.0,
        u4.1,
        sk4,
        sk4.verifying_key().to_bytes(),
        NominatedBy::Creator,
    );
    let rev2_servers = vec![
        s4_entry,
        fx.rev1_manifest.servers[1].clone(),
        fx.rev1_manifest.servers[2].clone(),
    ];
    let retain_q = fx.rev1_manifest.retain_until_quarter;
    let proposed_at = fx.rev1_manifest.issued_at_ms / 1000 + 60;
    let mut proposal = MigrationProposal {
        anchor_id: fx.anchor_id,
        from_rev: 1,
        to_rev: 2,
        new_threshold: 2,
        new_servers: rev2_servers,
        retain_until_quarter: retain_q,
        proposed_at,
        initiator: ProposalInitiator::Creator,
        proposer_sig: [0u8; 64],
        cosigner_cosigs: vec![],
    };
    proposal.proposer_sig = fx
        .creator_mig_sk
        .sign(&proposal.core_digest().unwrap())
        .to_bytes();
    let prop_hash = proposal.core_digest().unwrap();
    let imported_state_hash = [0x55u8; 32];
    let import_acks: Vec<_> = [sk2, sk3, sk4]
        .into_iter()
        .map(|sk| {
            let mut ack = ImportAck {
                anchor_id: fx.anchor_id,
                proposal_hash: prop_hash,
                to_rev: 2,
                imported_state_hash,
                retain_until_quarter: retain_q,
                lock_pub: sk.verifying_key().to_bytes(),
                acked_at: proposed_at + 10,
                sig: [0u8; 64],
            };
            ack.sig = sk.sign(&ack.digest()).to_bytes();
            ack
        })
        .collect();
    let commit_digest =
        MigrationCert::commit_digest(&fx.anchor_id, &prop_hash, 2, &imported_state_hash);
    let commit_sigs: Vec<_> = [sk2, sk3]
        .into_iter()
        .map(|sk| CommitteeSignature {
            lock_pub: sk.verifying_key().to_bytes(),
            committed_at: proposed_at + 20,
            sig: sk.sign(&commit_digest).to_bytes(),
        })
        .collect();
    MigrationCert {
        anchor_id: fx.anchor_id,
        genesis_manifest: Some(Box::new(fx.rev1_manifest.clone())),
        proposal,
        imported_state_hash,
        import_acks,
        commit_sigs,
    }
    .verify_step(&fx.anchor_id, &fx.rev1_manifest)
    .unwrap()
    .0
}

fn pin_trusted_mock_servers_in_app_state(
    state: &AppState,
    password: &str,
    servers: &[(&SigningKey, &(String, String))],
    retain_q: u16,
) -> crate::session::SessionToken {
    let mut s = state.lock_service().unwrap();
    let mut sp = state
        .get_or_load_security_policy(&mut s, Some(password))
        .unwrap();
    let mut lc = state
        .get_or_load_internal_lifecycle(&mut s, Some(password))
        .unwrap();
    for (sk, (wurl, rurl)) in servers {
        let admin_hex = hex::encode(sk.verifying_key().to_bytes());
        sp.lock_trust_by_admin_pub.insert(admin_hex.clone(), true);
        sp.market_selected_syncs.push(
            humoco_market::DropDescriptor {
                write_url: wurl.clone(),
                read_url: rurl.clone(),
                slot_id: None,
                drop_pub: admin_hex.clone(),
            }
            .into(),
        );
        let (del, _) = build_signed_probe_info_parts(sk, sk, wurl, rurl);
        let inserted = upsert_verified_lock_probe(
            &mut lc.l2_probe_cache,
            FrontendLockServerProbeResult {
                write_url: wurl.clone(),
                read_url: rurl.clone(),
                drop_pub: admin_hex.clone(),
                admin_pub: admin_hex,
                lock_pub: hex::encode(sk.verifying_key().to_bytes()),
                delegation_valid: true,
                waf_probe_passed: true,
                selftest_passed: true,
                key_leak_safe: true,
                passed: true,
                latency_ms: 5,
                max_retention_quarter: retain_q,
                pow_base_bits: 0,
                allow_pow_tickets: false,
                ticket_pow_bits: 16,
                inode_warning: false,
                used_inodes: 10,
                max_inodes: 50_000,
                max_entries_per_bucket: Some(1024),
                max_entries_per_bound_bucket: Some(512),
                probed_at_secs: 1_760_000_000,
                delegation: Some(del),
                error: None,
            },
        );
        assert!(inserted);
    }
    state
        .save_security_policy(&mut s, sp, Some(password))
        .unwrap();
    state
        .save_internal_lifecycle(&mut s, lc, Some(password))
        .unwrap();
    state.session_token_for_service(&s).unwrap()
}

#[tokio::test]
async fn wave3_f7_partial_rotation_triggers_manifest_discovery_and_unlocks_restored_split_change() {
    use human_money_core::wallet::instance::VoucherStatus;

    let dir_a = TempDirGuard::new("f7_rot_a");
    let dir_b = TempDirGuard::new("f7_rot_b");
    let pw = "pw-f7-rot";

    let sk1 = SigningKey::from_bytes(&[31u8; 32]);
    let sk2 = SigningKey::from_bytes(&[32u8; 32]);
    let sk3 = SigningKey::from_bytes(&[33u8; 32]);
    let sk4 = SigningKey::from_bytes(&[34u8; 32]);

    let l1 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let l2 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let l3 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let l4 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url_pair = |port: u16| {
        (
            format!("http://127.0.0.1:{port}/sync.php"),
            format!("http://127.0.0.1:{port}/d"),
        )
    };
    let u1 = url_pair(l1.local_addr().unwrap().port());
    let u2 = url_pair(l2.local_addr().unwrap().port());
    let u3 = url_pair(l3.local_addr().unwrap().port());
    let u4 = url_pair(l4.local_addr().unwrap().port());

    let fx = setup_restored_split_change_with_specs(
        &dir_a,
        &dir_b,
        pw,
        &sk1,
        &sk2,
        &sk3,
        [u1.clone(), u2.clone(), u3.clone()],
    );
    let rev2_manifest = build_rev2_manifest_for_rotation_test(&fx, &sk2, &sk3, &sk4, u4.clone());

    let retain_q = fx.rev1_manifest.retain_until_quarter;
    let hop_wire = fx.hop_entry.to_wire_bytes().unwrap();
    let hop_file_for = |sk: &SigningKey| {
        format!(
            "{}.lock",
            hex::encode(human_money_core::humoco_proto::derive_slot_file_id(
                &fx.hop_entry.slot,
                &sk.verifying_key().to_bytes(),
            ))
        )
    };
    let anchor_hex = hex::encode(fx.anchor_id);
    let rev2_json = serde_json::to_string(&rev2_manifest).unwrap();

    // S1 is retired/404; S2 & S3 return hop_entry (partial 2/3 match on rev 1!) AND serve rev-2 manifest;
    // S4 serves hop_entry + rev-2 manifest (making rev 2 [S4, S2, S3] full 3/3!).
    let h1 = spawn_mock_rotation_static_server(
        l1,
        sk1.clone(),
        sk1.clone(),
        u1.0.clone(),
        u1.1.clone(),
        retain_q,
        hop_file_for(&sk1),
        None,
        anchor_hex.clone(),
        None,
    );
    let h2 = spawn_mock_rotation_static_server(
        l2,
        sk2.clone(),
        sk2.clone(),
        u2.0.clone(),
        u2.1.clone(),
        retain_q,
        hop_file_for(&sk2),
        Some(hop_wire.to_vec()),
        anchor_hex.clone(),
        Some(rev2_json.clone()),
    );
    let h3 = spawn_mock_rotation_static_server(
        l3,
        sk3.clone(),
        sk3.clone(),
        u3.0.clone(),
        u3.1.clone(),
        retain_q,
        hop_file_for(&sk3),
        Some(hop_wire.to_vec()),
        anchor_hex.clone(),
        Some(rev2_json.clone()),
    );
    let h4 = spawn_mock_rotation_static_server(
        l4,
        sk4.clone(),
        sk4.clone(),
        u4.0.clone(),
        u4.1.clone(),
        retain_q,
        hop_file_for(&sk4),
        Some(hop_wire.to_vec()),
        anchor_hex.clone(),
        Some(rev2_json),
    );

    let state = AppState::new(fx.restored);
    let session = pin_trusted_mock_servers_in_app_state(
        &state,
        "pw-restored",
        &[(&sk1, &u1), (&sk2, &u2), (&sk3, &u3), (&sk4, &u4)],
        retain_q,
    );
    let summary = reconcile_vouchers_via_static_locks(&state, &session, None, Some("pw-restored"))
        .await
        .unwrap();
    h1.shutdown().await;
    h2.shutdown().await;
    h3.shutdown().await;
    h4.shutdown().await;

    assert!(
        summary.all_resolved,
        "Partial rev-1 committee overlap must trigger manifest discovery and resolve restored split change, got: {summary:?}"
    );
    let (status_after, rev_after, hop_after) = state
        .lock_service()
        .unwrap()
        .with_wallet_and_identity(|w, id| {
            (
                w.voucher_store.vouchers[&fx.split_lid].status.clone(),
                w.profile
                    .l2_anchor_manifests
                    .get(&anchor_hex)
                    .map(|m| m.revision),
                w.unfinalized_own_split_change_hop_index(id, &fx.split_lid),
            )
        })
        .unwrap();
    assert_eq!(rev_after, Some(2));
    assert_eq!(hop_after, None);
    assert_eq!(status_after, VoucherStatus::Active);
}

fn build_signed_chain_receipts_for_test(
    anchor_id: &[u8; 32],
    manifest: &AnchorManifest,
    entries: &[human_money_core::humoco_proto::causal::LockEntry],
    nonce: [u8; 32],
    signers: &[&SigningKey],
) -> Vec<human_money_core::humoco_proto::LockReceipt> {
    use ed25519_dalek::Signer;
    use human_money_core::humoco_proto::{derive_bucket, LockReceipt, LockReceiptKind};

    let mut receipts = Vec::new();
    for (s_idx, sk) in signers.iter().enumerate() {
        let lock_pub = sk.verifying_key().to_bytes();
        let bucket = derive_bucket(anchor_id, &lock_pub);
        for (e_idx, entry) in entries.iter().enumerate() {
            let mut r = LockReceipt {
                kind: LockReceiptKind::FirstWrite,
                lock_pub,
                bucket,
                slot: entry.slot,
                child_lock: entry.child_lock,
                entry_hash: entry.entry_hash().unwrap(),
                retain_until_quarter: manifest.retain_until_quarter,
                manifest_revision: manifest.revision,
                write_seq: ((s_idx * 10 + e_idx + 1) as u64),
                bucket_head: [9u8; 32],
                recipient_nonce: nonce,
                sig: [0u8; 64],
            };
            r.sig = sk.sign(&r.digest()).to_bytes();
            receipts.push(r);
        }
    }
    receipts
}

#[test]
fn wave3_f7_signed_chain_confirm_finalizes_own_split_change_before_outgoing_unlock() {
    use human_money_core::services::l2_gateway;
    use human_money_core::wallet::instance::{PendingRestoreStatus, VoucherStatus};
    use human_money_core::L2ProcessingOutcome;

    let dir_a = TempDirGuard::new("f7_app_a");
    let dir_b = TempDirGuard::new("f7_app_b");
    let pw = "pw-f7-app";
    let sk1 = SigningKey::from_bytes(&[21u8; 32]);
    let sk2 = SigningKey::from_bytes(&[22u8; 32]);
    let sk3 = SigningKey::from_bytes(&[23u8; 32]);
    let (mut restored, split_lid, _hop_entry, _hop_eh) =
        setup_restored_split_change_for_f7(&dir_a, &dir_b, pw);

    let outgoing_404 = StaticSlotProbeResult {
        candidate_entries: vec![],
        responded_404: 3,
        total_servers: 3,
        threshold: 2,
        any_server_answered: true,
    };

    // Wave-5 #9 positive gate: unsigned outgoing probe must NOT unlock unfinalized split-change.
    let out_blocked = reconcile_static_probe_on_service(
        &mut restored,
        &split_lid,
        &outgoing_404,
        DEFAULT_LOCK_POW_BASE_BITS,
        Some("pw-restored"),
    )
    .unwrap();
    assert!(matches!(
        out_blocked,
        StaticVoucherReconcileOutcome::Resolved(ref res)
            if matches!(**res, VoucherReconciliationResult::Inconclusive { .. })
    ));
    assert!(matches!(
        restored
            .with_wallet(|w| w.voucher_store.vouchers[&split_lid].status.clone())
            .unwrap(),
        VoucherStatus::PendingReconciliation {
            has_l2_anchor: true,
            restore_status: PendingRestoreStatus::Active
        }
    ));

    let (anchor_id, manifest, entries) = restored
        .with_wallet(|w| {
            let inst = &w.voucher_store.vouchers[&split_lid];
            let anchor_id = inst.voucher.layer2_anchor.unwrap();
            let manifest = w.profile.l2_anchor_manifests[&hex::encode(anchor_id)].clone();
            let init_t_id = inst.voucher.transactions.first().unwrap().t_id.clone();
            let init_mig_sig = w
                .profile
                .l2_root_mig_sigs
                .get(&init_t_id)
                .and_then(|h| decode_hex_fixed::<64>(h).ok());
            let entries = l2_gateway::build_voucher_lock_batch(
                &inst.voucher,
                0,
                &w.profile.l2_causal_outputs,
                init_mig_sig,
                DEFAULT_LOCK_POW_BASE_BITS,
            )
            .unwrap();
            (anchor_id, manifest, entries)
        })
        .unwrap();

    let nonce = [77u8; 32];
    let receipts = build_signed_chain_receipts_for_test(
        &anchor_id,
        &manifest,
        &entries,
        nonce,
        &[&sk1, &sk2, &sk3],
    );

    let pk1 = sk1.verifying_key().to_bytes();
    let pk2 = sk2.verifying_key().to_bytes();
    let pk3 = sk3.verifying_key().to_bytes();
    let yellow_out = restored
        .confirm_voucher_chain_l2(
            &split_lid,
            &manifest,
            &nonce,
            &receipts,
            &[],
            &[pk1],
            &[],
            &[],
            &[],
            Some("pw-restored"),
        )
        .unwrap();
    assert!(matches!(yellow_out, L2ProcessingOutcome::Yellow { .. }));

    let confirmed_out = restored
        .confirm_voucher_chain_l2(
            &split_lid,
            &manifest,
            &nonce,
            &receipts,
            &[],
            &[pk1, pk2, pk3],
            &[],
            &[],
            &[],
            Some("pw-restored"),
        )
        .unwrap();
    assert!(matches!(
        confirmed_out,
        L2ProcessingOutcome::Confirmed { .. }
    ));
    assert_eq!(
        restored
            .with_wallet_and_identity(
                |w, id| w.unfinalized_own_split_change_hop_index(id, &split_lid)
            )
            .unwrap(),
        None
    );

    let out_unlock = reconcile_static_probe_on_service(
        &mut restored,
        &split_lid,
        &outgoing_404,
        DEFAULT_LOCK_POW_BASE_BITS,
        Some("pw-restored"),
    )
    .unwrap();
    assert!(matches!(
        out_unlock,
        StaticVoucherReconcileOutcome::Resolved(ref res) if matches!(**res, VoucherReconciliationResult::UnspentSafe)
    ));
    assert_eq!(
        restored
            .with_wallet(|w| w.voucher_store.vouchers[&split_lid].status.clone())
            .unwrap(),
        VoucherStatus::Active
    );
}

#[derive(Clone, Copy)]
enum MockLockPostMode {
    Ok,
    Fail500,
    Equivocate,
}

fn spawn_mock_quarantine_heal_server(
    listener: tokio::net::TcpListener,
    admin_sk: SigningKey,
    lock_sk: SigningKey,
    wurl: String,
    rurl: String,
    retain_q: u16,
    mode: MockLockPostMode,
) -> MockServerHandle {
    use human_money_core::humoco_proto::{LockReceipt, LockReceiptKind};
    use human_money_core::models::layer2_api::{SyncLockBatchRequest, SyncLockBatchResponse};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let (del, selftest) = build_signed_probe_info_parts(&admin_sk, &lock_sk, &wurl, &rurl);
    let admin_hex = hex::encode(admin_sk.verifying_key().as_bytes());
    let lock_pub = lock_sk.verifying_key().to_bytes();
    let lock_hex = hex::encode(lock_pub);
    let stop = Arc::new(AtomicBool::new(false));
    let stop_flag = Arc::clone(&stop);

    let join = tokio::spawn(async move {
        loop {
            let accept = tokio::time::timeout(Duration::from_millis(40), listener.accept()).await;
            let Ok(Ok((mut stream, _))) = accept else {
                if stop_flag.load(Ordering::Relaxed) {
                    break;
                }
                continue;
            };
            let mut raw_buf = Vec::with_capacity(8192);
            let mut tmp = [0u8; 8192];
            let mut expected_total: Option<usize> = None;
            loop {
                let n = stream.read(&mut tmp).await.unwrap_or(0);
                if n == 0 {
                    break;
                }
                raw_buf.extend_from_slice(&tmp[..n]);
                if expected_total.is_none() {
                    if let Some(hdr_end) = raw_buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head_str = String::from_utf8_lossy(&raw_buf[..hdr_end]);
                        let content_len = head_str
                            .lines()
                            .find_map(|line| {
                                let (k, v) = line.split_once(':')?;
                                k.trim()
                                    .eq_ignore_ascii_case("content-length")
                                    .then(|| v.trim().parse::<usize>().ok())
                                    .flatten()
                            })
                            .unwrap_or(0);
                        expected_total = Some(hdr_end + 4 + content_len);
                    }
                }
                if let Some(total) = expected_total {
                    if raw_buf.len() >= total {
                        break;
                    }
                }
                if raw_buf.len() >= 262_144 {
                    break;
                }
            }
            let raw = String::from_utf8_lossy(&raw_buf);
            let (head, body) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
            let first_line = head.lines().next().unwrap_or("");
            let method = first_line.split_whitespace().next().unwrap_or("");
            let path = first_line.split_whitespace().nth(1).unwrap_or("");

            let (status, resp_body) = if path.contains("info") {
                (
                    "200 OK",
                    serde_json::json!({
                        "drop_pub": admin_hex,
                        "read_url": rurl,
                        "lock": {
                            "lock_pub": lock_hex,
                            "max_retention_quarter": retain_q,
                            "pow_base_bits": 0,
                            "allow_pow_tickets": false,
                            "ticket_pow_bits": 16,
                            "used_inodes": 10,
                            "max_inodes": 50_000,
                            "inode_warning": false,
                            "delegation": del,
                            "selftest": selftest,
                        }
                    })
                    .to_string(),
                )
            } else if method == "POST" && path.contains("?lock") {
                if matches!(mode, MockLockPostMode::Fail500) {
                    (
                        "500 Internal Server Error",
                        r#"{"error":"lock_post_rejected"}"#.to_string(),
                    )
                } else {
                    let req: SyncLockBatchRequest = serde_json::from_str(body).unwrap();
                    let mut receipts: Vec<LockReceipt> = req
                        .entries
                        .iter()
                        .enumerate()
                        .map(|(i, hex_str)| {
                            let wire = decode_hex_fixed::<
                                { human_money_core::humoco_proto::causal::LOCK_ENTRY_WIRE_LEN },
                            >(hex_str)
                            .unwrap();
                            let entry = LockEntry::from_wire_bytes(&wire).unwrap();
                            let mut r = LockReceipt {
                                kind: LockReceiptKind::FirstWrite,
                                lock_pub,
                                bucket: req.bucket,
                                slot: entry.slot,
                                child_lock: entry.child_lock,
                                entry_hash: entry.entry_hash().unwrap(),
                                retain_until_quarter: retain_q,
                                manifest_revision: 1,
                                write_seq: (i as u64) + 1,
                                bucket_head: [9u8; 32],
                                recipient_nonce: req.recipient_nonce,
                                sig: [0u8; 64],
                            };
                            r.sig = lock_sk.sign(&r.digest()).to_bytes();
                            r
                        })
                        .collect();
                    if matches!(mode, MockLockPostMode::Equivocate) {
                        if let Some(first) = receipts.first().cloned() {
                            let mut equiv = LockReceipt {
                                entry_hash: [0xAAu8; 32],
                                write_seq: first.write_seq + 100,
                                bucket_head: [0xBBu8; 32],
                                sig: [0u8; 64],
                                ..first
                            };
                            equiv.sig = lock_sk.sign(&equiv.digest()).to_bytes();
                            receipts.push(equiv);
                        }
                    }
                    (
                        "200 OK",
                        serde_json::to_string(&SyncLockBatchResponse {
                            status: "ok".into(),
                            bucket: req.bucket,
                            retain_until_quarter: retain_q,
                            receipts,
                            conflict: None,
                        })
                        .unwrap(),
                    )
                }
            } else {
                ("404 Not Found", String::new())
            };

            let resp = format!(
                "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{resp_body}",
                resp_body.len()
            );
            let _ = stream.write_all(resp.as_bytes()).await;
        }
    });

    MockServerHandle {
        stop,
        join: Some(join),
    }
}

async fn setup_offline_quarantined_voucher_for_heal_test(
    tag: &str,
    pw: &str,
    mode: MockLockPostMode,
) -> (TempDirGuard, AppState, String, MockServerHandle) {
    setup_offline_quarantined_voucher_for_heal_test_impl(tag, pw, mode, false).await
}

async fn setup_offline_quarantined_voucher_for_heal_test_impl(
    tag: &str,
    pw: &str,
    mode: MockLockPostMode,
    make_active_zombie: bool,
) -> (TempDirGuard, AppState, String, MockServerHandle) {
    let dir = TempDirGuard::new(tag);
    let std_toml = human_money_core::test_utils::REGULAR_TEST_STANDARD_TOML.clone();
    let standards =
        std::collections::HashMap::from([("REGULAR-TEST-V1".to_string(), std_toml.clone())]);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let write_url = format!("{base_url}/sync.php");
    let read_url = format!("{base_url}/d");
    let admin_sk = SigningKey::from_bytes(&[201u8; 32]);
    let lock_sk = SigningKey::from_bytes(&[202u8; 32]);
    let retain_q = encode_quarter(2035, 4).unwrap();
    let srv = spawn_mock_quarantine_heal_server(
        listener,
        admin_sk.clone(),
        lock_sk.clone(),
        write_url.clone(),
        read_url.clone(),
        retain_q,
        mode,
    );

    let mut alice = crate::test_support::setup_test_app(
        &dir.join("alice"),
        "Alice",
        crate::test_support::ALICE_PHRASE,
        pw,
    );
    alice.unlock_session(pw, 600).unwrap();
    let anchor_nonce = [203u8; 32];
    let (anchor_id, manifest, tickets) = make_rev1_manifest_and_tickets(
        &alice,
        &anchor_nonce,
        1,
        retain_q,
        vec![],
        &[(
            &lock_sk,
            write_url.clone(),
            read_url.clone(),
            NominatedBy::Creator,
        )],
    );
    // Align manifest server entry's admin_pub with admin_sk and re-sign locator with admin_sk
    let mut aligned_manifest = manifest;
    aligned_manifest.servers[0] = crate::sync_client::signed_server_entry_for_test(
        write_url.clone(),
        read_url.clone(),
        &admin_sk,
        lock_sk.verifying_key().to_bytes(),
        NominatedBy::Creator,
    );
    let aligned_aid = aligned_manifest.rev1_anchor_id().unwrap();
    let mut ticket = GenesisTicket {
        anchor_id: aligned_aid,
        retain_until_quarter: retain_q,
        issued_at: 1_760_000_000,
        lock_pub: lock_sk.verifying_key().to_bytes(),
        sig: [0u8; 64],
        bound_root_slot: None,
    };
    ticket.sig = lock_sk.sign(&ticket.digest()).to_bytes();
    let _ = (anchor_id, tickets);

    alice
        .register_l2_anchor_template_with_nonce(
            aligned_manifest.clone(),
            vec![ticket],
            Some(&anchor_nonce),
            Some(pw),
        )
        .unwrap();
    let alice_id = alice.with_wallet(|w| w.get_user_id().to_string()).unwrap();
    let base_now = human_money_core::services::utils::now_utc();
    struct ResetMockTimeGuard;
    impl Drop for ResetMockTimeGuard {
        fn drop(&mut self) {
            human_money_core::services::utils::set_mock_time(None);
        }
    }
    let _reset_mock = ResetMockTimeGuard;
    if make_active_zombie {
        human_money_core::services::utils::set_mock_time(Some(
            (base_now - chrono::Duration::seconds(120))
                .to_rfc3339_opts(chrono::SecondsFormat::Micros, true),
        ));
    }
    alice
        .create_new_voucher(
            &std_toml,
            NewVoucherData {
                creator_profile: PublicProfile {
                    id: Some(alice_id.clone()),
                    ..Default::default()
                },
                nominal_value: ValueDefinition {
                    amount: "50".into(),
                    ..Default::default()
                },
                layer2_anchor: Some(aligned_aid),
                ..Default::default()
            },
            Some(pw),
        )
        .unwrap();
    let a_lid = alice
        .with_wallet(|w| w.voucher_store.vouchers.keys().next().unwrap().clone())
        .unwrap();

    let mut bob = crate::test_support::setup_test_app(
        &dir.join("bob"),
        "Bob",
        crate::test_support::BOB_PHRASE,
        pw,
    );
    bob.unlock_session(pw, 600).unwrap();
    let bob_id = bob.with_wallet(|w| w.get_user_id().to_string()).unwrap();

    let v_earlier = if make_active_zombie {
        let bob_identity = bob.get_unlocked_mut_for_test().1.clone();
        let backup = alice
            .create_differential_backup(
                None,
                human_money_core::models::backup::BackupProtection::CustomBackupPassword(pw),
                Some(pw),
            )
            .unwrap();
        let mut alice_dup = crate::test_support::setup_test_app(
            &dir.join("alice_dup"),
            "AliceDup",
            crate::test_support::ALICE_PHRASE,
            pw,
        );
        alice_dup
            .restore_backup(
                &backup.encrypted_manifest_bytes,
                &backup.put_blobs,
                human_money_core::models::backup::BackupRestoreCredentials::BackupPassword(pw),
                pw,
                "dev-dup".into(),
            )
            .unwrap();
        alice_dup
            .get_unlocked_mut_for_test()
            .0
            .voucher_store
            .vouchers
            .get_mut(&a_lid)
            .unwrap()
            .status = human_money_core::wallet::instance::VoucherStatus::Active;
        alice_dup.flush_wallet_and_seal_for_test(Some(pw)).unwrap();
        human_money_core::services::utils::set_mock_time(Some(
            (base_now - chrono::Duration::seconds(60))
                .to_rfc3339_opts(chrono::SecondsFormat::Micros, true),
        ));
        let earlier_transfer = alice_dup
            .create_transfer_bundle(
                human_money_core::wallet::MultiTransferRequest::new(
                    bob_id.clone(),
                    vec![human_money_core::wallet::SourceTransfer {
                        local_instance_id: a_lid.clone(),
                        amount_to_send: "20".into(),
                    }],
                ),
                &standards,
                None,
                Some(pw),
            )
            .unwrap();
        human_money_core::services::utils::set_mock_time(None);
        let earlier_opened = human_money_core::services::bundle_processor::open_and_verify_bundle(
            &bob_identity,
            &earlier_transfer.bundle_bytes,
        )
        .unwrap();
        Some(earlier_opened.vouchers.into_iter().next().unwrap())
    } else {
        human_money_core::services::utils::set_mock_time(None);
        None
    };

    let transfer = alice
        .create_transfer_bundle(
            human_money_core::wallet::MultiTransferRequest::new(
                bob_id,
                vec![human_money_core::wallet::SourceTransfer {
                    local_instance_id: a_lid,
                    amount_to_send: "20".into(),
                }],
            ),
            &standards,
            None,
            Some(pw),
        )
        .unwrap();
    bob.receive_bundle(&transfer.bundle_bytes, &standards, None, Some(pw), true)
        .unwrap();
    bob.update_l2_anchor_manifest(aligned_manifest, Some(pw))
        .unwrap();

    let (bob_lid, conflict_tx_id) = if let Some(v_earlier) = v_earlier {
        let alice_identity = alice.get_unlocked_mut_for_test().1.clone();
        let (lid, v_later, tx_id) = bob
            .with_wallet(|w| {
                let (lid, inst) = w.voucher_store.vouchers.iter().next().unwrap();
                (
                    lid.clone(),
                    inst.voucher.clone(),
                    inst.voucher.transactions.last().unwrap().t_id.clone(),
                )
            })
            .unwrap();
        let tx_a = v_earlier.transactions[1].clone();
        let tx_b = v_later.transactions[1].clone();
        let fp_a =
            human_money_core::services::conflict_manager::create_fingerprint_for_transaction(
                &tx_a, &v_earlier,
            )
            .unwrap();
        let fp_b =
            human_money_core::services::conflict_manager::create_fingerprint_for_transaction(
                &tx_b, &v_later,
            )
            .unwrap();
        let prev = tx_a.prev_hash.clone();
        let ds_tag = human_money_core::services::crypto::utils::get_ds_tag(
            &prev,
            tx_a.sender_ephemeral_pub.as_deref().unwrap(),
        )
        .unwrap();
        let deletable = (base_now + chrono::Duration::days(1825))
            .to_rfc3339_opts(chrono::SecondsFormat::Micros, true);
        let mut proof = human_money_core::services::conflict_manager::create_proof_of_double_spend(
            alice_id,
            prev,
            ds_tag,
            vec![tx_a, tx_b],
            deletable,
            &alice_identity,
            false,
        )
        .unwrap();
        proof.fingerprints = vec![fp_a, fp_b];
        human_money_core::services::conflict_manager::resign_proof_of_double_spend(
            &mut proof,
            &alice_identity,
        )
        .unwrap();
        bob.import_proof(proof, Some(pw)).unwrap();
        let (wallet, _) = bob.get_unlocked_mut_for_test();
        wallet.voucher_store.vouchers.get_mut(&lid).unwrap().status =
            human_money_core::wallet::instance::VoucherStatus::Active;
        (lid, tx_id)
    } else {
        let (wallet, _) = bob.get_unlocked_mut_for_test();
        let (lid, inst) = wallet.voucher_store.vouchers.iter_mut().next().unwrap();
        let tx_id = inst.voucher.transactions.last().unwrap().t_id.clone();
        inst.status = human_money_core::wallet::instance::VoucherStatus::Quarantined {
            reason: "Offline double-spend warning".to_string(),
            conflict_tx_id: Some(tx_id.clone()),
        };
        (lid.clone(), tx_id)
    };
    let _ = conflict_tx_id;
    bob.flush_wallet_and_seal_for_test(Some(pw)).unwrap();

    let bob_state = AppState::new(bob).with_session_lock_dir(dir.join("bob_locks"));
    {
        let mut s = bob_state.lock_service().unwrap();
        let admin_hex = hex::encode(admin_sk.verifying_key().to_bytes());
        let lock_hex = hex::encode(lock_sk.verifying_key().to_bytes());
        let mut sp = bob_state
            .get_or_load_security_policy(&mut s, Some(pw))
            .unwrap();
        sp.lock_trust_by_admin_pub.insert(admin_hex.clone(), true);
        sp.market_selected_syncs.push(
            humoco_market::DropDescriptor {
                write_url: write_url.clone(),
                read_url: read_url.clone(),
                slot_id: None,
                drop_pub: admin_hex.clone(),
            }
            .into(),
        );
        bob_state
            .save_security_policy(&mut s, sp, Some(pw))
            .unwrap();

        let (del, _) = build_signed_probe_info_parts(&admin_sk, &lock_sk, &write_url, &read_url);
        let mut lc = bob_state
            .get_or_load_internal_lifecycle(&mut s, Some(pw))
            .unwrap();
        assert!(upsert_verified_lock_probe(
            &mut lc.l2_probe_cache,
            FrontendLockServerProbeResult {
                write_url,
                read_url,
                drop_pub: admin_hex.clone(),
                admin_pub: admin_hex,
                lock_pub: lock_hex,
                delegation_valid: true,
                waf_probe_passed: true,
                selftest_passed: true,
                key_leak_safe: true,
                passed: true,
                latency_ms: 5,
                max_retention_quarter: retain_q,
                pow_base_bits: 0,
                allow_pow_tickets: false,
                ticket_pow_bits: 16,
                inode_warning: false,
                used_inodes: 1,
                max_inodes: 50_000,
                max_entries_per_bucket: Some(1024),
                max_entries_per_bound_bucket: Some(512),
                probed_at_secs: 1_760_000_000,
                delegation: Some(del),
                error: None,
            },
        ));
        bob_state
            .save_internal_lifecycle(&mut s, lc, Some(pw))
            .unwrap();
    }

    (dir, bob_state, bob_lid, srv)
}

#[tokio::test]
async fn w4_07_check_voucher_l2_status_heals_offline_quarantined_voucher_after_signed_chain_confirmation(
) {
    let pw = "pw-w4-07-heal";
    let (dir, bob_state, bob_lid, srv) =
        setup_offline_quarantined_voucher_for_heal_test("w4_07_heal_ok", pw, MockLockPostMode::Ok)
            .await;
    assert!(dir.0.exists());

    let dto = check_voucher_l2_status_impl(bob_lid.clone(), Some(pw.to_string()), &bob_state)
        .await
        .expect("#7-App: signed 0..=k chain confirmation + 404 outgoing slot must heal to unspent");
    assert_eq!(dto.status, "unspent");

    let (status, finalized_hop_count) = bob_state
        .lock_service()
        .unwrap()
        .with_wallet(|w| {
            (
                w.voucher_store.vouchers[&bob_lid].status.clone(),
                w.profile
                    .l2_finalized_hops
                    .values()
                    .map(|m| m.len())
                    .sum::<usize>(),
            )
        })
        .unwrap();
    assert_eq!(
        status,
        human_money_core::wallet::instance::VoucherStatus::Active
    );
    assert!(
        finalized_hop_count >= 2,
        "signed 0..=k healing must persist l2_finalized_hops for both genesis and transfer hops (got {finalized_hop_count})"
    );

    srv.shutdown().await;
}

#[tokio::test]
async fn w4_07_check_voucher_l2_status_keeps_quarantined_when_chain_confirmation_fails() {
    let pw = "pw-w4-07-fail";
    let (dir, bob_state, bob_lid, srv) = setup_offline_quarantined_voucher_for_heal_test(
        "w4_07_heal_fail",
        pw,
        MockLockPostMode::Fail500,
    )
    .await;
    assert!(dir.0.exists());

    let dto = check_voucher_l2_status_impl(bob_lid.clone(), Some(pw.to_string()), &bob_state)
        .await
        .expect("#7-App: rejected lock post must fail closed without throwing");
    assert_eq!(dto.status, "inconclusive");

    let status = bob_state
        .lock_service()
        .unwrap()
        .with_wallet(|w| w.voucher_store.vouchers[&bob_lid].status.clone())
        .unwrap();
    assert!(matches!(
        status,
        human_money_core::wallet::instance::VoucherStatus::Quarantined { .. }
    ));

    srv.shutdown().await;
}

#[tokio::test]
async fn w4_07_check_voucher_l2_status_strips_equivocating_server_and_blocks_healing() {
    let pw = "pw-w4-07-equiv";
    let (dir, bob_state, bob_lid, srv) = setup_offline_quarantined_voucher_for_heal_test(
        "w4_07_heal_equiv",
        pw,
        MockLockPostMode::Equivocate,
    )
    .await;
    assert!(dir.0.exists());

    let dto = check_voucher_l2_status_impl(bob_lid.clone(), Some(pw.to_string()), &bob_state)
        .await
        .expect("#7-App: equivocating lock server must fail closed without healing");
    assert_eq!(dto.status, "inconclusive");

    let status = bob_state
        .lock_service()
        .unwrap()
        .with_wallet(|w| w.voucher_store.vouchers[&bob_lid].status.clone())
        .unwrap();
    assert!(matches!(
        status,
        human_money_core::wallet::instance::VoucherStatus::Quarantined { .. }
    ));

    let lock_pub = SigningKey::from_bytes(&[202u8; 32])
        .verifying_key()
        .to_bytes();
    let offenders = {
        let mut svc = bob_state.lock_service().unwrap();
        bob_state
            .get_or_load_server_offender_list(&mut svc, Some(pw))
            .unwrap()
    };
    assert!(
        crate::l2_lifecycle::is_server_key_revoked(&offenders, &lock_pub, None),
        "equivocating lock server must be persisted in ServerOffenderList"
    );

    srv.shutdown().await;
}

#[tokio::test]
async fn w6_03_extract_unfinalized_chain_batch_includes_active_zombie() {
    let pw = "pw-w6-03-zombie";
    let (dir, bob_state, bob_lid, srv) = setup_offline_quarantined_voucher_for_heal_test_impl(
        "w6_03_zombie",
        pw,
        MockLockPostMode::Ok,
        true,
    )
    .await;
    assert!(dir.0.exists());

    // Positive precondition: voucher is Active locally while upstream proof blocks spending.
    bob_state
        .lock_service()
        .unwrap()
        .with_wallet(|w| {
            let inst = &w.voucher_store.vouchers[&bob_lid];
            assert_eq!(
                inst.status,
                human_money_core::wallet::instance::VoucherStatus::Active
            );
            let err = w.assert_no_upstream_conflict(&inst.voucher).unwrap_err();
            assert!(
                matches!(err, human_money_core::VoucherCoreError::VoucherInQuarantine),
                "positive precondition: expected VoucherInQuarantine on Active-Zombie, got: {err:?}"
            );
        })
        .unwrap();

    let dto = check_voucher_l2_status_impl(bob_lid.clone(), Some(pw.to_string()), &bob_state)
        .await
        .expect("#3: check_voucher_l2_status must include and heal Active-Zombie via L2 chain confirmation");
    assert_eq!(dto.status, "unspent");
    bob_state
        .lock_service()
        .unwrap()
        .with_wallet(|w| {
            let v = &w.voucher_store.vouchers[&bob_lid].voucher;
            assert!(
                w.assert_no_upstream_conflict(v).is_ok(),
                "#3: healed Active-Zombie must be unblocked after L2 chain confirmation"
            );
        })
        .unwrap();

    srv.shutdown().await;
}

#[tokio::test]
async fn w7_11_reconcile_restored_wallet_reconciles_standalone_pending_without_global_flag() {
    use human_money_core::wallet::instance::{PendingRestoreStatus, VoucherStatus};

    let pw = "pw-w7-11-pending";
    let (dir, bob_state, bob_lid, srv) = setup_offline_quarantined_voucher_for_heal_test_impl(
        "w7_11_standalone",
        pw,
        MockLockPostMode::Ok,
        false,
    )
    .await;
    assert!(dir.0.exists());

    let session = {
        let mut s = bob_state.lock_service().unwrap();
        let lc = bob_state
            .get_or_load_internal_lifecycle(&mut s, Some(pw))
            .unwrap();
        assert!(
            !lc.pending_restore_l2_reconciliation,
            "positive precondition: global restore flag must start false"
        );
        {
            let (wallet, _) = s.get_unlocked_mut_for_test();
            wallet
                .voucher_store
                .vouchers
                .get_mut(&bob_lid)
                .unwrap()
                .status = VoucherStatus::PendingReconciliation {
                has_l2_anchor: true,
                restore_status: PendingRestoreStatus::Active,
            };
        }
        s.flush_wallet_and_seal_for_test(Some(pw)).unwrap();
        bob_state.session_token_for_service(&s).unwrap()
    };

    let cleared_global = reconcile_restored_wallet_if_pending(&bob_state, &session, Some(pw))
        .await
        .expect("#11: standalone PendingReconciliation reconcile must succeed");
    assert!(
        !cleared_global,
        "global flag was already false, so clear result stays false"
    );

    let after_status = bob_state
        .lock_service()
        .unwrap()
        .with_wallet(|w| w.voucher_store.vouchers[&bob_lid].status.clone())
        .unwrap();
    assert_eq!(
        after_status,
        VoucherStatus::Active,
        "#11: standalone anchored PendingReconciliation voucher must reconcile to Active without global rollback flag"
    );

    srv.shutdown().await;
}
