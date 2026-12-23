use std::time::Duration;

use human_money_core::app_service::l2_intents::L2SendIntent;
use human_money_core::app_service::AppService;
use human_money_core::humoco_proto::manifest::AnchorManifest;
use rand::RngCore;

use crate::gateway_resolver::{summarize_intent_dispatch, IntentDispatchObservation};
use crate::l2_lifecycle::is_server_key_revoked;
use crate::models::FrontendError;
use crate::services::common::ensure_restore_l2_reconciled;
use crate::state::AppState;

/// Unified pre-flight checks enforced across value-outflow, claim, swap, issuance, and endorsement paths.
pub struct ValueOutflowPreflight<'a> {
    pub require_restore_reconciled: bool,
    pub check_known_offender_dids: &'a [&'a str],
    pub check_blocking_intent_local_ids: &'a [&'a str],
    pub check_anchor_id_quorum_health: Option<[u8; 32]>,
    pub preverified_anchor_manifest: Option<&'a AnchorManifest>,
}

/// Generates a fresh 32-byte non-zero Sync Lock request nonce.
pub(crate) fn random_non_zero_nonce() -> [u8; 32] {
    let mut nonce = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut nonce);
    if nonce == [0u8; 32] {
        nonce[0] = 1;
    }
    nonce
}

/// Runs configured pre-flight safety checks synchronously under the locked `AppService`.
pub fn run_value_outflow_preflight(
    state: &AppState,
    service: &mut AppService,
    password: Option<&str>,
    req: &ValueOutflowPreflight<'_>,
) -> Result<(), FrontendError> {
    if req.require_restore_reconciled {
        ensure_restore_l2_reconciled(state, service, password)?;
    }

    if req.require_restore_reconciled
        || !req.check_known_offender_dids.is_empty()
        || !req.check_blocking_intent_local_ids.is_empty()
    {
        service
            .with_wallet(|wallet| -> Result<(), FrontendError> {
                for did in req.check_known_offender_dids {
                    wallet
                        .assert_not_known_offender(did)
                        .map_err(FrontendError::from)?;
                }
                for local_id in req.check_blocking_intent_local_ids {
                    wallet
                        .assert_no_blocking_l2_intent(local_id)
                        .map_err(FrontendError::from)?;
                }
                Ok(())
            })
            .map_err(FrontendError::from)??;
    }

    if let Some(anchor_id) = req.check_anchor_id_quorum_health {
        let anchor_hex = hex::encode(anchor_id);
        let manifest = if let Some(preverified) = req.preverified_anchor_manifest {
            preverified.clone()
        } else {
            service
                .with_wallet(|w| w.profile.l2_anchor_manifests.get(&anchor_hex).cloned())
                .map_err(FrontendError::from)?
                .ok_or_else(|| {
                    FrontendError::with_code(
                        "error.l2.anchorManifestMissing",
                        format!("Anchor manifest not found for {anchor_hex}"),
                    )
                })?
        };
        manifest
            .verify_anchor_id(&anchor_id)
            .map_err(|e| FrontendError::from(format!("Invalid anchor manifest: {e}")))?;

        let offenders = state.get_or_load_server_offender_list(service, password)?;
        let srv = &manifest.server;
        if is_server_key_revoked(&offenders, &srv.lock_pub, Some(&srv.admin_pub)) {
            return Err(FrontendError::with_code(
                "error.l2.anchorQuorumUnhealthy",
                "Pinned protection server is revoked/banned",
            ));
        }
    }

    Ok(())
}

/// Builds a full hop-0 catch-up `entries` list and verified heal receipts from `intent.entries`
/// (and optional wallet profile `l2_lock_receipts`) when `intent.entries` already starts at
/// hop 0 and a lagging server returned HTTP `422` (`missing_parent`).
pub(crate) fn build_hop0_catchup_for_intent(
    intent: &L2SendIntent,
    pow_base_bits: u32,
    profile_receipts: Option<
        &std::collections::BTreeMap<
            String,
            Vec<human_money_core::humoco_proto::types::LockReceipt>,
        >,
    >,
) -> Option<(
    Vec<String>,
    Vec<human_money_core::humoco_proto::types::LockReceipt>,
)> {
    if intent.entries.first().map(|e| e.depth) != Some(0) {
        return None;
    }
    let mut entries = intent.entries.clone();
    if pow_base_bits > 0 {
        for entry in &mut entries {
            let req_bits = human_money_core::humoco_proto::crypto::required_lock_pow_bits(
                pow_base_bits,
                entry.depth,
            );
            if !human_money_core::humoco_proto::crypto::verify_lock_pow(
                &entry.slot,
                &entry.child_lock,
                entry.depth,
                entry.pow_nonce,
                req_bits,
            ) {
                entry.pow_nonce = human_money_core::humoco_proto::crypto::solve_lock_pow(
                    &entry.slot,
                    &entry.child_lock,
                    entry.depth,
                    req_bits,
                    entry.pow_nonce,
                    1u64 << 24,
                )?;
            }
        }
    }
    let mut entries_hex = Vec::with_capacity(entries.len());
    for entry in entries {
        let wire = entry.to_wire_bytes().ok()?;
        entries_hex.push(hex::encode(wire));
    }
    let empty_receipts = std::collections::BTreeMap::new();
    let receipts = human_money_core::services::l2_gateway::collect_verified_intent_heal_receipts(
        intent,
        profile_receipts.unwrap_or(&empty_receipts),
    );
    Some((entries_hex, receipts))
}

