use super::*;
use std::collections::BTreeMap;

use human_money_core::humoco_proto::{
    decode_hex_fixed,
    types::{EquivocationProof, LockPubKey, LockReceiptKind},
    AnchorManifest,
};
use humoco_wot::{
    HmnnOffenderRecord, ServerOffenderList, ServerOffenderRecord, WotEquivocationProof,
    WotHmnnEquivocationProof, WotLockDelegation, WotLockReceipt, WotLockReceiptKind,
};

use crate::models::FrontendError;
use crate::state::AppState;
use crate::sync_client::{self, FrontendLockServerProbeResult};

pub fn load_server_offender_list(
    service: &mut human_money_core::app_service::AppService,
    password: Option<&str>,
) -> Result<ServerOffenderList, FrontendError> {
    crate::state::load_store_opt(service, crate::state::STORE_SERVER_OFFENDERS, password)
        .map(|opt| opt.unwrap_or_else(ServerOffenderList::new))
        .map_err(FrontendError::from)
}

pub fn save_server_offender_list(
    service: &mut human_money_core::app_service::AppService,
    list: &ServerOffenderList,
    password: Option<&str>,
) -> Result<(), FrontendError> {
    crate::state::save_store(
        service,
        crate::state::STORE_SERVER_OFFENDERS,
        list,
        password,
    )
    .map_err(FrontendError::from)
}

fn to_wot_receipt(r: &human_money_core::humoco_proto::types::LockReceipt) -> WotLockReceipt {
    WotLockReceipt {
        kind: match r.kind {
            LockReceiptKind::FirstWrite => WotLockReceiptKind::FirstWrite,
            LockReceiptKind::ConflictSeen => WotLockReceiptKind::ConflictSeen,
        },
        lock_pub: r.lock_pub,
        bucket: r.bucket,
        slot: r.slot,
        child_lock: r.child_lock,
        entry_hash: r.entry_hash,
        retain_until_quarter: r.retain_until_quarter,
        write_seq: r.write_seq,
        bucket_head: r.bucket_head,
        recipient_nonce: r.recipient_nonce,
        sig: r.sig,
    }
}

pub fn is_server_key_revoked(
    offenders: &ServerOffenderList,
    lock_pub: &LockPubKey,
    admin_pub: Option<&[u8; 32]>,
) -> bool {
    offenders.is_lock_pub_revoked(lock_pub)
        || admin_pub.is_some_and(|a| offenders.is_admin_pub_revoked(a))
}

/// Collects one cryptographic `EquivocationProof` for every distinct equivocating server in
/// `receipts`, delegating to `l2_gateway::collect_equivocation_proofs` (#2).
pub fn collect_all_equivocation_proofs(
    receipts: &[human_money_core::humoco_proto::types::LockReceipt],
) -> Vec<EquivocationProof> {
    human_money_core::services::l2_gateway::collect_equivocation_proofs(receipts)
}

#[cfg(test)]
pub(crate) fn apply_equivocation_proof_to_list(
    list: &mut ServerOffenderList,
    proof: &EquivocationProof,
    now_secs: u64,
) {
    let wot_proof = WotEquivocationProof {
        receipt_a: to_wot_receipt(&proof.receipt_a),
        receipt_b: to_wot_receipt(&proof.receipt_b),
    };
    let record = ServerOffenderRecord {
        proof: wot_proof,
        delegation: None,
        recorded_at: now_secs.max(1),
    };
    list.insert_verified(record, now_secs.max(1))
        .expect("valid EquivocationProof must insert into ServerOffenderList");
}

