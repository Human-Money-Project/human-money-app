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
    manifest::{AnchorManifest, GenesisTicket},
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

use super::anchor::*;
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
        last_passed_at_secs: probed_at_secs,
        delegation: Some(del),
        sunset_at: None,
        error: None,
        max_entries_per_bucket: None,
        max_entries_per_bound_bucket: None,
    }
}

fn make_rev1_manifest_and_tickets(
    svc: &human_money_core::app_service::AppService,
    anchor_nonce: &[u8; 32],
    retain_q: u16,
    server_spec: &(&SigningKey, String, String),
) -> ([u8; 32], AnchorManifest, Vec<GenesisTicket>) {
    let creator_mig_pub = svc
        .with_wallet_and_identity(|_, id| {
            l2_gateway::derive_anchor_root_signing_key(id, anchor_nonce)
                .map(|k| k.verifying_key().to_bytes())
        })
        .unwrap()
        .unwrap();
    let (sk, write_url, read_url) = server_spec;
    let server = crate::sync_client::signed_server_entry_for_test(
        write_url.clone(),
        read_url.clone(),
        sk,
        sk.verifying_key().to_bytes(),
    );
    let manifest = AnchorManifest {
        server,
        creator_root_pub: creator_mig_pub,
        issued_at_ms: 1_760_000_000_000,
        retain_until_quarter: retain_q,
    };
    let anchor_id = manifest.anchor_id().unwrap();
    let mut t = GenesisTicket {
        anchor_id,
        retain_until_quarter: retain_q,
        issued_at: 1_760_000_000,
        lock_pub: sk.verifying_key().to_bytes(),
        sig: [0u8; 64],
        bound_root_slot: None,
    };
    t.sig = sk.sign(&t.digest()).to_bytes();
    (anchor_id, manifest, vec![t])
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
                    let req_bound_slot = req
                        .get("bound_root_slot")
                        .and_then(|v| v.as_str())
                        .and_then(|h| decode_hex_fixed::<32>(h).ok());
                    let mut ticket = GenesisTicket {
                        anchor_id: req_aid,
                        retain_until_quarter: req_q,
                        issued_at: 1_760_000_000,
                        lock_pub,
                        sig: [0u8; 64],
                        bound_root_slot: req_bound_slot,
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
    };
    let json = serde_json::to_string(&dto).unwrap();
    assert!(json.contains("\"status\":\"spent\""));
    assert!(json.contains("\"archived\":true"));
    assert!(json.contains("\"successorTId\":\"succ123\""));
    assert!(!json.contains("manifestRevision"));
    assert!(!json.contains("reducedGuarantorProtection"));

    let unspent_dto = FrontendVoucherL2StatusDto {
        status: "unspent".to_string(),
        archived: false,
        successor_t_id: None,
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
    let anchor_nonce = [41u8; 32];
    let retain_q = encode_quarter(2035, 4).unwrap();
    let spec = (
        &sk1,
        "http://127.0.0.1:18081/sync.php".to_string(),
        "http://127.0.0.1:18081/d".to_string(),
    );
    let (anchor_id, manifest, tickets) =
        make_rev1_manifest_and_tickets(&svc, &anchor_nonce, retain_q, &spec);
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

    // 1. Server did not confirm 404 (responded_404 == false) -> MUST stay Inconclusive
    let insufficient_404 = StaticSlotProbeResult {
        candidate_entries: vec![],
        responded_404: false,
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

    // 2. Corrupt candidate entry + responded_404 == false -> ignores corrupt entry and stays Inconclusive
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
    let corrupt_no_404 = StaticSlotProbeResult {
        candidate_entries: vec![bogus_entry.clone()],
        responded_404: false,
        any_server_answered: true,
    };
    let out2 = reconcile_static_probe_on_service(
        &mut svc,
        &local_id,
        &corrupt_no_404,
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

    // 3. Confirmed 404 resolves UnspentSafe even past corrupt candidate entry
    let quorum_404 = StaticSlotProbeResult {
        candidate_entries: vec![bogus_entry],
        responded_404: true,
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
        assemble_single_anchor_for_voucher(&state, &session, deletable_ms, None, false, Some(pw))
            .await
            .unwrap()
            .expect("retry with surviving server should register N=1 anchor")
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
    assert_eq!(
        saved_manifest.server.lock_pub,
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
        assemble_single_anchor_for_voucher(&state, &session, deletable_ms, None, false, Some(pw))
            .await
            .unwrap()
            .expect("offline fallback must reuse cached rev1 creator anchor")
            .anchor_id;
    assert_eq!(aid_offline_cached, aid_retry);

    // 3. Offline with no matching cache (future quarter 2045 beyond 2035) -> clean N = 0 (Ok(None))
    let far_future_ms = 2_380_000_000_000u64;
    let aid_none =
        assemble_single_anchor_for_voucher(&state, &session, far_future_ms, None, false, Some(pw))
            .await
            .unwrap();
    assert!(aid_none.is_none());
}

#[tokio::test]
async fn test_k1_unverified_404_never_populates_verified_locator() {
    // Invariant: With an unverified/tampered ServerEntry and 404 ?info,
    // resolve_verified_server_locator and verify_and_cache_static_read_locator must return None;
    // when a validly signed ServerEntry or verified cached delegation exists, it resolves.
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
    );
    let mut tampered_entry = srv_entry.clone();
    tampered_entry.locator_sig = [0u8; 64];

    let mut cache = BTreeMap::new();
    let mut learned = Vec::new();
    assert!(resolve_verified_server_locator(&tampered_entry, &cache).is_none());
    assert_eq!(
        resolve_verified_server_locator(&srv_entry, &cache),
        Some((write_url.clone(), read_url.clone()))
    );
    let client = sync_client::create_sync_probe_client();
    assert!(
        verify_and_cache_static_read_locator(&client, &tampered_entry, &mut cache, &mut learned)
            .await
            .is_none(),
        "K1: 404 on unverified ?info/read_url must never populate verified locator"
    );
    assert!(learned.is_empty());

    // Positive baseline: verified signed delegation in cache resolves newer verified locator
    let new_write_url = format!("https://relocated.example:{}/sync.php", port);
    let new_read_url = format!("https://relocated.example:{}/d", port);
    let verified_probe = build_signed_probe_dto(
        &admin_sk,
        &lock_sk,
        &new_write_url,
        &new_read_url,
        1_760_000_010,
    );
    assert!(upsert_verified_lock_probe(&mut cache, verified_probe));
    let resolved = resolve_verified_server_locator(&srv_entry, &cache)
        .expect("verified cached delegation must resolve server locator");
    assert_eq!(resolved, (new_write_url, new_read_url));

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
        last_passed_at_secs: 0,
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
        last_passed_at_secs: 0,
        delegation: None,
        sunset_at: None,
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

    // Negative baseline before explicit trust: Neutral cache-only server MUST NOT be counted as trusted (F04)
    let overview_untrusted = build_lock_protection_overview_from_service(
        &state,
        &mut s,
        &policy,
        &lc,
        None,
        None,
        Some(pw),
    )
    .unwrap();
    assert_eq!(overview_untrusted.ready_trusted_count, 0);
    assert!(!overview_untrusted.servers[0].trusted);

    // Positive baseline before revocation: explicit trust override marks the cache server trusted
    let mut policy = policy;
    policy
        .lock_trust_by_admin_pub
        .insert(hex::encode(admin_sk.verifying_key().as_bytes()), true);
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
    assert!(overview_before.servers[0].trusted);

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
        &[],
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
        last_passed_at_secs: 1_760_000_000,
        delegation: None,
        sunset_at: None,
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
    let specs_short = (
        &sk1,
        "https://short.example/sync.php".to_string(),
        "https://short.example/d".to_string(),
    );
    let nonce_short = [132u8; 32];
    let (_, short_manifest, short_tickets) =
        make_rev1_manifest_and_tickets(&svc, &nonce_short, short_quarter, &specs_short);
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
        let specs_long = (
            &sk1,
            "https://long.example/sync.php".to_string(),
            "https://long.example/d".to_string(),
        );
        let (_, long_manifest, long_tickets) =
            make_rev1_manifest_and_tickets(&s, &nonce_long, covering_quarter, &specs_long);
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
            l2_gateway::derive_anchor_root_signing_key(id, &anchor_nonce)
                .map(|k| k.verifying_key().to_bytes())
        })
        .unwrap()
        .unwrap();
    let manifest = AnchorManifest {
        server: crate::sync_client::signed_server_entry_for_test(
            write_url.clone(),
            read_url.clone(),
            &admin_sk,
            lock_pub,
        ),
        creator_root_pub: creator_mig_pub,
        issued_at_ms: 1_760_000_000_000,
        retain_until_quarter: retain_q,
    };
    let anchor_id = manifest.anchor_id().unwrap();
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

    // Negative control: without local manifest, static L2 status reports no_servers.
    let missing_dto = check_voucher_l2_status_impl(local_id.clone(), Some(pw.to_string()), &state)
        .await
        .expect("check_voucher_l2_status_impl must handle missing manifest gracefully");
    assert_eq!(missing_dto.status, "no_servers");

    // Register local manifest -> static 404 probe confirms voucher is unspent.
    {
        let mut s = state.lock_service().unwrap();
        s.update_l2_anchor_manifest(manifest, Some(pw)).unwrap();
    }
    let dto = check_voucher_l2_status_impl(local_id, Some(pw.to_string()), &state)
        .await
        .expect("check_voucher_l2_status_impl must verify unspent status against static server");
    assert_eq!(dto.status, "unspent");
    assert!(!dto.archived);
    assert!(dto.successor_t_id.is_none());

    srv.shutdown().await;
}

#[test]
fn test_lock_selection_priority_ranks_public_before_circle_and_own() {
    assert_eq!(lock_selection_priority("public"), 0); // Public / club
    assert_eq!(lock_selection_priority("circle"), 1); // Circle / mutual
    assert_eq!(lock_selection_priority("own"), 2); // Creator's own private server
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
                human_money_core::services::l2_gateway::derive_anchor_root_signing_key(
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
        server: crate::sync_client::signed_server_entry_for_test(
            write1.clone(),
            read1.clone(),
            &admin_sk1,
            lock_sk1.verifying_key().to_bytes(),
        ),
        creator_root_pub: creator_mig_pub,
        issued_at_ms: 1_760_000_000_000,
        retain_until_quarter: retain_q,
    };
    let aid = manifest.anchor_id().unwrap();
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
        vec![signed_ticket(&lock_sk1)],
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
                last_passed_at_secs: 1_760_000_000,
                delegation: Some(del),
                sunset_at: None,
                error: None,
            };
            assert!(upsert_verified_lock_probe(&mut lc.l2_probe_cache, probe));
        };
    insert_probe(&admin_sk1, &lock_sk1, del1);
    let _ = (&admin_sk2, del2);
    let offenders = humoco_wot::ServerOffenderList::new();
    let lock1_bytes = lock_sk1.verifying_key().to_bytes();
    let lock2_bytes = lock_sk2.verifying_key().to_bytes();

    // Positive baseline: 818/1024 entries (<80% = 819) IS reused when matching selected lock_pub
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
        Some(lock1_bytes),
        Some(pw),
    );
    assert_eq!(reused.as_ref().map(|(id, _)| *id), Some(aid));

    // Different selected lock_pub refuses lock1 series anchor
    assert!(
        find_reusable_online_series_anchor(
            &mut svc,
            &policy,
            &lc,
            &offenders,
            deletable_ms,
            Some(lock2_bytes),
            Some(pw)
        )
        .is_none(),
        "different selected server must trigger fresh anchor minting"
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
            Some(lock1_bytes),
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
            Some(lock1_bytes),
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
}