/// Lazily loads profile `l2_lock_receipts` from the unlocked wallet session (if still
/// active) and builds a hop-0 catch-up payload for `intent`.
pub(crate) fn build_hop0_catchup_from_session(
    state: &AppState,
    session: &crate::session::SessionToken,
    intent: &L2SendIntent,
    pow_base_bits: u32,
) -> Option<(
    Vec<String>,
    Vec<human_money_core::humoco_proto::types::LockReceipt>,
)> {
    if intent.entries.first().map(|e| e.depth) != Some(0) {
        return None;
    }
    state
        .with_session(session, |service| {
            service
                .with_wallet(|w| {
                    build_hop0_catchup_for_intent(
                        intent,
                        pow_base_bits,
                        Some(&w.profile.l2_lock_receipts),
                    )
                })
                .map_err(FrontendError::from)
        })
        .ok()
        .flatten()
        .flatten()
        .or_else(|| build_hop0_catchup_for_intent(intent, pow_base_bits, None))
}

/// Checks whether a dispatch observed `507 bucket_entry_limit_reached` or series anchor usage,
/// updating sealed `STORE_L2_LIFECYCLE` rollover tracking accordingly.
pub(crate) fn record_series_dispatch_feedback(
    service: &mut human_money_core::app_service::AppService,
    intent: &L2SendIntent,
    dispatch: &crate::gateway_resolver::CommitteeDispatchResult,
    password: Option<&str>,
) {
    let anchor_hex = hex::encode(intent.anchor_id);
    let hit_limit = dispatch
        .rejected_errors
        .iter()
        .any(|(_, status, err)| *status == 507 && err == "bucket_entry_limit_reached");
    if hit_limit {
        crate::l2_lifecycle::mark_series_anchor_full(service, &anchor_hex, password);
    }
}