fn record_equivocation_proof_inner(
    service: &mut human_money_core::app_service::AppService,
    delegation_opt: Option<WotLockDelegation>,
    proof: &EquivocationProof,
    now_secs: u64,
    password: Option<&str>,
) -> Result<(bool, ServerOffenderList), FrontendError> {
    let now = now_secs.max(1);
    let offending_lock = proof
        .verify()
        .map_err(|e| lifecycle_err(format!("Invalid equivocation proof: {}", e)))?;
    let wot_proof = WotEquivocationProof {
        receipt_a: to_wot_receipt(&proof.receipt_a),
        receipt_b: to_wot_receipt(&proof.receipt_b),
    };
    wot_proof
        .receipt_a
        .verify_signature()
        .map_err(|e| lifecycle_err(format!("Invalid equivocation receipt A: {}", e)))?;
    wot_proof
        .receipt_b
        .verify_signature()
        .map_err(|e| lifecycle_err(format!("Invalid equivocation receipt B: {}", e)))?;
    if let Some(ref del) = delegation_opt {
        if del.lock_pub != offending_lock {
            return Err(lifecycle_err(format!(
                "Invalid lock delegation: lock_pub {} does not match equivocation lock_pub {}",
                hex::encode(del.lock_pub),
                hex::encode(offending_lock)
            )));
        }
        del.verify()
            .map_err(|e| lifecycle_err(format!("Invalid lock delegation: {}", e)))?;
    }

    service
        .revoke_l2_finality_for_equivocation(
            proof,
            delegation_opt.as_ref().map(|d| d.admin_pub),
            password,
        )
        .map_err(FrontendError::from)?;

    let mut list = load_server_offender_list(service, password)?;
    let lock_already = list.is_lock_pub_revoked(&offending_lock);
    let admin_already = delegation_opt
        .as_ref()
        .is_none_or(|del| list.is_admin_pub_revoked(&del.admin_pub));
    if lock_already && admin_already {
        return Ok((false, list));
    }

    let record = ServerOffenderRecord {
        proof: wot_proof,
        delegation: delegation_opt,
        recorded_at: now,
    };
    list.insert_verified(record, now)
        .map_err(|e| lifecycle_err(format!("Invalid equivocation proof: {}", e)))?;
    save_server_offender_list(service, &list, password)?;
    Ok((true, list))
}

pub fn record_equivocation_proof(
    service: &mut human_money_core::app_service::AppService,
    delegation_opt: Option<WotLockDelegation>,
    proof: &EquivocationProof,
    now_secs: u64,
    password: Option<&str>,
) -> Result<bool, FrontendError> {
    record_equivocation_proof_inner(service, delegation_opt, proof, now_secs, password)
        .map(|(newly, _)| newly)
}

pub(crate) fn sync_delegation_to_wot(
    del: &sync_client::SyncLockDelegationDto,
) -> Option<WotLockDelegation> {
    let admin_pub = decode_hex_fixed::<32>(del.admin_pub.trim()).ok()?;
    let lock_pub = decode_hex_fixed::<32>(del.lock_pub.trim()).ok()?;
    let sig = decode_hex_fixed::<64>(del.sig.trim()).ok()?;
    Some(WotLockDelegation {
        admin_pub,
        lock_pub,
        write_url: del.write_url.trim().to_string(),
        read_url: del.read_url.trim().to_string(),
        issued_at: del.issued_at,
        sig,
    })
}

/// Persists a verified `EquivocationProof`, attaching the verified `WotLockDelegation` from
/// `probe_cache` or matching `manifests` when available (enabling ADR-10 `revoked_admin_pubs`
/// operator bans even when `probe_cache` is cold), revokes affected L2 finality, and updates
/// `state`'s `server_offenders` cache slot atomically while `service` is held.
pub fn record_equivocation_and_refresh_cache(
    state: &AppState,
    service: &mut human_money_core::app_service::AppService,
    probe_cache: &BTreeMap<String, FrontendLockServerProbeResult>,
    manifests: &[&AnchorManifest],
    proof: &EquivocationProof,
    now_secs: u64,
    password: Option<&str>,
) -> Result<bool, FrontendError> {
    let lock_hex = hex::encode(proof.receipt_a.lock_pub);
    let wot_delegation = probe_cache
        .get(&lock_hex)
        .filter(|probe| probe.delegation_valid)
        .and_then(|probe| probe.delegation.as_ref())
        .filter(|del| sync_client::verify_lock_delegation(&lock_hex, del, None))
        .and_then(sync_delegation_to_wot)
        .or_else(|| {
            manifests
                .iter()
                .map(|m| &m.server)
                .find(|s| s.lock_pub == proof.receipt_a.lock_pub)
                .and_then(crate::services::common::VerifiedLockDelegation::from_server_entry)
                .map(|v| v.to_wot())
        });
    let (newly_recorded, updated_list) =
        record_equivocation_proof_inner(service, wot_delegation, proof, now_secs, password)?;
    state.write_cache_slot_for_service(service, |c| &mut c.server_offenders, Some(updated_list));
    Ok(newly_recorded)
}