#[allow(clippy::too_many_arguments)]
fn setup_restored_split_change_with_specs(
    dir_a: &TempDirGuard,
    dir_b: &TempDirGuard,
    pw: &str,
    sk1: &SigningKey,
    _sk2: &SigningKey,
    _sk3: &SigningKey,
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
    let retain_q = encode_quarter(2035, 4).unwrap();
    let spec = (sk1, urls[0].0.clone(), urls[0].1.clone());
    let (anchor_id, manifest, tickets) =
        make_rev1_manifest_and_tickets(&svc, &anchor_nonce, retain_q, &spec);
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
            &human_money_core::VoucherStandardDefinition::from_toml(
                &standards[&v.voucher_standard.uuid],
            )
            .unwrap()
            .0,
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

#[tokio::test]
async fn test_plan_b_explicit_selected_lock_pubs_pins_exact_server_reuses_matching_series_and_fails_closed(
) {
    let dir = TempDirGuard::new("plan_b_selected_lock_pubs");
    let pw = "pw-selected-locks";
    let svc =
        crate::test_support::setup_test_app(&dir, "Alice", crate::test_support::ALICE_PHRASE, pw);

    let admin1_sk = SigningKey::from_bytes(&[71u8; 32]);
    let lock1_sk = SigningKey::from_bytes(&[72u8; 32]);
    let admin2_sk = SigningKey::from_bytes(&[73u8; 32]);
    let lock2_sk = SigningKey::from_bytes(&[74u8; 32]);
    let lock1_hex = hex::encode(lock1_sk.verifying_key().as_bytes());
    let lock2_hex = hex::encode(lock2_sk.verifying_key().as_bytes());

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
        lock1_sk.clone(),
        w1.clone(),
        r1.clone(),
        retain_q,
        false,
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

    let deletable_ms = 1_760_000_000_000u64;
    let assembled_s2 = assemble_single_anchor_for_voucher(
        &state,
        &session,
        deletable_ms,
        Some(lock2_hex.as_str()),
        false,
        Some(pw),
    )
    .await
    .unwrap()
    .expect("explicit N=1 selection of healthy regional server S2 must succeed");
    let m2 = state
        .lock_service()
        .unwrap()
        .with_wallet(|w| {
            w.profile.l2_anchor_manifests[&hex::encode(assembled_s2.anchor_id)].clone()
        })
        .unwrap();
    assert_eq!(m2.server.lock_pub, lock2_sk.verifying_key().to_bytes());

    // Repeating with the exact same selection reuses the series anchor.
    let reused_s2 = assemble_single_anchor_for_voucher(
        &state,
        &session,
        deletable_ms,
        Some(lock2_hex.as_str()),
        false,
        Some(pw),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(reused_s2.anchor_id, assembled_s2.anchor_id);

    // Selecting S1 mints a distinct anchor pinned exclusively to S1 (never reuses S2).
    let assembled_s1 = assemble_single_anchor_for_voucher(
        &state,
        &session,
        deletable_ms,
        Some(lock1_hex.as_str()),
        false,
        Some(pw),
    )
    .await
    .unwrap()
    .unwrap();
    let m1 = state
        .lock_service()
        .unwrap()
        .with_wallet(|w| {
            w.profile.l2_anchor_manifests[&hex::encode(assembled_s1.anchor_id)].clone()
        })
        .unwrap();
    assert_eq!(m1.server.lock_pub, lock1_sk.verifying_key().to_bytes());
    assert_ne!(assembled_s1.anchor_id, assembled_s2.anchor_id);

    // Positive offline-first check: shutting down S1 still allows reusing already-cached S1 series anchor.
    h1.shutdown().await;
    let offline_cached_s1 = assemble_single_anchor_for_voucher(
        &state,
        &session,
        deletable_ms,
        Some(lock1_hex.as_str()),
        false,
        Some(pw),
    )
    .await
    .unwrap()
    .expect("cached S1 series anchor must still be reusable while S1 is offline");
    assert_eq!(offline_cached_s1.anchor_id, assembled_s1.anchor_id);

    // Negative control: uncached unavailable lock server S3 fails closed (no silent fallback to S2!).
    let lock3_hex = hex::encode(
        SigningKey::from_bytes(&[96u8; 32])
            .verifying_key()
            .to_bytes(),
    );
    let err = assemble_single_anchor_for_voucher(
        &state,
        &session,
        deletable_ms,
        Some(lock3_hex.as_str()),
        true,
        Some(pw),
    )
    .await
    .expect_err("unavailable uncached explicitly selected lock server must fail closed");
    assert_eq!(err.code, "error.voucher.selectedLockServerUnavailable");

    h2.shutdown().await;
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
    let (mut restored, split_lid, _hop_entry, _hop_eh) =
        setup_restored_split_change_for_f7(&dir_a, &dir_b, pw);

    let outgoing_404 = StaticSlotProbeResult {
        candidate_entries: vec![],
        responded_404: true,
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
    let receipts =
        build_signed_chain_receipts_for_test(&anchor_id, &manifest, &entries, nonce, &[&sk1]);

    let pk1 = sk1.verifying_key().to_bytes();
    let yellow_out = restored
        .confirm_voucher_chain_l2(
            &split_lid,
            &manifest,
            &nonce,
            &receipts,
            &[],
            &[],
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
            &[pk1],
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
        retain_q,
        &(&lock_sk, write_url.clone(), read_url.clone()),
    );
    // Align manifest server entry's admin_pub with admin_sk and re-sign locator with admin_sk
    let mut aligned_manifest = manifest;
    aligned_manifest.server = crate::sync_client::signed_server_entry_for_test(
        write_url.clone(),
        read_url.clone(),
        &admin_sk,
        lock_sk.verifying_key().to_bytes(),
    );
    let aligned_aid = aligned_manifest.anchor_id().unwrap();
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
                last_passed_at_secs: 1_760_000_000,
                delegation: Some(del),
                sunset_at: None,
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

#[test]
fn f06_has_complete_unbound_series_tickets_requires_complete_unbound_set() {
    use human_money_core::humoco_proto::{encode_quarter, AnchorManifest, GenesisTicket};
    use human_money_core::test_utils::{self, ACTORS};

    let dir = TempDirGuard::new("f06_series_tickets");
    let pw = "pw";
    let (mut svc, _) = test_utils::setup_service_with_profile(&dir, &ACTORS.alice, "Alice", pw);
    svc.unlock_session(pw, 600).unwrap();

    let admin_sk = SigningKey::from_bytes(&[0x71; 32]);
    let s1_pub = SigningKey::from_bytes(&[0x72; 32])
        .verifying_key()
        .to_bytes();
    let s2_pub = SigningKey::from_bytes(&[0x73; 32])
        .verifying_key()
        .to_bytes();
    let retain_q = encode_quarter(2035, 4).unwrap();
    let _ = s2_pub;
    let e1 = crate::sync_client::signed_server_entry_for_test(
        "https://s1.example/sync.php",
        "https://s1.example/d",
        &admin_sk,
        s1_pub,
    );
    let manifest = AnchorManifest {
        server: e1,
        creator_root_pub: [0x11; 32],
        issued_at_ms: 1_760_000_000_000,
        retain_until_quarter: retain_q,
    };
    let aid = manifest.anchor_id().unwrap();
    let aid_hex = hex::encode(aid);

    let mk_ticket = |lock_pub: [u8; 32], bound_root_slot: Option<[u8; 32]>| GenesisTicket {
        anchor_id: aid,
        lock_pub,
        retain_until_quarter: retain_q,
        issued_at: 1_760_000_000,
        bound_root_slot,
        sig: [0u8; 64],
    };

    {
        let (w, _) = svc.get_unlocked_mut_for_test();
        w.profile
            .l2_anchor_manifests
            .insert(aid_hex.clone(), manifest);
    }
    assert!(
        !svc.with_wallet(|w| super::has_complete_unbound_series_tickets(w, &aid_hex))
            .unwrap(),
        "F06: manifest without tickets must not be classified as series"
    );

    // Mismatched server key ticket -> false
    {
        let (w, _) = svc.get_unlocked_mut_for_test();
        w.profile
            .l2_genesis_tickets
            .insert(aid_hex.clone(), vec![mk_ticket(s2_pub, None)]);
    }
    assert!(!svc
        .with_wallet(|w| super::has_complete_unbound_series_tickets(w, &aid_hex))
        .unwrap());

    // Bound ticket -> false
    {
        let (w, _) = svc.get_unlocked_mut_for_test();
        w.profile
            .l2_genesis_tickets
            .insert(aid_hex.clone(), vec![mk_ticket(s1_pub, Some([0xAA; 32]))]);
    }
    assert!(!svc
        .with_wallet(|w| super::has_complete_unbound_series_tickets(w, &aid_hex))
        .unwrap());

    // Complete unbound ticket for manifest server -> true
    {
        let (w, _) = svc.get_unlocked_mut_for_test();
        w.profile
            .l2_genesis_tickets
            .insert(aid_hex.clone(), vec![mk_ticket(s1_pub, None)]);
    }
    assert!(svc
        .with_wallet(|w| super::has_complete_unbound_series_tickets(w, &aid_hex))
        .unwrap());
}

#[test]
fn f02_select_expected_candidates_rejects_stranger_cache_probe_and_distrusted_server() {
    let dir = TempDirGuard::new("f02_no_prio3");
    let pw = "pw";
    let mut svc =
        crate::test_support::setup_test_app(&dir, "Alice", crate::test_support::ALICE_PHRASE, pw);
    svc.unlock_session(pw, 600).unwrap();

    let retain_q = encode_quarter(2035, 4).unwrap();
    let admin_stranger_sk = SigningKey::from_bytes(&[0x41; 32]);
    let lock_stranger_sk = SigningKey::from_bytes(&[0x42; 32]);
    let admin_distrusted_sk = SigningKey::from_bytes(&[0x43; 32]);
    let lock_distrusted_sk = SigningKey::from_bytes(&[0x44; 32]);
    let admin_ok_sk = SigningKey::from_bytes(&[0x45; 32]);
    let lock_ok_sk = SigningKey::from_bytes(&[0x46; 32]);

    let stranger_probe = build_signed_probe_dto(
        &admin_stranger_sk,
        &lock_stranger_sk,
        "https://stranger.example/sync.php",
        "https://stranger.example/d",
        1_760_000_010,
    );
    let distrusted_probe = build_signed_probe_dto(
        &admin_distrusted_sk,
        &lock_distrusted_sk,
        "https://distrusted.example/sync.php",
        "https://distrusted.example/d",
        1_760_000_010,
    );
    let ok_probe = build_signed_probe_dto(
        &admin_ok_sk,
        &lock_ok_sk,
        "https://trusted-pub.example/sync.php",
        "https://trusted-pub.example/d",
        1_760_000_010,
    );

    let mut policy = SecurityPolicy::default();
    for (url, read_url, adm_sk) in [
        (
            "https://distrusted.example/sync.php",
            "https://distrusted.example/d",
            &admin_distrusted_sk,
        ),
        (
            "https://trusted-pub.example/sync.php",
            "https://trusted-pub.example/d",
            &admin_ok_sk,
        ),
    ] {
        let desc = humoco_market::DropDescriptor {
            write_url: url.to_string(),
            read_url: read_url.to_string(),
            slot_id: Some(hex::encode(adm_sk.verifying_key().as_bytes())),
            drop_pub: hex::encode(adm_sk.verifying_key().as_bytes()),
        };
        policy.market_selected_syncs.push(desc.into());
    }
    policy.lock_trust_by_admin_pub.insert(
        hex::encode(admin_distrusted_sk.verifying_key().as_bytes()),
        false,
    );

    let lc = InternalLifecycleState {
        l2_probe_cache: BTreeMap::from([
            (stranger_probe.lock_pub.clone(), stranger_probe),
            (distrusted_probe.lock_pub.clone(), distrusted_probe),
            (ok_probe.lock_pub.clone(), ok_probe),
        ]),
        ..Default::default()
    };

    let state = AppState::new(svc);
    let mut s = state.lock_service().unwrap();
    let sources = collect_known_sync_sources(&state, &mut s, &policy, Some(pw));
    let selected = select_expected_candidates_from_lifecycle(
        &state,
        &mut s,
        &policy,
        &lc,
        &humoco_wot::ServerOffenderList::new(),
        &sources,
        retain_q,
        false,
        Some(pw),
    )
    .unwrap();
    let lock_pubs: Vec<[u8; 32]> = selected.iter().map(|(srv, _)| srv.lock_pub).collect();
    assert_eq!(lock_pubs, vec![lock_ok_sk.verifying_key().to_bytes()]);
}

#[tokio::test]
async fn f02_bound_single_anchor_allows_creator_own_server() {
    let dir = TempDirGuard::new("f02_own_sync_only");
    let pw = "pw";
    let mut svc =
        crate::test_support::setup_test_app(&dir, "Alice", crate::test_support::ALICE_PHRASE, pw);
    svc.unlock_session(pw, 600).unwrap();

    let own_admin_sk = SigningKey::from_bytes(&[0x55; 32]);
    let own_lock_sk = SigningKey::from_bytes(&[0x56; 32]);
    let own_w = "https://own-sync.example/sync.php";
    let own_r = "https://own-sync.example/d";
    let own_probe =
        build_signed_probe_dto(&own_admin_sk, &own_lock_sk, own_w, own_r, 1_760_000_010);

    let bob_did = human_money_core::crypto::create_user_id(
        &SigningKey::from_bytes(&[0x57; 32]).verifying_key(),
    )
    .unwrap();
    let state = AppState::new(svc);
    let session = {
        let mut s = state.lock_service().unwrap();
        let own_admin = crate::state::StoredSyncAdmin {
            descriptor: humoco_market::DropDescriptor {
                write_url: own_w.to_string(),
                read_url: own_r.to_string(),
                slot_id: None,
                drop_pub: hex::encode(own_admin_sk.verifying_key().as_bytes()),
            },
            sync_index: 0,
            data_dir: String::new(),
            max_members: 0,
            max_total_storage_mb: 0,
            max_user_storage_mb: 0,
            policies: Default::default(),
            allow: Vec::new(),
            last_members_hash: Default::default(),
            revocation: None,
            relocation: None,
        };
        crate::state::save_store(
            &mut s,
            crate::state::STORE_SYNC_ADMIN,
            &Some(own_admin.clone()),
            Some(pw),
        )
        .unwrap();
        state.write_cache_slot_for_service(
            &s,
            |c| &mut c.own_sync_descriptor,
            Some(crate::state::active_own_sync_descriptor(Some(&own_admin))),
        );
        let mut lc = state
            .get_or_load_internal_lifecycle(&mut s, Some(pw))
            .unwrap();
        lc.l2_probe_cache
            .insert(own_probe.lock_pub.clone(), own_probe);
        state.save_internal_lifecycle(&mut s, lc, Some(pw)).unwrap();

        let book = crate::models::FrontendAddressBook {
            contacts: std::collections::HashMap::from([(
                bob_did.clone(),
                crate::models::FrontendContact {
                    did: bob_did.clone(),
                    profile: Default::default(),
                    tags: Vec::new(),
                    added_at: String::new(),
                    notes: None,
                    trust_level: Some(2),
                    desired_hops: None,
                    has_peer_list: false,
                    peer_list_updated_at: None,
                    is_mutual_contact: false,
                    syncs: Vec::new(),
                    group_id: None,
                    account_label: None,
                    group_name: None,
                },
            )]),
            contact_groups: std::collections::HashMap::new(),
        };
        crate::state::save_store(&mut s, crate::state::STORE_ADDRESS_BOOK, &book, Some(pw))
            .unwrap();
        state.session_token_for_service(&s).unwrap()
    };

    let horizon_ms = sync_client::current_unix_timestamp()
        .saturating_add(2 * 365 * 86_400)
        .saturating_mul(1000);
    let err =
        assemble_bound_single_anchor_manifest(&state, &session, horizon_ms, None, false, Some(pw))
            .await
            .expect("own sync selection on guaranteed voucher must not error")
            .expect("own sync must be assembled when no public/circle server is configured");
    let _ = bob_did;
    assert_eq!(
        err.manifest.server.lock_pub,
        own_lock_sk.verifying_key().to_bytes()
    );
}

#[test]
fn test_draining_server_excluded_from_candidates_and_overview() {
    let dir = TempDirGuard(crate::test_support::temp_test_dir("draining_l2_exclude"));
    let pw = "pw";
    let svc =
        crate::test_support::setup_test_app(&dir.0, "Alice", crate::test_support::ALICE_PHRASE, pw);
    let state = crate::test_support::create_test_state(svc);
    let session = {
        let mut s = state.lock_service().unwrap();
        s.unlock_session(pw, 600).unwrap();
        state.session_token_for_service(&s).unwrap()
    };

    let drain_adm = SigningKey::from_bytes(&[0x71u8; 32]);
    let drain_lck = SigningKey::from_bytes(&[0x72u8; 32]);
    let drain_w = "https://draining.example/sync.php";
    let drain_r = "https://draining.example/d";
    let mut drain_probe =
        build_signed_probe_dto(&drain_adm, &drain_lck, drain_w, drain_r, 1_760_000_000);
    drain_probe.sunset_at = Some(1_800_000_000);

    let active_adm = SigningKey::from_bytes(&[0x73u8; 32]);
    let active_lck = SigningKey::from_bytes(&[0x74u8; 32]);
    let active_w = "https://healthy.example/sync.php";
    let active_r = "https://healthy.example/d";
    let active_probe =
        build_signed_probe_dto(&active_adm, &active_lck, active_w, active_r, 1_760_000_000);

    let policy = SecurityPolicy {
        market_selected_syncs: vec![
            crate::models::FrontendSyncDescriptor {
                write_url: drain_w.into(),
                read_url: drain_r.into(),
                drop_pub: drain_probe.admin_pub.clone(),
                status: "deprecating".into(),
                sunset_at: Some(1_800_000_000),
                ..Default::default()
            },
            crate::models::FrontendSyncDescriptor {
                write_url: active_w.into(),
                read_url: active_r.into(),
                drop_pub: active_probe.admin_pub.clone(),
                status: "active".into(),
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    let mut lc = InternalLifecycleState::default();
    lc.l2_probe_cache
        .insert(drain_probe.lock_pub.clone(), drain_probe);
    lc.l2_probe_cache
        .insert(active_probe.lock_pub.clone(), active_probe);

    {
        let mut s = state.lock_service().unwrap();
        state
            .mutate_security_policy(&mut s, Some(pw), |p| *p = policy.clone())
            .unwrap();
        state
            .save_internal_lifecycle(&mut s, lc.clone(), Some(pw))
            .unwrap();
        let overview = build_lock_protection_overview_from_service(
            &state,
            &mut s,
            &policy,
            &lc,
            None,
            None,
            Some(pw),
        )
        .unwrap();
        assert_eq!(overview.servers.len(), 1);
        assert_eq!(
            overview.servers[0].lock_pub,
            hex::encode(active_lck.verifying_key().to_bytes())
        );
    }

    let cands = super::anchor::collect_ordered_candidates_from_cache(
        &state,
        &session,
        8160,
        None,
        false,
        Some(pw),
    )
    .unwrap();
    assert_eq!(cands.len(), 1);
    assert_eq!(
        cands[0].server.lock_pub,
        active_lck.verifying_key().to_bytes()
    );
}

#[test]
fn test_cached_series_reuse_excludes_draining_server_online_and_offline() {
    let dir = TempDirGuard(crate::test_support::temp_test_dir("draining_reuse"));
    let pw = "pw";
    let svc =
        crate::test_support::setup_test_app(&dir.0, "Alice", crate::test_support::ALICE_PHRASE, pw);
    let state = crate::test_support::create_test_state(svc);

    let drain_sk = SigningKey::from_bytes(&[0x81u8; 32]);
    let drain_w = "https://drain-reuse.example/sync.php".to_string();
    let drain_r = "https://drain-reuse.example/d".to_string();
    let mut drain_probe =
        build_signed_probe_dto(&drain_sk, &drain_sk, &drain_w, &drain_r, 1_760_000_000);
    let retain_q = 8200u16;
    let deletable_ms = sync_client::current_unix_timestamp()
        .saturating_add(90 * 86_400)
        .saturating_mul(1000);
    drain_probe.sunset_at = Some(1_850_000_000);

    let mut lc_draining = InternalLifecycleState::default();
    lc_draining
        .l2_probe_cache
        .insert(drain_probe.lock_pub.clone(), drain_probe.clone());
    let policy = SecurityPolicy {
        lock_trust_by_admin_pub: BTreeMap::from([(drain_probe.admin_pub.clone(), true)]),
        ..Default::default()
    };
    let offenders = humoco_wot::ServerOffenderList::new();

    let mut s = state.lock_service().unwrap();
    s.unlock_session(pw, 600).unwrap();
    let nonce = [0x91u8; 32];
    let (_aid, man, tkts) =
        make_rev1_manifest_and_tickets(&s, &nonce, retain_q, &(&drain_sk, drain_w, drain_r));
    s.register_l2_anchor_template_with_nonce(man, tkts, Some(&nonce), Some(pw))
        .unwrap();

    // Positive control: active probe allows both online and offline series reuse
    let mut active_probe = drain_probe;
    active_probe.sunset_at = None;
    let mut lc_active = InternalLifecycleState::default();
    lc_active
        .l2_probe_cache
        .insert(active_probe.lock_pub.clone(), active_probe);
    assert!(
        find_reusable_online_series_anchor(
            &mut s,
            &policy,
            &lc_active,
            &offenders,
            deletable_ms,
            None,
            Some(pw),
        )
        .is_some(),
        "active server series anchor must be reusable online"
    );
    assert!(
        find_reusable_offline_anchor(
            &mut s,
            &policy,
            &lc_active,
            &offenders,
            deletable_ms,
            None,
            Some(pw),
        )
        .is_some(),
        "active server series anchor must be reusable offline"
    );

    // Draining probe in cache: excluded from BOTH online and offline series reuse
    assert!(
        find_reusable_online_series_anchor(
            &mut s,
            &policy,
            &lc_draining,
            &offenders,
            deletable_ms,
            None,
            Some(pw),
        )
        .is_none(),
        "draining server must never be reused online"
    );
    assert!(
        find_reusable_offline_anchor(
            &mut s,
            &policy,
            &lc_draining,
            &offenders,
            deletable_ms,
            None,
            Some(pw),
        )
        .is_none(),
        "draining server must never be reused offline"
    );
}

#[test]
fn starter_sync_flag_or_merges_same_url_backfills_admin_pub_and_marks_paused_cache() {
    let dir = TempDirGuard::new("starter_sync_same_url");
    let pw = "pw";
    let mut svc =
        crate::test_support::setup_test_app(&dir, "Alice", crate::test_support::ALICE_PHRASE, pw);
    svc.unlock_session(pw, 600).unwrap();
    let state = crate::test_support::create_test_state(svc);
    let mut s = state.lock_service().unwrap();

    let dup_admin_hex = hex::encode(
        SigningKey::from_bytes(&[0x33u8; 32])
            .verifying_key()
            .as_bytes(),
    );
    let paused_admin_sk = SigningKey::from_bytes(&[0x35u8; 32]);
    let paused_lock_sk = SigningKey::from_bytes(&[0x36u8; 32]);
    let paused_admin_hex = hex::encode(paused_admin_sk.verifying_key().as_bytes());
    let cache_admin_sk = SigningKey::from_bytes(&[0x37u8; 32]);
    let cache_lock_sk = SigningKey::from_bytes(&[0x38u8; 32]);

    let dup_w = "https://starter-dup.example/sync.php";
    let paused_w = "https://starter-paused.example/sync.php";
    let cache_w = "https://cache-only.example/sync.php";

    let mut policy = SecurityPolicy::default();
    policy.market_selected_syncs.push(
        humoco_market::DropDescriptor {
            write_url: dup_w.to_string(),
            read_url: "https://starter-dup.example/d".to_string(),
            slot_id: Some("slot-dup".to_string()),
            drop_pub: String::new(),
        }
        .into(),
    );
    policy.public_syncs.push(crate::settings::StoredPublicSync {
        write_url: dup_w.to_string(),
        read_url: "https://starter-dup.example/d".to_string(),
        drop_pub: dup_admin_hex.clone(),
        is_starter_sync: true,
        ..Default::default()
    });
    policy.public_syncs.push(crate::settings::StoredPublicSync {
        write_url: paused_w.to_string(),
        read_url: "https://starter-paused.example/d".to_string(),
        drop_pub: paused_admin_hex.clone(),
        enabled: false,
        is_starter_sync: true,
        ..Default::default()
    });
    policy
        .lock_trust_by_admin_pub
        .insert(paused_admin_hex.clone(), true);

    let sources = collect_known_sync_sources(&state, &mut s, &policy, Some(pw));
    assert_eq!(sources.len(), 1);
    assert_eq!(sources[0].admin_pub, dup_admin_hex);
    assert!(sources[0].is_starter_sync);

    let paused_probe = build_signed_probe_dto(
        &paused_admin_sk,
        &paused_lock_sk,
        paused_w,
        "https://starter-paused.example/d",
        1_760_000_000,
    );
    let cache_probe = build_signed_probe_dto(
        &cache_admin_sk,
        &cache_lock_sk,
        cache_w,
        "https://cache-only.example/d",
        1_760_000_000,
    );
    let lc = InternalLifecycleState {
        l2_probe_cache: BTreeMap::from([
            (paused_probe.lock_pub.clone(), paused_probe),
            (cache_probe.lock_pub.clone(), cache_probe),
        ]),
        ..Default::default()
    };

    let overview = build_lock_protection_overview_from_service(
        &state,
        &mut s,
        &policy,
        &lc,
        None,
        None,
        Some(pw),
    )
    .unwrap();
    let item_dup = overview
        .servers
        .iter()
        .find(|i| i.admin_pub == dup_admin_hex)
        .unwrap();
    let item_paused = overview
        .servers
        .iter()
        .find(|i| i.admin_pub == paused_admin_hex)
        .unwrap();
    let item_cache = overview
        .servers
        .iter()
        .find(|i| i.write_url == cache_w)
        .unwrap();
    assert!(item_dup.is_starter_sync);
    assert!(item_paused.is_starter_sync);
    assert!(!item_cache.is_starter_sync);
}

#[test]
fn relocated_starter_sync_preserves_new_url_for_probing_and_deduplicates_overview() {
    let dir = TempDirGuard::new("starter_sync_reloc");
    let pw = "pw";
    let mut svc =
        crate::test_support::setup_test_app(&dir, "Alice", crate::test_support::ALICE_PHRASE, pw);
    svc.unlock_session(pw, 600).unwrap();
    let state = crate::test_support::create_test_state(svc);
    let mut s = state.lock_service().unwrap();

    let reloc_admin_sk = SigningKey::from_bytes(&[0x35u8; 32]);
    let reloc_lock_sk = SigningKey::from_bytes(&[0x36u8; 32]);
    let reloc_admin_hex = hex::encode(reloc_admin_sk.verifying_key().as_bytes());
    let old_w = "https://starter-old.example/sync.php";
    let new_w = "https://starter-new.example/sync.php";
    let new_r = "https://starter-new.example/d";

    let mut policy = SecurityPolicy::default();
    policy.market_selected_syncs.push(
        humoco_market::DropDescriptor {
            write_url: old_w.to_string(),
            read_url: "https://starter-old.example/d".to_string(),
            slot_id: Some("slot-reloc".to_string()),
            drop_pub: reloc_admin_hex.clone(),
        }
        .into(),
    );
    policy.public_syncs.push(crate::settings::StoredPublicSync {
        write_url: new_w.to_string(),
        read_url: new_r.to_string(),
        drop_pub: reloc_admin_hex.clone(),
        is_starter_sync: true,
        ..Default::default()
    });

    let sources = collect_known_sync_sources(&state, &mut s, &policy, Some(pw));
    assert_eq!(
        sources.len(),
        2,
        "both stale and relocated URLs must remain probeable"
    );
    assert!(sources
        .iter()
        .any(|x| x.write_url == new_w && x.is_starter_sync));
    assert!(sources
        .iter()
        .any(|x| x.write_url == old_w && x.is_starter_sync));

    let reloc_probe =
        build_signed_probe_dto(&reloc_admin_sk, &reloc_lock_sk, new_w, new_r, 1_760_000_000);
    let lc = InternalLifecycleState {
        l2_probe_cache: BTreeMap::from([(reloc_probe.lock_pub.clone(), reloc_probe)]),
        ..Default::default()
    };

    let overview = build_lock_protection_overview_from_service(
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
        overview.servers.len(),
        1,
        "relocated logical server must deduplicate in overview"
    );
    assert_eq!(overview.ready_trusted_count, 1);
    assert_eq!(overview.servers[0].write_url, new_w);
    assert!(overview.servers[0].is_starter_sync);
}

#[test]
fn stale_relocated_url_failure_does_not_poison_healthy_live_probe_cache() {
    let admin_sk = SigningKey::from_bytes(&[0x41u8; 32]);
    let lock_sk = SigningKey::from_bytes(&[0x42u8; 32]);
    let admin_hex = hex::encode(admin_sk.verifying_key().as_bytes());
    let lock_hex = hex::encode(lock_sk.verifying_key().as_bytes());
    let old_w = "https://old-host.example/sync.php";
    let new_w = "https://new-host.example/sync.php";
    let new_r = "https://new-host.example/d";

    let healthy_new = build_signed_probe_dto(&admin_sk, &lock_sk, new_w, new_r, 1_760_000_010);
    let failed_old = FrontendLockServerProbeResult {
        write_url: old_w.to_string(),
        read_url: String::new(),
        drop_pub: String::new(),
        admin_pub: String::new(),
        lock_pub: String::new(),
        delegation_valid: false,
        passed: false,
        probed_at_secs: 1_760_000_020,
        last_passed_at_secs: 0,
        delegation: None,
        error: Some("410 Gone".into()),
        ..healthy_new.clone()
    };
    let src_admins = std::collections::HashMap::from([
        (old_w.to_string(), admin_hex.clone()),
        (new_w.to_string(), admin_hex),
    ]);
    let offenders = humoco_wot::ServerOffenderList::new();

    // 1. Same-batch race in both orders preserves healthy live probe
    for batch in [
        vec![healthy_new.clone(), failed_old.clone()],
        vec![failed_old.clone(), healthy_new.clone()],
    ] {
        let mut cache = BTreeMap::new();
        assert!(merge_probed_lock_results_into_cache(
            &mut cache,
            batch,
            &src_admins,
            &offenders
        ));
        let entry = cache.get(&lock_hex).unwrap();
        assert!(entry.passed);
        assert_eq!(entry.write_url, new_w);
    }

    // 2. Warm healthy cache at new_w is not poisoned by a later failure at stale old_w
    let mut warm_cache = BTreeMap::from([(lock_hex.clone(), healthy_new.clone())]);
    assert!(!merge_probed_lock_results_into_cache(
        &mut warm_cache,
        vec![failed_old],
        &src_admins,
        &offenders,
    ));
    assert!(warm_cache.get(&lock_hex).unwrap().passed);

    // 3. Positive control: a newer failure at the SAME live URL (new_w) DOES mark passed=false
    let failed_same = FrontendLockServerProbeResult {
        passed: false,
        delegation_valid: false,
        lock_pub: String::new(),
        probed_at_secs: 1_760_000_030,
        last_passed_at_secs: 0,
        delegation: None,
        error: Some("timeout".into()),
        ..healthy_new
    };
    assert!(merge_probed_lock_results_into_cache(
        &mut warm_cache,
        vec![failed_same],
        &src_admins,
        &offenders
    ));
    assert!(!warm_cache.get(&lock_hex).unwrap().passed);
}

#[test]
fn estimate_deletable_ms_uses_p7d_for_test_only_and_p6m_for_regular_standards() {
    let now_secs = 1_767_225_600u64; // 2026-01-01T00:00:00Z
    let now_dt = chrono::DateTime::from_timestamp(now_secs as i64, 0).unwrap();

    let ft_ms = estimate_deletable_ms(
        now_secs,
        Some(human_money_core::BUILTIN_FREETALER_V1_TOML),
        Some("P3M"),
    );
    let ft_expected_dt = human_money_core::services::utils::add_iso8601_duration(
        human_money_core::services::utils::add_iso8601_duration(now_dt, "P3M").unwrap(),
        human_money_core::DEFAULT_TEST_L2_HISTORY_RETENTION,
    )
    .unwrap();
    assert_eq!(ft_ms, ft_expected_dt.timestamp_millis() as u64);

    let minuto_ms = estimate_deletable_ms(
        now_secs,
        Some(human_money_core::BUILTIN_MINUTO_V1_TOML),
        Some("P3Y"),
    );
    let minuto_valid_until = human_money_core::services::utils::round_up_date(
        human_money_core::services::utils::add_iso8601_duration(now_dt, "P3Y").unwrap(),
        "P1Y",
    )
    .unwrap();
    let minuto_expected_dt = human_money_core::services::utils::add_iso8601_duration(
        minuto_valid_until,
        human_money_core::DEFAULT_L2_HISTORY_RETENTION,
    )
    .unwrap();
    assert_eq!(minuto_ms, minuto_expected_dt.timestamp_millis() as u64);
}

#[test]
fn upsert_verified_lock_probe_preserves_last_passed_on_transport_fail_and_clears_on_server_fail() {
    let admin_sk = SigningKey::from_bytes(&[0x51u8; 32]);
    let lock_sk = SigningKey::from_bytes(&[0x52u8; 32]);
    let lock_hex = hex::encode(lock_sk.verifying_key().to_bytes());
    let wu = "https://postbox.example.org/sync.php";
    let ru = "https://postbox.example.org/d";
    let healthy = build_signed_probe_dto(&admin_sk, &lock_sk, wu, ru, 1_760_000_100);
    let mut cache = BTreeMap::new();
    assert!(crate::services::common::upsert_verified_lock_probe(
        &mut cache,
        healthy.clone(),
    ));
    assert_eq!(cache[&lock_hex].last_passed_at_secs, 1_760_000_100);

    // Pure transport failure (empty read_url & drop_pub, no sunset) preserves last_passed_at_secs
    let transport_fail = FrontendLockServerProbeResult {
        write_url: wu.to_string(),
        read_url: String::new(),
        drop_pub: String::new(),
        admin_pub: String::new(),
        lock_pub: lock_hex.clone(),
        delegation_valid: false,
        waf_probe_passed: false,
        selftest_passed: false,
        key_leak_safe: false,
        passed: false,
        latency_ms: 0,
        max_retention_quarter: 0,
        pow_base_bits: 0,
        allow_pow_tickets: false,
        ticket_pow_bits: 0,
        inode_warning: false,
        used_inodes: 0,
        max_inodes: 0,
        max_entries_per_bucket: None,
        max_entries_per_bound_bucket: None,
        probed_at_secs: 1_760_000_200,
        last_passed_at_secs: 0,
        delegation: None,
        sunset_at: None,
        error: Some("network timeout".to_string()),
    };
    assert!(crate::services::common::upsert_verified_lock_probe(
        &mut cache,
        transport_fail,
    ));
    let after_offline = &cache[&lock_hex];
    assert!(!after_offline.passed);
    assert_eq!(after_offline.last_passed_at_secs, 1_760_000_100);
    assert!(after_offline.is_cached_offline_eligible());

    // Active server failure (populated read_url/drop_pub with failed selftest) clears last_passed_at_secs -> fail-closed
    let active_fail = FrontendLockServerProbeResult {
        passed: false,
        selftest_passed: false,
        probed_at_secs: 1_760_000_300,
        last_passed_at_secs: 0,
        error: Some("Lock server probe failed (selftest=false)".to_string()),
        ..healthy.clone()
    };
    assert!(crate::services::common::upsert_verified_lock_probe(
        &mut cache,
        active_fail,
    ));
    let after_server_fail = &cache[&lock_hex];
    assert_eq!(after_server_fail.last_passed_at_secs, 0);
    assert!(!after_server_fail.is_cached_offline_eligible());

    // Definitive HTTP 404/410 from ?info (without "revoked" wording and empty read_url/drop_pub) clears last_passed_at_secs
    for http_code in [404u16, 410u16] {
        let mut c2 = BTreeMap::new();
        assert!(crate::services::common::upsert_verified_lock_probe(
            &mut c2,
            healthy.clone(),
        ));
        let http_err_probe = FrontendLockServerProbeResult {
            write_url: wu.to_string(),
            read_url: String::new(),
            drop_pub: String::new(),
            admin_pub: String::new(),
            lock_pub: lock_hex.clone(),
            delegation_valid: false,
            waf_probe_passed: false,
            selftest_passed: false,
            key_leak_safe: false,
            passed: false,
            latency_ms: 0,
            max_retention_quarter: 0,
            pow_base_bits: 0,
            allow_pow_tickets: false,
            ticket_pow_bits: 0,
            inode_warning: false,
            used_inodes: 0,
            max_inodes: 0,
            max_entries_per_bucket: None,
            max_entries_per_bound_bucket: None,
            probed_at_secs: 1_760_000_400,
            last_passed_at_secs: 0,
            delegation: None,
            sunset_at: None,
            error: Some(format!("Server returned HTTP {http_code} ?info")),
        };
        assert!(crate::services::common::upsert_verified_lock_probe(
            &mut c2,
            http_err_probe,
        ));
        assert_eq!(
            c2[&lock_hex].last_passed_at_secs, 0,
            "HTTP {http_code} must clear cached_offline eligibility"
        );
        assert!(!c2[&lock_hex].is_cached_offline_eligible());
    }
}

#[test]
fn overview_classifies_cached_offline_unverified_no_lock_and_retention() {
    let dir = TempDirGuard::new("overview_status_classify");
    let pw = "pw";
    let mut service =
        crate::test_support::setup_test_app(&dir, "Alice", crate::test_support::ALICE_PHRASE, pw);
    service.unlock_session(pw, 600).unwrap();

    let admin_cached = SigningKey::from_bytes(&[0x61u8; 32]);
    let lock_cached = SigningKey::from_bytes(&[0x62u8; 32]);
    let admin_unver = SigningKey::from_bytes(&[0x63u8; 32]);
    let lock_unver = SigningKey::from_bytes(&[0x64u8; 32]);
    let admin_nolock = SigningKey::from_bytes(&[0x65u8; 32]);
    let lock_nolock = SigningKey::from_bytes(&[0x66u8; 32]);

    let mut cached_probe = build_signed_probe_dto(
        &admin_cached,
        &lock_cached,
        "https://cached.example.org/sync.php",
        "https://cached.example.org/d",
        1_760_000_100,
    );
    cached_probe.max_retention_quarter = 8250;
    cached_probe.passed = false;
    cached_probe.last_passed_at_secs = 1_760_000_100;
    cached_probe.error = Some("network timeout".to_string());

    let mut unver_probe = build_signed_probe_dto(
        &admin_unver,
        &lock_unver,
        "https://unver.example.org/sync.php",
        "https://unver.example.org/d",
        1_760_000_100,
    );
    unver_probe.passed = false;
    unver_probe.delegation_valid = false;
    unver_probe.delegation = None;
    unver_probe.last_passed_at_secs = 0;

    let mut nolock_probe = build_signed_probe_dto(
        &admin_nolock,
        &lock_nolock,
        "https://nolock.example.org/sync.php",
        "https://nolock.example.org/d",
        1_760_000_100,
    );
    nolock_probe.passed = false;
    nolock_probe.delegation_valid = false;
    nolock_probe.delegation = None;
    nolock_probe.last_passed_at_secs = 0;
    nolock_probe.lock_pub = String::new();
    nolock_probe.error = Some("Lock channel is not enabled on this server".to_string());

    let mut policy = SecurityPolicy::default();
    for (adm, url, rurl) in [
        (
            &admin_cached,
            "https://cached.example.org/sync.php",
            "https://cached.example.org/d",
        ),
        (
            &admin_unver,
            "https://unver.example.org/sync.php",
            "https://unver.example.org/d",
        ),
        (
            &admin_nolock,
            "https://nolock.example.org/sync.php",
            "https://nolock.example.org/d",
        ),
    ] {
        let adm_hex = hex::encode(adm.verifying_key().to_bytes());
        policy.public_syncs.push(crate::settings::StoredPublicSync {
            write_url: url.to_string(),
            read_url: rurl.to_string(),
            drop_pub: adm_hex,
            access_pubkey: "aa".repeat(32),
            authorized_channels: vec!["post".to_string()],
            enabled: true,
            status: "active".to_string(),
            is_starter_sync: false,
            registration_mode: None,
            backup_ttl_days: None,
            register_url: None,
            sunset_at: None,
            revocation_reason: None,
            replacement: None,
        });
    }

    let mut lc = InternalLifecycleState::default();
    lc.l2_probe_cache
        .insert(cached_probe.lock_pub.clone(), cached_probe.clone());
    lc.l2_probe_cache
        .insert(unver_probe.lock_pub.clone(), unver_probe);
    lc.l2_probe_cache.insert(
        hex::encode(admin_nolock.verifying_key().to_bytes()),
        nolock_probe,
    );

    let state = AppState::new(service);
    let mut svc = state.lock_service().unwrap();
    let overview = build_lock_protection_overview_from_service(
        &state,
        &mut svc,
        &policy,
        &lc,
        None,
        None,
        Some(pw),
    )
    .unwrap();

    let status_of = |url: &str| {
        overview
            .servers
            .iter()
            .find(|s| s.write_url == url)
            .map(|s| s.status.as_str())
            .unwrap()
    };
    assert_eq!(
        status_of("https://cached.example.org/sync.php"),
        "cached_offline"
    );
    assert_eq!(
        status_of("https://unver.example.org/sync.php"),
        "unverified"
    );
    assert_eq!(status_of("https://nolock.example.org/sync.php"), "no_lock");
    assert_eq!(overview.ready_trusted_count, 0);
    assert!(overview.has_offline_cached_anchor);
    assert_eq!(overview.expected_source, "cached");
    assert_eq!(
        overview.expected_lock_pub.as_deref(),
        Some(cached_probe.lock_pub.as_str())
    );

    // Retention check also applies to cached_offline servers
    let short_ov = build_lock_protection_overview_from_service(
        &state,
        &mut svc,
        &policy,
        &lc,
        Some(human_money_core::BUILTIN_MINUTO_V1_TOML),
        Some("P40Y"),
        Some(pw),
    )
    .unwrap();
    let cached_short = short_ov
        .servers
        .iter()
        .find(|s| s.write_url == "https://cached.example.org/sync.php")
        .unwrap();
    assert_eq!(cached_short.status, "retention_too_short");
}

#[tokio::test]
async fn offline_deferred_unbound_anchors_are_unique_and_backfill_with_root_slot() {
    let dir = TempDirGuard::new("offline_deferred_unbound");
    let pw = "pw";
    let mut service =
        crate::test_support::setup_test_app(&dir, "Alice", crate::test_support::ALICE_PHRASE, pw);
    service.unlock_session(pw, 600).unwrap();

    let admin_sk = SigningKey::from_bytes(&[0x71u8; 32]);
    let lock_sk = SigningKey::from_bytes(&[0x72u8; 32]);
    let lock_pub = lock_sk.verifying_key().to_bytes();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let write_url = format!("http://127.0.0.1:{}/sync.php", port);
    let read_url = format!("http://127.0.0.1:{}/d", port);
    let mock_server = spawn_mock_lock_committee_server(
        listener,
        admin_sk.clone(),
        lock_sk.clone(),
        write_url.clone(),
        read_url.clone(),
        8250,
        false,
    );

    let mut cached_offline =
        build_signed_probe_dto(&admin_sk, &lock_sk, &write_url, &read_url, 1_760_000_100);
    cached_offline.max_retention_quarter = 8250;
    cached_offline.passed = false;
    cached_offline.last_passed_at_secs = 1_760_000_100;
    cached_offline.error = Some("network timeout".to_string());

    let mut policy = SecurityPolicy::default();
    policy.public_syncs.push(crate::settings::StoredPublicSync {
        write_url,
        read_url,
        drop_pub: hex::encode(admin_sk.verifying_key().to_bytes()),
        access_pubkey: "bb".repeat(32),
        authorized_channels: vec!["post".to_string()],
        enabled: true,
        status: "active".to_string(),
        is_starter_sync: false,
        registration_mode: None,
        backup_ttl_days: None,
        register_url: None,
        sunset_at: None,
        revocation_reason: None,
        replacement: None,
    });
    let mut lc = InternalLifecycleState::default();
    lc.l2_probe_cache
        .insert(cached_offline.lock_pub.clone(), cached_offline);

    let state = AppState::new(service);
    state.update_network_status(false, true, true);
    let session = {
        let mut s = state.lock_service().unwrap();
        state
            .save_security_policy(&mut s, policy, Some(pw))
            .unwrap();
        state.save_internal_lifecycle(&mut s, lc, Some(pw)).unwrap();
        state.session_token_for_service(&s).unwrap()
    };

    let horizon_ms = sync_client::current_unix_timestamp()
        .saturating_add(90 * 86_400)
        .saturating_mul(1000);
    let a1 = assemble_single_anchor_for_voucher(
        &state,
        &session,
        horizon_ms,
        Some(&hex::encode(lock_pub)),
        false,
        Some(pw),
    )
    .await
    .unwrap()
    .expect("first offline deferred anchor");
    let a2 = assemble_single_anchor_for_voucher(
        &state,
        &session,
        horizon_ms,
        Some(&hex::encode(lock_pub)),
        false,
        Some(pw),
    )
    .await
    .unwrap()
    .expect("second offline deferred anchor");
    assert_ne!(
        a1.anchor_id, a2.anchor_id,
        "offline ticket-less anchors must never be reused across vouchers"
    );

    let vdata = human_money_core::models::voucher::NewVoucherData {
        validity_duration: Some("P3M".to_string()),
        non_redeemable_test_voucher: true,
        nominal_value: human_money_core::models::voucher::ValueDefinition {
            amount: "10".to_string(),
            unit: "Test".to_string(),
            ..Default::default()
        },
        creator_profile: human_money_core::models::profile::PublicProfile {
            first_name: Some("Alice".to_string()),
            last_name: Some("Test".to_string()),
            ..Default::default()
        },
        layer2_anchor: Some(a1.anchor_id),
        ..Default::default()
    };
    let expected_root_slot = {
        let mut s = state.lock_service().unwrap();
        let v = s
            .create_new_voucher(human_money_core::BUILTIN_FREETALER_V1_TOML, vdata, Some(pw))
            .unwrap();
        let ds = human_money_core::services::l2_gateway::derive_challenge_tag_bytes(
            v.transactions.first().unwrap(),
        )
        .unwrap();
        let mut lc_online = state
            .get_or_load_internal_lifecycle(&mut s, Some(pw))
            .unwrap();
        let p = lc_online
            .l2_probe_cache
            .get_mut(&hex::encode(lock_pub))
            .unwrap();
        p.passed = true;
        p.error = None;
        state
            .save_internal_lifecycle(&mut s, lc_online, Some(pw))
            .unwrap();
        human_money_core::humoco_proto::derive_slot(&a1.anchor_id, &ds)
    };
    state.update_network_status(true, true, true);

    let client = sync_client::create_sync_probe_client();
    let remaining =
        backfill_missing_genesis_tickets_for_owned_vouchers(&state, &session, &client, Some(pw))
            .await;
    assert_eq!(remaining, 0);

    let bound_slots = state
        .with_session(&session, |s| {
            s.with_wallet(|w| {
                w.profile
                    .l2_genesis_tickets
                    .get(&hex::encode(a1.anchor_id))
                    .map(|ts| ts.iter().map(|t| t.bound_root_slot).collect::<Vec<_>>())
                    .unwrap_or_default()
            })
            .map_err(crate::models::FrontendError::from)
        })
        .unwrap()
        .unwrap();
    assert_eq!(bound_slots, vec![Some(expected_root_slot)]);
    drop(mock_server);
}

#[tokio::test]
async fn offline_bound_skips_network_and_unbackfillable_vouchers_do_not_loop() {
    let dir = TempDirGuard::new("offline_bound_and_unbackfillable");
    let pw = "pw";
    let mut service =
        crate::test_support::setup_test_app(&dir, "Alice", crate::test_support::ALICE_PHRASE, pw);
    service.unlock_session(pw, 600).unwrap();

    let dead_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let dead_port = dead_listener.local_addr().unwrap().port();
    drop(dead_listener);
    let admin_sk = SigningKey::from_bytes(&[0x73u8; 32]);
    let lock_sk = SigningKey::from_bytes(&[0x74u8; 32]);
    let lock_hex = hex::encode(lock_sk.verifying_key().to_bytes());
    let write_url = format!("http://127.0.0.1:{}/sync.php", dead_port);
    let read_url = format!("http://127.0.0.1:{}/d", dead_port);

    // Cache still says passed=true while device goes offline -> bound voucher MUST still defer with offline_deferred=true
    let mut live_cached =
        build_signed_probe_dto(&admin_sk, &lock_sk, &write_url, &read_url, 1_760_000_100);
    live_cached.max_retention_quarter = 8250;
    let mut policy = SecurityPolicy::default();
    policy.public_syncs.push(crate::settings::StoredPublicSync {
        write_url,
        read_url,
        drop_pub: hex::encode(admin_sk.verifying_key().to_bytes()),
        access_pubkey: "bb".repeat(32),
        authorized_channels: vec!["post".to_string()],
        enabled: true,
        status: "active".to_string(),
        is_starter_sync: false,
        registration_mode: None,
        backup_ttl_days: None,
        register_url: None,
        sunset_at: None,
        revocation_reason: None,
        replacement: None,
    });
    let mut lc = InternalLifecycleState::default();
    lc.l2_probe_cache.insert(lock_hex.clone(), live_cached);

    let state = AppState::new(service);
    state.update_network_status(false, true, true);
    let session = {
        let mut s = state.lock_service().unwrap();
        state
            .save_security_policy(&mut s, policy, Some(pw))
            .unwrap();
        state.save_internal_lifecycle(&mut s, lc, Some(pw)).unwrap();
        state.session_token_for_service(&s).unwrap()
    };

    let horizon_ms = sync_client::current_unix_timestamp()
        .saturating_add(90 * 86_400)
        .saturating_mul(1000);
    let bound = assemble_bound_single_anchor_manifest(
        &state,
        &session,
        horizon_ms,
        Some(&lock_hex),
        false,
        Some(pw),
    )
    .await
    .unwrap()
    .expect("offline deferred bound manifest");
    assert!(
        bound.offline_deferred,
        "bound voucher must defer offline even when cache still has passed=true"
    );

    // Attach voucher to bound anchor, remove probe from cache (un-backfillable), and confirm remaining == 0
    let vdata = human_money_core::models::voucher::NewVoucherData {
        validity_duration: Some("P3M".to_string()),
        non_redeemable_test_voucher: true,
        nominal_value: human_money_core::models::voucher::ValueDefinition {
            amount: "10".to_string(),
            unit: "Test".to_string(),
            ..Default::default()
        },
        creator_profile: human_money_core::models::profile::PublicProfile {
            first_name: Some("Alice".to_string()),
            last_name: Some("Test".to_string()),
            ..Default::default()
        },
        layer2_anchor: Some(bound.anchor_id),
        ..Default::default()
    };
    {
        let mut s = state.lock_service().unwrap();
        s.create_new_voucher(human_money_core::BUILTIN_FREETALER_V1_TOML, vdata, Some(pw))
            .unwrap();
        let mut lc_empty = state
            .get_or_load_internal_lifecycle(&mut s, Some(pw))
            .unwrap();
        lc_empty.l2_probe_cache.clear();
        state
            .save_internal_lifecycle(&mut s, lc_empty, Some(pw))
            .unwrap();
    }
    state.update_network_status(true, true, true);
    let client = sync_client::create_sync_probe_client();
    let remaining =
        backfill_missing_genesis_tickets_for_owned_vouchers(&state, &session, &client, Some(pw))
            .await;
    assert_eq!(
        remaining, 0,
        "un-backfillable voucher on missing/removed server must not cause infinite coordinator retries"
    );
}

#[tokio::test]
async fn coordinator_lock_refresh_stays_incomplete_while_trusted_server_is_cached_offline() {
    let dir = TempDirGuard::new("coord_cached_offline_incomplete");
    let pw = "pw";
    let mut service =
        crate::test_support::setup_test_app(&dir, "Alice", crate::test_support::ALICE_PHRASE, pw);
    service.unlock_session(pw, 600).unwrap();

    let dead_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let dead_port = dead_listener.local_addr().unwrap().port();
    drop(dead_listener);
    let admin_sk = SigningKey::from_bytes(&[0x75u8; 32]);
    let lock_sk = SigningKey::from_bytes(&[0x76u8; 32]);
    let write_url = format!("http://127.0.0.1:{}/sync.php", dead_port);
    let read_url = format!("http://127.0.0.1:{}/d", dead_port);

    let mut cached_offline =
        build_signed_probe_dto(&admin_sk, &lock_sk, &write_url, &read_url, 1_760_000_100);
    cached_offline.max_retention_quarter = 8250;
    cached_offline.passed = false;
    cached_offline.last_passed_at_secs = 1_760_000_100;
    cached_offline.error = Some("network timeout".to_string());

    let mut policy = SecurityPolicy::default();
    policy.public_syncs.push(crate::settings::StoredPublicSync {
        write_url,
        read_url,
        drop_pub: hex::encode(admin_sk.verifying_key().to_bytes()),
        access_pubkey: "bb".repeat(32),
        authorized_channels: vec!["post".to_string()],
        enabled: true,
        status: "active".to_string(),
        is_starter_sync: false,
        registration_mode: None,
        backup_ttl_days: None,
        register_url: None,
        sunset_at: None,
        revocation_reason: None,
        replacement: None,
    });
    let mut lc = InternalLifecycleState::default();
    lc.l2_probe_cache
        .insert(cached_offline.lock_pub.clone(), cached_offline);

    let state = AppState::new(service);
    state.update_network_status(true, true, true);
    {
        let mut s = state.lock_service().unwrap();
        state
            .save_security_policy(&mut s, policy, Some(pw))
            .unwrap();
        state.save_internal_lifecycle(&mut s, lc, Some(pw)).unwrap();
    }
    let done =
        crate::services::l2_anchor_service::refresh_lock_servers_for_coordinator(&state).await;
    assert!(
        !done,
        "coordinator must keep retrying while a trusted server is cached_offline"
    );
}

#[tokio::test]
async fn permanent_422_and_507_rejections_block_offline_deferred_fallback() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    for (status_line, body, tag) in [
        (
            "422 Unprocessable Entity",
            r#"{"error":"server_draining"}"#,
            "perm_422",
        ),
        (
            "507 Insufficient Storage",
            r#"{"error":"bucket_full"}"#,
            "perm_507",
        ),
    ] {
        let hits = std::sync::Arc::new(AtomicUsize::new(0));
        let hits_srv = hits.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let base_url = format!("http://127.0.0.1:{}", addr.port());
        let resp = format!(
            "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let server_handle = tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).await.expect("mock server read");
                assert!(n > 0, "mock server must receive HTTP request");
                hits_srv.fetch_add(1, Ordering::SeqCst);
                stream
                    .write_all(resp.as_bytes())
                    .await
                    .expect("mock server write");
            }
        });

        let dir = TempDirGuard::new(tag);
        let pw = "pw";
        let mut service = crate::test_support::setup_test_app(
            &dir,
            "Alice",
            crate::test_support::ALICE_PHRASE,
            pw,
        );
        service.unlock_session(pw, 600).unwrap();

        let admin_sk = SigningKey::from_bytes(&[0x81u8; 32]);
        let lock_sk = SigningKey::from_bytes(&[0x82u8; 32]);
        let lock_hex = hex::encode(lock_sk.verifying_key().to_bytes());
        let write_url = format!("{}/sync.php", base_url);
        let read_url = format!("{}/d", base_url);

        let mut live_probe =
            build_signed_probe_dto(&admin_sk, &lock_sk, &write_url, &read_url, 1_760_000_100);
        live_probe.max_retention_quarter = 8250;
        let mut policy = SecurityPolicy::default();
        policy.public_syncs.push(crate::settings::StoredPublicSync {
            write_url,
            read_url,
            drop_pub: hex::encode(admin_sk.verifying_key().to_bytes()),
            access_pubkey: "cc".repeat(32),
            authorized_channels: vec!["post".to_string()],
            enabled: true,
            status: "active".to_string(),
            is_starter_sync: false,
            registration_mode: None,
            backup_ttl_days: None,
            register_url: None,
            sunset_at: None,
            revocation_reason: None,
            replacement: None,
        });
        let mut lc = InternalLifecycleState::default();
        lc.l2_probe_cache.insert(lock_hex.clone(), live_probe);

        let state = AppState::new(service);
        state.update_network_status(true, true, true);
        let session = {
            let mut s = state.lock_service().unwrap();
            state
                .save_security_policy(&mut s, policy, Some(pw))
                .unwrap();
            state.save_internal_lifecycle(&mut s, lc, Some(pw)).unwrap();
            state.session_token_for_service(&s).unwrap()
        };

        let horizon_ms = sync_client::current_unix_timestamp()
            .saturating_add(90 * 86_400)
            .saturating_mul(1000);
        let err = assemble_single_anchor_for_voucher(
            &state,
            &session,
            horizon_ms,
            Some(&lock_hex),
            false,
            Some(pw),
        )
        .await
        .expect_err("non-transient rejection must NOT fall back to offline deferred anchor");
        assert_eq!(err.code, "error.voucher.selectedLockServerUnavailable");
        assert!(
            hits.load(Ordering::SeqCst) >= 1,
            "mock server must actually have served HTTP {status_line}"
        );
        server_handle.abort();
    }
}

#[test]
fn newer_healthy_probe_wins_over_older_failed_lexicographically_larger_key() {
    let dir = TempDirGuard::new("l2_overview_newest_probe_wins");
    let pw = "pw-overview-rank";
    let mut service = crate::test_support::setup_test_app(
        dir.as_ref(),
        "Alice Probe Rank",
        crate::test_support::ALICE_PHRASE,
        pw,
    );
    service.unlock_session(pw, 3600).unwrap();

    let admin_sk = SigningKey::from_bytes(&[0x91u8; 32]);
    let old_lock_sk = SigningKey::from_bytes(&[0x92u8; 32]);
    let new_lock_sk = SigningKey::from_bytes(&[0x93u8; 32]);
    let write_url = "https://postbox.example/sync.php".to_string();
    let read_url = "https://postbox.example/d".to_string();

    let mut older_failed = build_signed_probe_dto(
        &admin_sk,
        &old_lock_sk,
        &write_url,
        &read_url,
        1_760_000_100,
    );
    older_failed.passed = false;
    older_failed.delegation_valid = false;
    older_failed.error = Some("delegation missing".to_string());

    let newer_healthy = build_signed_probe_dto(
        &admin_sk,
        &new_lock_sk,
        &write_url,
        &read_url,
        1_760_000_500,
    );
    assert!(newer_healthy.passed && newer_healthy.delegation_valid);

    let mut policy = SecurityPolicy::default();
    policy.public_syncs.push(crate::settings::StoredPublicSync {
        write_url: write_url.clone(),
        read_url,
        drop_pub: hex::encode(admin_sk.verifying_key().as_bytes()),
        access_pubkey: "dd".repeat(32),
        authorized_channels: vec!["post".to_string()],
        enabled: true,
        status: "active".to_string(),
        is_starter_sync: false,
        registration_mode: None,
        backup_ttl_days: None,
        register_url: None,
        sunset_at: None,
        revocation_reason: None,
        replacement: None,
    });

    let mut lc = InternalLifecycleState::default();
    // Deliberately store older failed probe under a lexicographically larger key.
    lc.l2_probe_cache.insert("ff".repeat(32), older_failed);
    lc.l2_probe_cache
        .insert("11".repeat(32), newer_healthy.clone());

    let state = AppState::new(service);
    {
        let mut s = state.lock_service().unwrap();
        state
            .save_security_policy(&mut s, policy, Some(pw))
            .unwrap();
        state.save_internal_lifecycle(&mut s, lc, Some(pw)).unwrap();
    }

    let overview =
        get_lock_protection_overview_impl(None, None, &state).expect("overview should succeed");
    assert_eq!(overview.ready_trusted_count, 1);
    assert_eq!(overview.servers.len(), 1);
    assert_eq!(overview.servers[0].status, "ok");
    assert_eq!(overview.servers[0].lock_pub, newer_healthy.lock_pub);
}

#[test]
fn test_overview_marks_unreferenced_cache_only_entry_untrusted_and_clears_after_eviction() {
    let dir_guard = TempDirGuard(crate::test_support::temp_test_dir("l2_overview_cache_only"));
    let pw = "pw-overview-none";
    let mut service = crate::test_support::setup_test_app(
        &dir_guard.0,
        "Alice",
        crate::test_support::ALICE_PHRASE,
        pw,
    );
    service.unlock_session(pw, 600).unwrap();
    let admin_sk = ed25519_dalek::SigningKey::from_bytes(&[0x51; 32]);
    let lock_sk = ed25519_dalek::SigningKey::from_bytes(&[0x52; 32]);
    let lock_pub = lock_sk.verifying_key().to_bytes();
    let del = crate::sync_client::signed_lock_delegation_dto_for_test(
        &admin_sk,
        lock_pub,
        "https://removed.example/sync.php",
        "https://removed.example/d",
        1_760_000_000,
    );
    let orphan_probe = FrontendLockServerProbeResult {
        write_url: "https://removed.example/sync.php".to_string(),
        read_url: "https://removed.example/d".to_string(),
        drop_pub: hex::encode(admin_sk.verifying_key().as_bytes()),
        admin_pub: hex::encode(admin_sk.verifying_key().as_bytes()),
        lock_pub: hex::encode(lock_pub),
        delegation_valid: true,
        waf_probe_passed: true,
        selftest_passed: true,
        key_leak_safe: true,
        passed: false,
        latency_ms: 10,
        max_retention_quarter: 8200,
        pow_base_bits: 0,
        allow_pow_tickets: true,
        ticket_pow_bits: 0,
        inode_warning: false,
        used_inodes: 0,
        max_inodes: 1000,
        max_entries_per_bucket: None,
        max_entries_per_bound_bucket: None,
        probed_at_secs: 1_760_000_000,
        last_passed_at_secs: 1_760_000_000,
        delegation: Some(del),
        sunset_at: None,
        error: Some("offline".to_string()),
    };
    let mut lc = InternalLifecycleState::default();
    let orphan_key = orphan_probe.lock_pub.clone();
    lc.l2_probe_cache.insert(orphan_key.clone(), orphan_probe);
    let state = AppState::new(service);
    {
        let mut s = state.lock_service().unwrap();
        state
            .save_internal_lifecycle(&mut s, lc.clone(), Some(pw))
            .unwrap();
    }
    let overview_cached = get_lock_protection_overview_impl(None, Some(pw), &state).unwrap();
    assert_eq!(overview_cached.ready_trusted_count, 0);
    assert_ne!(overview_cached.status, "ready");
    assert_eq!(overview_cached.servers.len(), 1);
    assert!(!overview_cached.servers[0].trusted);

    // After eviction from l2_probe_cache (as finalize_public_sync_local_removal performs), overview is empty/none
    lc.l2_probe_cache.remove(&orphan_key);
    {
        let mut s = state.lock_service().unwrap();
        state.save_internal_lifecycle(&mut s, lc, Some(pw)).unwrap();
    }
    let overview_evicted = get_lock_protection_overview_impl(None, Some(pw), &state).unwrap();
    assert!(overview_evicted.servers.is_empty());
    assert_eq!(overview_evicted.status, "none");
}

#[test]
fn test_is_transient_lock_error_classifies_retryable_vs_permanent() {
    use crate::sync_client::SyncClientError;
    assert!(super::anchor::is_transient_lock_error(
        &SyncClientError::Transport("timeout".to_string())
    ));
    assert!(super::anchor::is_transient_lock_error(
        &SyncClientError::RateLimited {
            status: 429,
            retry_after_secs: 10,
            context: "lock".to_string(),
            snippet: String::new(),
        }
    ));
    assert!(super::anchor::is_transient_lock_error(
        &SyncClientError::HttpStatus {
            status: 503,
            retry_after_secs: None,
            context: "lock".to_string(),
            snippet: String::new(),
        }
    ));
    assert!(!super::anchor::is_transient_lock_error(
        &SyncClientError::HttpStatus {
            status: 422,
            retry_after_secs: None,
            context: "lock".to_string(),
            snippet: String::new(),
        }
    ));
    assert!(!super::anchor::is_transient_lock_error(
        &SyncClientError::HttpStatus {
            status: 507,
            retry_after_secs: None,
            context: "lock".to_string(),
            snippet: String::new(),
        }
    ));
}