/// Dispatches staged durable `L2SendIntent`s to their committee servers, handles `409 epoch_frozen`
/// manifest upgrades and `410 revoked` relocations via the shared upgrade path, verifies competing
/// entries resiliently, persists server equivocation proofs with delegation cache lookups, and
/// returns honest dispatch observations.
pub async fn dispatch_l2_send_intents(
    state: &AppState,
    session: &crate::session::SessionToken,
    intents: &[L2SendIntent],
    pow_base_bits: u32,
    password: Option<&str>,
) -> Result<Vec<IntentDispatchObservation>, FrontendError> {
    if intents.is_empty() {
        return Ok(Vec::new());
    }

    let client = crate::sync_client::create_sync_http_client();
    let now_ms = u64::try_from(chrono::Utc::now().timestamp_millis())
        .map_err(|_| FrontendError::from("Invalid verification time".to_string()))?;
    let mut l2_dispatch = Vec::with_capacity(intents.len());

    for intent in intents {
        let local_id = &intent.local_instance_id;
        crate::intent_reconciliation::ensure_missing_genesis_ticket_for_intent(
            state, session, &client, local_id, password,
        )
        .await;
        let (active_nonce, reqs_res, mut lifecycle, creator_id, guarantor_dids) = state
            .with_session_required(
                session,
                "Wallet session changed during L2 dispatch",
                |service| {
                    let nonce = random_non_zero_nonce();
                    let known_heads = crate::state::load_known_head_receipts_for_anchor(
                        service,
                        &intent.anchor_id,
                        password,
                    )?;
                    let offenders = state.get_or_load_server_offender_list(service, password)?;
                    let lifecycle = match state.get_or_load_internal_lifecycle(service, password) {
                        Ok(lc) => lc,
                        Err(err) => {
                            log::warn!(
                                "Failed to load internal lifecycle probe cache before L2 intent dispatch ({}): {}",
                                local_id,
                                err
                            );
                            Default::default()
                        }
                    };
                    let known_head = known_heads.get(&intent.manifest.server.lock_pub);
                    let reqs_res = service
                        .build_intent_lock_request_chunks(
                            local_id,
                            &nonce,
                            known_head,
                            true,
                            pow_base_bits,
                        )
                        .map(|mut reqs| {
                            crate::intent_reconciliation::filter_offender_servers_from_chunks(
                                &mut reqs,
                                &offenders,
                            );
                            reqs
                        })
                        .map_err(FrontendError::from);
                    let (creator_id, guarantor_dids) = service
                        .with_wallet(|w| {
                            crate::intent_reconciliation::resolve_voucher_for_intent(w, intent)
                                .map(|v| {
                                    let creator = v.creator_profile.id.clone();
                                    let guarantors = v
                                        .signatures
                                        .iter()
                                        .filter(|s| s.role.eq_ignore_ascii_case("guarantor"))
                                        .map(|s| s.signer_id.clone())
                                        .collect::<Vec<_>>();
                                    (creator, guarantors)
                                })
                                .unwrap_or((None, Vec::new()))
                        })
                        .map_err(FrontendError::from)?;
                    Ok((nonce, reqs_res, lifecycle, creator_id, guarantor_dids))
                },
            )?;

        let request_chunks = match reqs_res {
            Ok(reqs) => reqs,
            Err(err) => {
                log::warn!(
                    "Failed to build L2 intent committee requests for {}: {}",
                    local_id,
                    err.message
                );
                l2_dispatch.push(IntentDispatchObservation {
                    local_instance_id: local_id.clone(),
                    status: crate::gateway_resolver::IntentDispatchStatus::Pending,
                    http_status: None,
                    server_url: Some(intent.manifest.server.write_url.clone()),
                });
                continue;
            }
        };

        let Some(outcome) = crate::intent_reconciliation::dispatch_intent_waves_with_upgrade(
            state,
            session,
            &client,
            &mut lifecycle,
            intent,
            active_nonce,
            &request_chunks,
            creator_id.as_deref(),
            &guarantor_dids,
            pow_base_bits,
            Duration::from_secs(4),
            password,
        )
        .await?
        else {
            return Err(FrontendError::from(
                "Wallet session changed during L2 dispatch".to_string(),
            ));
        };

        let record_out = match crate::intent_reconciliation::record_intent_dispatch_outcome(
            state,
            session,
            &client,
            &lifecycle,
            intent,
            &outcome.active_nonce,
            &outcome.effective_manifest,
            &outcome.evidence,
            now_ms,
            password,
        )
        .await
        {
            Ok(Some(rec)) => rec,
            Ok(None) => {
                return Err(FrontendError::from(
                    "Wallet session changed before L2 intent receipts could be persisted"
                        .to_string(),
                ));
            }
            Err(err) => {
                log::warn!("Recording L2 send intent receipts failed: {}", err.message);
                crate::intent_reconciliation::IntentRecordOutcome {
                    receipts_recorded_ok: false,
                    has_verified_ok: false,
                    has_verified_conflict: false,
                    expired_by_retention: false,
                }
            }
        };

        let mut obs = summarize_intent_dispatch(
            local_id,
            &outcome.evidence.dispatch,
            Some(&outcome.effective_manifest.server.write_url),
        );
        if !record_out.receipts_recorded_ok {
            obs.status = crate::gateway_resolver::IntentDispatchStatus::Pending;
        } else if record_out.has_verified_conflict {
            obs.status = crate::gateway_resolver::IntentDispatchStatus::Conflicted;
        } else if obs.status == crate::gateway_resolver::IntentDispatchStatus::Conflicted {
            obs.status = if record_out.has_verified_ok {
                crate::gateway_resolver::IntentDispatchStatus::Confirmed
            } else {
                crate::gateway_resolver::IntentDispatchStatus::Pending
            };
        }
        l2_dispatch.push(obs);
    }

    Ok(l2_dispatch)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::fs_helpers::TempDirGuard;
    use ed25519_dalek::{Signer, SigningKey};
    use human_money_core::{
        humoco_proto::{
            crypto::DEFAULT_LOCK_POW_BASE_BITS,
            encode_quarter,
            manifest::{AnchorManifest, GenesisTicket, ServerEntry},
        },
        models::{
            conflict::{ConflictRole, ProofOfDoubleSpend, ProofStoreEntry},
            profile::PublicProfile,
            voucher::ValueDefinition,
        },
        services::l2_gateway,
        test_utils::{self, ACTORS},
        NewVoucherData,
    };
    use std::collections::HashMap;
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn make_creator_server_entry(addr: std::net::SocketAddr, sk: &SigningKey) -> ServerEntry {
        crate::sync_client::signed_server_entry_for_test(
            format!("http://{addr}/sync.php"),
            format!("http://{addr}/d"),
            sk,
            sk.verifying_key().to_bytes(),
        )
    }

    fn register_anchored_voucher(
        service: &mut AppService,
        addr: std::net::SocketAddr,
        sk: &SigningKey,
        anchor_nonce: &[u8; 32],
        pw: &str,
    ) -> (AnchorManifest, [u8; 32], String, SigningKey) {
        let mig_sk = service
            .with_wallet_and_identity(|_, id| {
                l2_gateway::derive_anchor_root_signing_key(id, anchor_nonce)
            })
            .unwrap()
            .unwrap();
        let retain_q = encode_quarter(2035, 4).unwrap();
        let manifest = AnchorManifest {
            server: make_creator_server_entry(addr, sk),
            creator_root_pub: mig_sk.verifying_key().to_bytes(),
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
        service
            .register_l2_anchor_template_with_nonce(
                manifest.clone(),
                vec![ticket],
                Some(anchor_nonce),
                Some(pw),
            )
            .unwrap();

        let user_id = service
            .with_wallet(|w| w.get_user_id().to_string())
            .unwrap();
        let std_toml = human_money_core::test_utils::REGULAR_TEST_STANDARD_TOML.clone();
        service
            .create_new_voucher(
                &std_toml,
                NewVoucherData {
                    creator_profile: PublicProfile {
                        id: Some(user_id),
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
        let local_id = service
            .with_wallet_and_identity(|w, id| w.list_vouchers(id, None, None, None))
            .unwrap()[0]
            .local_instance_id
            .clone();
        (manifest, anchor_id, local_id, mig_sk)
    }

    fn spawn_single_http_response(
        listener: tokio::net::TcpListener,
        hits: Arc<AtomicUsize>,
        status_line: &'static str,
        body: String,
    ) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            if let Ok((mut sock, _)) = listener.accept().await {
                hits.fetch_add(1, Ordering::SeqCst);
                let mut buf = vec![0u8; 16384];
                let read_n = sock.read(&mut buf).await.unwrap();
                assert!(read_n > 0);
                let resp = format!(
                    "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                sock.write_all(resp.as_bytes()).await.unwrap();
            }
        })
    }

    #[tokio::test]
    async fn k2_corrupt_known_heads_blocks_intent_dispatch_without_http() {
        let dir_guard = TempDirGuard(crate::test_support::temp_test_dir(
            "k2_corrupt_sidecar_preflight",
        ));
        let pw = "test-pw";
        let (mut service, _) =
            test_utils::setup_service_with_profile(&dir_guard.0, &ACTORS.alice, "Alice", pw);
        service.unlock_session(pw, 600).unwrap();

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_bg = Arc::clone(&hits);
        let server_task = tokio::spawn(async move {
            while let Ok((_sock, _)) = listener.accept().await {
                hits_bg.fetch_add(1, Ordering::SeqCst);
            }
        });

        let sk1 = SigningKey::from_bytes(&[73u8; 32]);
        let (_manifest, _anchor_id, local_id, _mig_sk) =
            register_anchored_voucher(&mut service, addr, &sk1, &[42u8; 32], pw);
        service
            .prepare_l2_send_intent(&local_id, DEFAULT_LOCK_POW_BASE_BITS, Some(pw))
            .unwrap();
        let intent = service.pending_l2_send_intent(&local_id).unwrap();

        service
            .save_blob(
                crate::state::StorageTier::DeviceState,
                crate::state::STORE_KNOWN_LOCK_HEADS.key,
                b"{corrupt-lock-heads",
                Some(pw),
            )
            .unwrap();

        let state = crate::test_support::create_test_state(service);
        let session = {
            let s = state.lock_service().unwrap();
            state.session_token_for_service(&s).unwrap()
        };
        let err = dispatch_l2_send_intents(
            &state,
            &session,
            &[intent],
            DEFAULT_LOCK_POW_BASE_BITS,
            Some(pw),
        )
        .await
        .expect_err("Corrupt anti-rollback sidecar must fail closed before sending L2 requests");

        server_task.abort();
        assert!(
            err.message.contains("Failed to parse")
                && err
                    .message
                    .contains(crate::state::STORE_KNOWN_LOCK_HEADS.key),
            "unexpected corrupt known_heads error: {:?}",
            err
        );
        assert_eq!(
            hits.load(Ordering::SeqCst),
            0,
            "Zero HTTP requests may be dispatched when known heads fail to load"
        );
    }

    #[tokio::test]
    async fn s06_f9_dispatch_intent_demotes_rejected_200_receipts_to_pending() {
        let dir_guard = TempDirGuard(crate::test_support::temp_test_dir("s06_f9_dispatch"));
        let pw = "pw-s06-f9";
        let (mut service, _) =
            test_utils::setup_service_with_profile(&dir_guard.0, &ACTORS.alice, "Alice", pw);
        service.unlock_session(pw, 600).unwrap();

        let sk1 = SigningKey::from_bytes(&[91u8; 32]);
        let listener1 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr1 = listener1.local_addr().unwrap();

        let (manifest, anchor_id, local_id, _creator_root_sk) =
            register_anchored_voucher(&mut service, addr1, &sk1, &[55u8; 32], pw);
        let retain_q = manifest.retain_until_quarter;

        let sk1_pub = sk1.verifying_key().to_bytes();
        let bad_receipt = human_money_core::humoco_proto::types::LockReceipt {
            kind: human_money_core::humoco_proto::types::LockReceiptKind::FirstWrite,
            lock_pub: sk1_pub,
            bucket: human_money_core::humoco_proto::derive_bucket(&anchor_id, &sk1_pub),
            slot: [1u8; 32],
            child_lock: [2u8; 32],
            entry_hash: [3u8; 32],
            recipient_nonce: [4u8; 32],
            write_seq: 0,
            bucket_head: [0u8; 32],
            retain_until_quarter: retain_q,
            sig: [0u8; 64],
        };
        let s1_hits = Arc::new(AtomicUsize::new(0));
        let s1_body = serde_json::json!({
            "results": [{ "status": "ok", "receipt": bad_receipt }]
        })
        .to_string();
        let s1_task =
            spawn_single_http_response(listener1, Arc::clone(&s1_hits), "200 OK", s1_body);

        service
            .prepare_l2_send_intent(&local_id, DEFAULT_LOCK_POW_BASE_BITS, Some(pw))
            .unwrap();
        let intent = service.pending_l2_send_intent(&local_id).unwrap();

        let state = crate::test_support::create_test_state(service);
        let session = {
            let s = state.lock_service().unwrap();
            state.session_token_for_service(&s).unwrap()
        };
        let obs = dispatch_l2_send_intents(
            &state,
            &session,
            &[intent],
            DEFAULT_LOCK_POW_BASE_BITS,
            Some(pw),
        )
        .await
        .unwrap();

        s1_task.abort();

        assert_eq!(s1_hits.load(Ordering::SeqCst), 1);
        assert_eq!(
            obs[0].status,
            crate::gateway_resolver::IntentDispatchStatus::Pending,
            "S06-F9: rejected/unrecorded 200 OK receipts must NOT report confirmed (got {:?})",
            obs[0]
        );
    }

    fn make_single_server_manifest(s1_sk: &SigningKey) -> AnchorManifest {
        AnchorManifest {
            server: crate::sync_client::signed_server_entry_for_test(
                "https://s1.example/sync.php",
                "https://s1.example/d",
                s1_sk,
                s1_sk.verifying_key().to_bytes(),
            ),
            creator_root_pub: SigningKey::from_bytes(&[41u8; 32])
                .verifying_key()
                .to_bytes(),
            issued_at_ms: 1_760_000_000_000,
            retain_until_quarter: encode_quarter(2035, 4).unwrap(),
        }
    }

    #[test]
    fn test_run_value_outflow_preflight_blocks_restore_offender_and_intent() {
        let dir_guard = TempDirGuard(crate::test_support::temp_test_dir("preflight_gates_part1"));
        let pw = "pw-preflight-gates";
        let state = crate::test_support::create_test_state(crate::test_support::setup_test_app(
            &dir_guard.0,
            "Alice",
            crate::test_support::ALICE_PHRASE,
            pw,
        ));
        let mut s = state.lock_service().unwrap();
        let s1_sk = SigningKey::from_bytes(&[31u8; 32]);
        let dummy_addr: std::net::SocketAddr = ([127, 0, 0, 1], 18080).into();
        let (_manifest, anchor_id, local_id, _mig_sk) =
            register_anchored_voucher(&mut s, dummy_addr, &s1_sk, &[41u8; 32], pw);
        let alice_did = s.with_wallet(|w| w.get_user_id().to_string()).unwrap();

        let bob_did = ACTORS.bob.user_id.as_str();
        run_value_outflow_preflight(
            &state,
            &mut s,
            Some(pw),
            &ValueOutflowPreflight {
                require_restore_reconciled: true,
                check_known_offender_dids: &[bob_did],
                check_blocking_intent_local_ids: &[local_id.as_str()],
                check_anchor_id_quorum_health: Some(anchor_id),
                preverified_anchor_manifest: None,
            },
        )
        .unwrap();

        state
            .mutate_internal_lifecycle(&mut s, Some(pw), |lc| {
                lc.pending_restore_l2_reconciliation = true;
            })
            .unwrap();
        let restore_err = run_value_outflow_preflight(
            &state,
            &mut s,
            Some(pw),
            &ValueOutflowPreflight {
                require_restore_reconciled: true,
                check_known_offender_dids: &[],
                check_blocking_intent_local_ids: &[],
                check_anchor_id_quorum_health: None,
                preverified_anchor_manifest: None,
            },
        )
        .expect_err("Restore lock must block preflight");
        assert!(restore_err.message.contains("Online-Sicherheitsabgleich"));
        state
            .mutate_internal_lifecycle(&mut s, Some(pw), |lc| {
                lc.pending_restore_l2_reconciliation = false;
            })
            .unwrap();

        s.get_unlocked_mut_for_test().0.proof_store.proofs.insert(
            "proof-h5-pre".to_string(),
            ProofStoreEntry {
                proof: ProofOfDoubleSpend {
                    schema_version: 1,
                    proof_id: "proof-h5-pre".to_string(),
                    offender_id: bob_did.to_string(),
                    fork_point_prev_hash: "00".repeat(32),
                    ds_tag: "11".repeat(32),
                    conflicting_transactions: Vec::new(),
                    fingerprints: Vec::new(),
                    relay_evidence: None,
                    deletable_at: "2099-01-01T00:00:00Z".to_string(),
                    reporter_id: alice_did,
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
            },
        );
        let offender_err = run_value_outflow_preflight(
            &state,
            &mut s,
            Some(pw),
            &ValueOutflowPreflight {
                require_restore_reconciled: false,
                check_known_offender_dids: &[bob_did],
                check_blocking_intent_local_ids: &[],
                check_anchor_id_quorum_health: None,
                preverified_anchor_manifest: None,
            },
        )
        .expect_err("KnownOffender counterparty must block preflight");
        assert!(
            offender_err.message.contains(bob_did) && offender_err.message.contains("proof-h5-pre")
        );
        s.get_unlocked_mut_for_test()
            .0
            .proof_store
            .proofs
            .remove("proof-h5-pre");

        s.prepare_l2_send_intent(&local_id, DEFAULT_LOCK_POW_BASE_BITS, Some(pw))
            .unwrap();
        let intent_err = run_value_outflow_preflight(
            &state,
            &mut s,
            Some(pw),
            &ValueOutflowPreflight {
                require_restore_reconciled: false,
                check_known_offender_dids: &[],
                check_blocking_intent_local_ids: &[local_id.as_str()],
                check_anchor_id_quorum_health: None,
                preverified_anchor_manifest: None,
            },
        )
        .expect_err("Blocking L2 intent must block preflight");
        assert_eq!(intent_err.code, "error.validation.intentPendingL2");
    }

    #[test]
    fn test_run_value_outflow_preflight_quorum_health_gates() {
        let dir_guard = TempDirGuard(crate::test_support::temp_test_dir("preflight_quorum_gates"));
        let pw = "pw-preflight-quorum";
        let state = crate::test_support::create_test_state(crate::test_support::setup_test_app(
            &dir_guard.0,
            "Alice",
            crate::test_support::ALICE_PHRASE,
            pw,
        ));
        let mut s = state.lock_service().unwrap();
        let s1_sk = SigningKey::from_bytes(&[31u8; 32]);
        let manifest_n1 = make_single_server_manifest(&s1_sk);
        let anchor_id = manifest_n1.anchor_id().unwrap();
        s.update_l2_anchor_manifest(manifest_n1, Some(pw)).unwrap();

        let missing_err = run_value_outflow_preflight(
            &state,
            &mut s,
            Some(pw),
            &ValueOutflowPreflight {
                require_restore_reconciled: false,
                check_known_offender_dids: &[],
                check_blocking_intent_local_ids: &[],
                check_anchor_id_quorum_health: Some([0xEE; 32]),
                preverified_anchor_manifest: None,
            },
        )
        .expect_err("Missing anchor manifest must fail preflight");
        assert_eq!(missing_err.code, "error.l2.anchorManifestMissing");

        // Non-banned server passes health preflight.
        run_value_outflow_preflight(
            &state,
            &mut s,
            Some(pw),
            &ValueOutflowPreflight {
                require_restore_reconciled: false,
                check_known_offender_dids: &[],
                check_blocking_intent_local_ids: &[],
                check_anchor_id_quorum_health: Some(anchor_id),
                preverified_anchor_manifest: None,
            },
        )
        .expect("Healthy pinned server must pass preflight");

        // Revoked pinned server must fail with anchorQuorumUnhealthy.
        let mut offenders = humoco_wot::ServerOffenderList::new();
        offenders
            .revoked_lock_pubs
            .insert(s1_sk.verifying_key().to_bytes());
        crate::l2_lifecycle::save_server_offender_list(&mut s, &offenders, Some(pw)).unwrap();
        state.write_cache_slot_for_service(&s, |c| &mut c.server_offenders, Some(offenders));

        let unhealthy_err = run_value_outflow_preflight(
            &state,
            &mut s,
            Some(pw),
            &ValueOutflowPreflight {
                require_restore_reconciled: false,
                check_known_offender_dids: &[],
                check_blocking_intent_local_ids: &[],
                check_anchor_id_quorum_health: Some(anchor_id),
                preverified_anchor_manifest: None,
            },
        )
        .expect_err("Revoked pinned server must return anchorQuorumUnhealthy");
        assert_eq!(unhealthy_err.code, "error.l2.anchorQuorumUnhealthy");
    }

    #[test]
    fn b2_own_conflict_does_not_block_sender_outflow_while_recipient_offender_remains_blocked() {
        let dir_guard = TempDirGuard(crate::test_support::temp_test_dir(
            "b2_own_conflict_preflight",
        ));
        let pw = "pw-b2-self";
        let (svc, _) =
            test_utils::setup_service_with_profile(&dir_guard.0, &ACTORS.alice, "Alice", pw);
        let state = crate::test_support::create_test_state(svc);
        let alice_id = state
            .service
            .lock()
            .unwrap()
            .with_wallet(|w| w.get_user_id().to_string())
            .unwrap();
        let bob_did = ACTORS.bob.user_id.clone();

        {
            let mut s = state.service.lock().unwrap();
            let (wallet, _) = s.get_unlocked_mut_for_test();
            wallet.proof_store.proofs.insert(
                "proof-own".to_string(),
                human_money_core::models::conflict::ProofStoreEntry {
                    proof: human_money_core::models::conflict::ProofOfDoubleSpend {
                        schema_version: 1,
                        proof_id: "proof-own".to_string(),
                        offender_id: alice_id.clone(),
                        fork_point_prev_hash: "00".repeat(32),
                        ds_tag: "11".repeat(32),
                        conflicting_transactions: Vec::new(),
                        fingerprints: Vec::new(),
                        relay_evidence: None,
                        deletable_at: "2099-01-01T00:00:00Z".to_string(),
                        reporter_id: bob_did.clone(),
                        report_timestamp: "2026-01-01T00:00:00Z".to_string(),
                        reporter_signature: "sig".to_string(),
                        affected_voucher_name: None,
                        voucher_standard_uuid: None,
                        resolutions: None,
                        non_redeemable_test_voucher: false,
                    },
                    local_override: false,
                    local_note: None,
                    conflict_role: human_money_core::models::conflict::ConflictRole::default(),
                    origin: Default::default(),
                },
            );
            // Positive baseline: assert_not_known_offender DOES fail on Alice's DID if called.
            assert!(matches!(
                wallet.assert_not_known_offender(&alice_id),
                Err(human_money_core::Error::KnownOffenderTransactionBlocked { .. })
            ));
        }

        // Alice sending reparation payment to Bob must pass preflight despite her own unresolved conflict.
        let mut s = state.service.lock().unwrap();
        run_value_outflow_preflight(
            &state,
            &mut s,
            Some(pw),
            &ValueOutflowPreflight {
                require_restore_reconciled: false,
                check_known_offender_dids: &[&bob_did],
                check_blocking_intent_local_ids: &[],
                check_anchor_id_quorum_health: None,
                preverified_anchor_manifest: None,
            },
        )
        .expect("own conflict must not block reparation transfers");

        // Sending TO a known offender remains strictly blocked.
        let err_to_offender = run_value_outflow_preflight(
            &state,
            &mut s,
            Some(pw),
            &ValueOutflowPreflight {
                require_restore_reconciled: false,
                check_known_offender_dids: &[&alice_id],
                check_blocking_intent_local_ids: &[],
                check_anchor_id_quorum_health: None,
                preverified_anchor_manifest: None,
            },
        )
        .unwrap_err();
        assert!(
            err_to_offender.message.contains(&alice_id)
                && err_to_offender.message.contains("proof-own"),
            "expected KnownOffender error mentioning Alice and proof-own, got: {:?}",
            err_to_offender
        );
    }

    #[test]
    fn plan04_hop0_catchup_finds_voucher_via_target_child_fallback_on_non_split() {
        let dir_guard = TempDirGuard(crate::test_support::temp_test_dir(
            "preflight_catchup_fallback",
        ));
        let bob_guard = TempDirGuard(crate::test_support::temp_test_dir(
            "preflight_catchup_fallback_bob",
        ));
        let pw = "pw-catchup-fallback";
        let (mut alice, _) =
            test_utils::setup_service_with_profile(&dir_guard.0, &ACTORS.alice, "Alice", pw);
        let (bob, _) = test_utils::setup_service_with_profile(&bob_guard.0, &ACTORS.bob, "Bob", pw);
        alice.unlock_session(pw, 600).unwrap();

        let s1_sk = SigningKey::from_bytes(&[71u8; 32]);
        let mut manifest = make_single_server_manifest(&s1_sk);
        let retain_q = human_money_core::humoco_proto::encode_quarter(2035, 4).unwrap();
        manifest.retain_until_quarter = retain_q;
        let anchor_nonce = [9u8; 32];
        let creator_mig_sk = alice
            .with_wallet_and_identity(|_, id| {
                human_money_core::services::l2_gateway::derive_anchor_root_signing_key(
                    id,
                    &anchor_nonce,
                )
            })
            .unwrap()
            .unwrap();
        manifest.creator_root_pub = creator_mig_sk.verifying_key().to_bytes();
        let aid = manifest.anchor_id().unwrap();
        let tickets: Vec<human_money_core::humoco_proto::GenesisTicket> = {
            let mut t = human_money_core::humoco_proto::GenesisTicket {
                anchor_id: aid,
                retain_until_quarter: retain_q,
                issued_at: 1_760_000_000,
                lock_pub: s1_sk.verifying_key().to_bytes(),
                bound_root_slot: None,
                sig: [0u8; 64],
            };
            t.sig = s1_sk.sign(&t.digest()).to_bytes();
            vec![t]
        };
        alice
            .register_l2_anchor_template_with_nonce(
                manifest.clone(),
                tickets,
                Some(&anchor_nonce),
                Some(pw),
            )
            .unwrap();

        let toml = human_money_core::test_utils::REGULAR_TEST_STANDARD_TOML.clone();
        let mut stds = HashMap::new();
        stds.insert(
            human_money_core::test_utils::REGULAR_TEST_STANDARD
                .0
                .immutable
                .identity
                .uuid
                .clone(),
            toml.clone(),
        );
        let alice_id = alice.with_wallet(|w| w.get_user_id().to_string()).unwrap();
        let bob_id = bob.with_wallet(|w| w.get_user_id().to_string()).unwrap();
        let v = alice
            .create_new_voucher(
                &toml,
                human_money_core::models::voucher::NewVoucherData {
                    creator_profile: human_money_core::models::profile::PublicProfile {
                        id: Some(alice_id),
                        ..Default::default()
                    },
                    nominal_value: human_money_core::models::voucher::ValueDefinition {
                        amount: "50".into(),
                        ..Default::default()
                    },
                    validity_duration: Some("P2Y".into()),
                    layer2_anchor: Some(aid),
                    ..Default::default()
                },
                Some(pw),
            )
            .unwrap();
        let init = &v.transactions[0];
        let ds_tag =
            human_money_core::services::l2_gateway::derive_challenge_tag_bytes(init).unwrap();
        let root_slot = human_money_core::humoco_proto::derive_slot(&aid, &ds_tag);
        let gen_pub = human_money_core::crypto::decode_bs58_fixed::<32>(
            init.sender_ephemeral_pub.as_deref().unwrap(),
            "gen_pub",
        )
        .unwrap();
        let root_mig_sig = human_money_core::services::l2_gateway::sign_root_mig_auth(
            &creator_mig_sk,
            &aid,
            &root_slot,
            &gen_pub,
        );
        alice
            .register_l2_root_mig_sig(&init.t_id, root_mig_sig, Some(pw))
            .unwrap();
        let orig_lid = alice
            .with_wallet(|w| {
                w.voucher_store
                    .vouchers
                    .iter()
                    .find(|(_, inst)| inst.voucher.voucher_id == v.voucher_id)
                    .map(|(k, _)| k.clone())
                    .unwrap()
            })
            .unwrap();
        alice
            .create_transfer_bundle_with_l2_intents(
                human_money_core::wallet::types::MultiTransferRequest {
                    recipient_id: bob_id,
                    sources: vec![human_money_core::wallet::types::SourceTransfer {
                        local_instance_id: orig_lid.clone(),
                        amount_to_send: "20".into(),
                    }],
                    notes: None,
                    sender_profile_name: None,
                    use_privacy_mode: Some(false),
                    wot_sync_json: None,
                    contact_card_json: None,
                    allow_known_offender_recipient: false,
                },
                &stds,
                None,
                Some(pw),
                0,
            )
            .unwrap();

        let mut intent = alice.pending_l2_send_intent(&orig_lid).unwrap();
        // Force stored voucher lookup IDs to miss, proving hop-0 catchup depends purely on `intent.entries`
        // and re-mines `pow_nonce` in-place when `pow_base_bits` increases.
        intent.created_change_local_id = Some("non-existent-change-id".into());
        intent.local_instance_id = "non-existent-orig-id".into();
        let (entries, _) = build_hop0_catchup_for_intent(&intent, 8, None)
            .expect("hop-0 intent catchup must succeed purely from intent.entries");
        assert!(entries.len() >= 2);
        for hex_entry in &entries {
            let wire = hex::decode(hex_entry).unwrap();
            let entry = human_money_core::humoco_proto::LockEntry::from_wire_bytes(&wire).unwrap();
            let req_bits =
                human_money_core::humoco_proto::crypto::required_lock_pow_bits(8, entry.depth);
            assert!(
                human_money_core::humoco_proto::crypto::verify_lock_pow(
                    &entry.slot,
                    &entry.child_lock,
                    entry.depth,
                    entry.pow_nonce,
                    req_bits,
                ),
                "re-mined catchup entry at depth {} must satisfy >= {req_bits} bits PoW",
                entry.depth
            );
        }
        // Negative boundary: catchup starting at depth > 0 must return None.
        let mut non_hop0 = intent.clone();
        non_hop0.entries[0].depth = 1;
        assert!(
            build_hop0_catchup_for_intent(&non_hop0, 0, None).is_none(),
            "depth > 0 intent entries must not produce a hop-0 catchup batch"
        );

        // Positive + Negative receipt filtering: verified hop-0 receipt from profile_receipts MUST be preserved,
        // while a forged-signature receipt MUST be dropped.
        let e0 = &intent.entries[0];
        let e0_hash = e0.entry_hash().unwrap();
        let make_receipt = |sk: &SigningKey, sig_override: Option<[u8; 64]>| {
            let lp = sk.verifying_key().to_bytes();
            let mut r = human_money_core::humoco_proto::types::LockReceipt {
                kind: human_money_core::humoco_proto::types::LockReceiptKind::FirstWrite,
                lock_pub: lp,
                bucket: human_money_core::humoco_proto::derive_bucket(&aid, &lp),
                slot: e0.slot,
                child_lock: e0.child_lock,
                entry_hash: e0_hash,
                retain_until_quarter: retain_q,
                write_seq: 1,
                bucket_head: [7u8; 32],
                recipient_nonce: [8u8; 32],
                sig: [0u8; 64],
            };
            r.sig = sig_override.unwrap_or_else(|| sk.sign(&r.digest()).to_bytes());
            r
        };
        let valid_receipt = make_receipt(&s1_sk, None);
        let mut forged_receipt = valid_receipt.clone();
        forged_receipt.child_lock = [0x99; 32];
        let mut profile_receipts = std::collections::BTreeMap::new();
        profile_receipts.insert(
            init.t_id.clone(),
            vec![forged_receipt, valid_receipt.clone()],
        );
        let (_, returned_receipts) =
            build_hop0_catchup_for_intent(&intent, 8, Some(&profile_receipts))
                .expect("hop-0 catchup with profile receipts must succeed");
        assert_eq!(
            returned_receipts,
            vec![valid_receipt],
            "hop-0 catchup must preserve verified profile receipt and filter forged receipt"
        );
    }
}