/// Knot B shared post-processing helper: combines pre-detected `EquivocationProof`s with any
/// additional proofs discovered across `receipts`, records every proof into `ServerOffenderList` +
/// state cache, and returns `(all_proofs, offending_lock_pubs, latest_offenders)`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn collect_and_record_equivocations(
    state: &AppState,
    service: &mut human_money_core::app_service::AppService,
    probe_cache: &BTreeMap<String, FrontendLockServerProbeResult>,
    manifests: &[&AnchorManifest],
    pre_detected: &[EquivocationProof],
    receipts: &[human_money_core::humoco_proto::LockReceipt],
    now_secs: u64,
    password: Option<&str>,
) -> Result<
    (
        Vec<EquivocationProof>,
        std::collections::HashSet<human_money_core::humoco_proto::types::LockPubKey>,
        ServerOffenderList,
    ),
    FrontendError,
> {
    let mut all_proofs = pre_detected.to_vec();
    for proof in collect_all_equivocation_proofs(receipts) {
        if !all_proofs
            .iter()
            .any(|p| p.receipt_a.lock_pub == proof.receipt_a.lock_pub)
        {
            all_proofs.push(proof);
        }
    }
    let mut offending_locks: std::collections::HashSet<
        human_money_core::humoco_proto::types::LockPubKey,
    > = all_proofs.iter().map(|p| p.receipt_a.lock_pub).collect();
    if !all_proofs.is_empty() {
        for eq in &all_proofs {
            if let Err(err) = record_equivocation_and_refresh_cache(
                state,
                service,
                probe_cache,
                manifests,
                eq,
                now_secs.max(1),
                password,
            ) {
                log::warn!(
                    "Failed to record server equivocation proof: {}",
                    err.message
                );
            }
        }
    }
    let offenders = state.get_or_load_server_offender_list(service, password)?;
    for s in &offenders.revoked_lock_pubs {
        offending_locks.insert(*s);
    }
    Ok((all_proofs, offending_locks, offenders))
}

/// Builds a lock_pub -> admin_pub map for `manifest` so operator-level (`revoked_admin_pubs`)
/// bans apply to all committee servers.
pub(crate) fn manifest_admin_by_lock(
    manifest: &human_money_core::humoco_proto::manifest::AnchorManifest,
) -> std::collections::HashMap<human_money_core::humoco_proto::types::LockPubKey, [u8; 32]> {
    std::iter::once((manifest.server.lock_pub, manifest.server.admin_pub)).collect()
}

/// Knot B shared helper: removes any lock keys revoked via `offenders` (including `admin_pub` bans)
/// or present in `extra_revoked` from `base_trusted` and `pinned_creator` for `manifest`.
pub(crate) fn strip_revoked_for_manifest(
    offenders: &ServerOffenderList,
    extra_revoked: &std::collections::HashSet<human_money_core::humoco_proto::types::LockPubKey>,
    manifest: &human_money_core::humoco_proto::manifest::AnchorManifest,
    base_trusted: &mut Vec<human_money_core::humoco_proto::types::LockPubKey>,
    pinned_creator: &mut Vec<human_money_core::humoco_proto::types::LockPubKey>,
) {
    let admin_by_lock = manifest_admin_by_lock(manifest);
    let keep_key = |pk: &human_money_core::humoco_proto::types::LockPubKey| {
        !extra_revoked.contains(pk) && !is_server_key_revoked(offenders, pk, admin_by_lock.get(pk))
    };
    base_trusted.retain(keep_key);
    pinned_creator.retain(keep_key);
}

/// Attaches up to `max_count.min(MAX_SYNC_SERVER_OFFENDERS)` verified `ServerOffenderRecord`
/// entries to an outgoing `WotSyncPackage`, deduplicating by `lock_pub` and preferring entries
/// that carry a linked `WotLockDelegation` (so peers also learn revoked `admin_pub`s).
pub(crate) fn attach_server_equivocations_to_pkg(
    pkg: &mut humoco_wot::WotSyncPackage,
    offenders: &ServerOffenderList,
    max_count: usize,
) {
    let cap = max_count.min(humoco_wot::MAX_SYNC_SERVER_OFFENDERS);
    if cap == 0 || offenders.records.is_empty() {
        return;
    }
    let mut by_lock: BTreeMap<[u8; 32], &ServerOffenderRecord> = BTreeMap::new();
    for rec in &offenders.records {
        let lock_pub = rec.proof.receipt_a.lock_pub;
        by_lock
            .entry(lock_pub)
            .and_modify(|cur| {
                if cur.delegation.is_none() && rec.delegation.is_some() {
                    *cur = rec;
                }
            })
            .or_insert(rec);
    }
    let mut existing: std::collections::BTreeSet<[u8; 32]> = pkg
        .server_equivocations
        .iter()
        .map(|r| r.proof.receipt_a.lock_pub)
        .collect();
    for (lock_pub, rec) in by_lock {
        if pkg.server_equivocations.len() >= cap {
            break;
        }
        if existing.insert(lock_pub) {
            pkg.server_equivocations.push(rec.clone());
        }
    }
    if cap > 0 && !offenders.hmnn_records.is_empty() {
        let mut hmnn_existing: std::collections::BTreeSet<[u8; 32]> = pkg
            .hmnn_server_equivocations
            .iter()
            .map(|r| r.proof.lock_pub)
            .collect();
        for rec in &offenders.hmnn_records {
            if pkg.hmnn_server_equivocations.len() >= cap {
                break;
            }
            if hmnn_existing.insert(rec.proof.lock_pub) {
                pkg.hmnn_server_equivocations.push(rec.clone());
            }
        }
    }
}

/// Records one verified HMNN v2+ notary equivocation proof into `ServerOffenderList` + `AppState` cache.
pub fn record_hmnn_equivocation_proof_impl(
    state: &AppState,
    service: &mut human_money_core::app_service::AppService,
    proof: WotHmnnEquivocationProof,
    now_secs: u64,
    password: Option<&str>,
) -> Result<bool, FrontendError> {
    let mut offenders = state.get_or_load_server_offender_list(service, password)?;
    let lock_pub = proof.lock_pub;
    let already_revoked = offenders.is_lock_pub_revoked(&lock_pub);
    let rec = HmnnOffenderRecord {
        proof,
        recorded_at: now_secs,
    };
    offenders
        .insert_verified_hmnn(rec, now_secs)
        .map_err(|e| FrontendError::from(e.to_string()))?;
    if !already_revoked {
        save_server_offender_list(service, &offenders, password)?;
        state.write_cache_slot_for_service(service, |c| &mut c.server_offenders, Some(offenders));
    }
    Ok(!already_revoked)
}

/// Verifies and merges peer-propagated `HmnnOffenderRecord` entries into the profile's
/// `ServerOffenderList` + `AppState` cache, persisting only when new revocations land.
pub(crate) fn merge_pkg_hmnn_equivocations_for_service(
    state: &AppState,
    service: &mut human_money_core::app_service::AppService,
    incoming: &[HmnnOffenderRecord],
    now_secs: u64,
    password: Option<&str>,
) -> Result<usize, FrontendError> {
    if incoming.is_empty() {
        return Ok(0);
    }
    let mut offenders = state.get_or_load_server_offender_list(service, password)?;
    let added = offenders.merge_verified_hmnn_records(incoming, now_secs);
    if added > 0 {
        save_server_offender_list(service, &offenders, password)?;
        state.write_cache_slot_for_service(service, |c| &mut c.server_offenders, Some(offenders));
    }
    Ok(added)
}

/// Verifies and merges peer-propagated `ServerOffenderRecord` entries into the profile's
/// `ServerOffenderList` + `AppState` cache, persisting only when new revocations land.
pub(crate) fn merge_pkg_server_equivocations_for_service(
    state: &AppState,
    service: &mut human_money_core::app_service::AppService,
    incoming: &[ServerOffenderRecord],
    now_secs: u64,
    password: Option<&str>,
) -> Result<usize, FrontendError> {
    if incoming.is_empty() {
        return Ok(0);
    }
    let mut offenders = state.get_or_load_server_offender_list(service, password)?;
    let added = offenders.merge_verified_records(incoming, now_secs);
    if added > 0 {
        save_server_offender_list(service, &offenders, password)?;
        state.write_cache_slot_for_service(service, |c| &mut c.server_offenders, Some(offenders));
    }
    Ok(added)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::fs_helpers::TempDirGuard;
    use ed25519_dalek::{Signer, SigningKey};

    fn make_offender_rec(seed: u8, now: u64) -> ServerOffenderRecord {
        let lock_sk = SigningKey::from_bytes(&[seed; 32]);
        let admin_sk = SigningKey::from_bytes(&[seed.wrapping_add(50); 32]);
        let lock_pub = lock_sk.verifying_key().to_bytes();
        let admin_pub = admin_sk.verifying_key().to_bytes();
        let make_r = |child: [u8; 32]| {
            let mut r = WotLockReceipt {
                kind: WotLockReceiptKind::FirstWrite,
                lock_pub,
                bucket: [0x11; 32],
                slot: [seed; 32],
                child_lock: child,
                entry_hash: [0x33; 32],
                retain_until_quarter: 8140,
                write_seq: 1,
                bucket_head: [0x44; 32],
                recipient_nonce: [0x55; 32],
                sig: [0u8; 64],
            };
            r.sig = lock_sk.sign(&r.digest()).to_bytes();
            r
        };
        let mut del = WotLockDelegation {
            admin_pub,
            lock_pub,
            write_url: format!("https://sync{seed}.example/sync.php"),
            read_url: format!("https://sync{seed}.example/d"),
            issued_at: now - 10,
            sig: [0u8; 64],
        };
        del.sig = admin_sk.sign(del.canonical_message().as_bytes()).to_bytes();
        ServerOffenderRecord {
            proof: WotEquivocationProof {
                receipt_a: make_r([0xAA; 32]),
                receipt_b: make_r([0xBB; 32]),
            },
            delegation: Some(del),
            recorded_at: now,
        }
    }

    #[test]
    fn b3_app_wot_pkg_server_equivocations_merge_persists_valid_and_ignores_forged() {
        let dir = TempDirGuard(crate::test_support::temp_test_dir("b3_app_offenders"));
        let pw = "pw-b3";
        let svc = crate::test_support::setup_test_app(
            &dir.0,
            "Alice",
            crate::test_support::ALICE_PHRASE,
            pw,
        );
        let state = crate::test_support::create_test_state(svc);
        let now = 1_795_000_000u64;

        let rec_valid = make_offender_rec(81, now);
        let lock_valid = rec_valid.proof.receipt_a.lock_pub;
        let admin_valid = rec_valid.delegation.as_ref().unwrap().admin_pub;
        let mut rec_forged = make_offender_rec(82, now);
        let lock_forged = rec_forged.proof.receipt_a.lock_pub;
        rec_forged.proof.receipt_a.sig[0] ^= 0xFF;

        let mut source_list = ServerOffenderList::new();
        source_list.records.push(rec_valid);
        source_list.revoked_lock_pubs.insert(lock_valid);
        source_list.records.push(make_offender_rec(81, now)); // duplicate shouldn't add twice

        let mut pkg = humoco_wot::WotSyncPackage {
            format_version: 1,
            lists: Vec::new(),
            server_equivocations: Vec::new(),
            hmnn_server_equivocations: Vec::new(),
        };
        attach_server_equivocations_to_pkg(&mut pkg, &source_list, 4);
        assert_eq!(pkg.server_equivocations.len(), 1);
        pkg.server_equivocations.push(rec_forged);

        let added = {
            let mut s = state.service.lock().unwrap();
            merge_pkg_server_equivocations_for_service(
                &state,
                &mut s,
                &pkg.server_equivocations,
                now + 5,
                Some(pw),
            )
            .unwrap()
        };
        assert_eq!(added, 1);

        let mut s = state.service.lock().unwrap();
        let persisted = load_server_offender_list(&mut s, Some(pw)).unwrap();
        assert!(persisted.is_lock_pub_revoked(&lock_valid));
        assert!(persisted.is_admin_pub_revoked(&admin_valid));
        assert!(!persisted.is_lock_pub_revoked(&lock_forged));
    }

    #[test]
    fn wp42_hmnn_equivocation_persists_valid_and_rejects_forged() {
        let dir = TempDirGuard(crate::test_support::temp_test_dir("wp42_hmnn_offenders"));
        let pw = "pw-wp42";
        let svc = crate::test_support::setup_test_app(
            &dir.0,
            "Alice",
            crate::test_support::ALICE_PHRASE,
            pw,
        );
        let state = crate::test_support::create_test_state(svc);
        let now = 1_796_000_000u64;

        let notary_sk = SigningKey::from_bytes(&[91; 32]);
        let lock_pub = notary_sk.verifying_key().to_bytes();
        let net_id = [0xAA; 32];
        let slot = [0xBB; 32];
        let mut valid_proof = WotHmnnEquivocationProof {
            network_id: net_id,
            epoch_id: 0,
            slot,
            lock_pub,
            entry_hash_a: [0x11; 32],
            sig_a: [0u8; 64],
            entry_hash_b: [0x22; 32],
            sig_b: [0u8; 64],
            operator_idx: 0,
        };
        let msg_a = valid_proof.digest_for_hash(&[0x11; 32]);
        let msg_b = valid_proof.digest_for_hash(&[0x22; 32]);
        valid_proof.sig_a = notary_sk.sign(&msg_a).to_bytes();
        valid_proof.sig_b = notary_sk.sign(&msg_b).to_bytes();
        let mut forged_proof = valid_proof.clone();
        forged_proof.sig_b[0] ^= 0xFF;

        let mut s = state.service.lock().unwrap();
        assert!(record_hmnn_equivocation_proof_impl(
            &state,
            &mut s,
            valid_proof.clone(),
            now,
            Some(pw)
        )
        .unwrap());
        assert!(!record_hmnn_equivocation_proof_impl(
            &state,
            &mut s,
            valid_proof,
            now + 1,
            Some(pw)
        )
        .unwrap());
        let forged_err =
            record_hmnn_equivocation_proof_impl(&state, &mut s, forged_proof, now + 2, Some(pw))
                .unwrap_err();
        assert!(
            forged_err.message.to_ascii_lowercase().contains("sig"),
            "unexpected forged error: {forged_err:?}"
        );

        let persisted = load_server_offender_list(&mut s, Some(pw)).unwrap();
        assert!(persisted.is_lock_pub_revoked(&lock_pub));
    }
}
