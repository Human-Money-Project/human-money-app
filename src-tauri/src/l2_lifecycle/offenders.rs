use super::*;
use std::collections::BTreeMap;

use human_money_core::humoco_proto::{
    decode_hex_fixed,
    types::{EquivocationProof, LockPubKey, LockReceiptKind},
};
use humoco_wot::{
    resolve_successor_chain, KeySuccessorAttestation, ServerOffenderList, ServerOffenderRecord,
    WotEquivocationProof, WotLockDelegation, WotLockReceipt, WotLockReceiptKind,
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
        manifest_revision: r.manifest_revision,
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
/// `receipts`, avoiding the single-server short-circuit of `detect_equivocation`.
pub fn collect_all_equivocation_proofs(
    receipts: &[human_money_core::humoco_proto::types::LockReceipt],
) -> Vec<EquivocationProof> {
    human_money_core::services::l2_gateway::detect_all_equivocations(receipts)
        .into_iter()
        .filter_map(|pk| {
            let per_server: Vec<_> = receipts
                .iter()
                .filter(|r| r.lock_pub == pk)
                .cloned()
                .collect();
            human_money_core::services::l2_gateway::detect_equivocation(&per_server)
        })
        .collect()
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
/// `probe_cache` when available (enabling ADR-10 `revoked_admin_pubs` operator bans), and updates
/// `state`'s `server_offenders` cache slot atomically while `service` is held.
pub fn record_equivocation_and_refresh_cache(
    state: &AppState,
    service: &mut human_money_core::app_service::AppService,
    probe_cache: &BTreeMap<String, FrontendLockServerProbeResult>,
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
        .and_then(sync_delegation_to_wot);
    let (newly_recorded, updated_list) =
        record_equivocation_proof_inner(service, wot_delegation, proof, now_secs, password)?;
    state.write_cache_slot_for_service(service, |c| &mut c.server_offenders, Some(updated_list));
    Ok(newly_recorded)
}

/// Knot B shared post-processing helper: combines pre-detected `EquivocationProof`s with any
/// additional proofs discovered across `receipts`, records every proof into `ServerOffenderList` +
/// state cache, and returns `(all_proofs, offending_lock_pubs, latest_offenders)`.
pub(crate) fn collect_and_record_equivocations(
    state: &AppState,
    service: &mut human_money_core::app_service::AppService,
    probe_cache: &BTreeMap<String, FrontendLockServerProbeResult>,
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

/// Builds a lock_pub -> admin_pub map across all active and historical revisions of `manifest`
/// so operator-level (`revoked_admin_pubs`) bans apply to historical `commit_sigs` signers too.
pub(crate) fn manifest_admin_by_lock(
    manifest: &human_money_core::humoco_proto::manifest::AnchorManifest,
) -> std::collections::HashMap<human_money_core::humoco_proto::types::LockPubKey, [u8; 32]> {
    let mut admin_by_lock = std::collections::HashMap::new();
    for rev in 1..=manifest.revision {
        if let Ok(srvs) = manifest.servers_for_revision(rev) {
            for s in srvs {
                admin_by_lock.entry(s.lock_pub).or_insert(s.admin_pub);
            }
        }
    }
    if admin_by_lock.is_empty() {
        for s in &manifest.servers {
            admin_by_lock.entry(s.lock_pub).or_insert(s.admin_pub);
        }
    }
    admin_by_lock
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

pub fn load_key_successor_attestations(
    service: &mut human_money_core::app_service::AppService,
    password: Option<&str>,
) -> Result<Vec<KeySuccessorAttestation>, FrontendError> {
    crate::state::load_store_or_default(service, crate::state::STORE_KEY_SUCCESSORS, password)
        .map_err(FrontendError::from)
}

pub fn save_key_successor_attestations(
    service: &mut human_money_core::app_service::AppService,
    list: &[KeySuccessorAttestation],
    password: Option<&str>,
) -> Result<(), FrontendError> {
    let owned: Vec<KeySuccessorAttestation> = list.to_vec();
    crate::state::save_store(
        service,
        crate::state::STORE_KEY_SUCCESSORS,
        &owned,
        password,
    )
    .map_err(FrontendError::from)
}

pub fn resolve_current_did(
    service: &mut human_money_core::app_service::AppService,
    did: &str,
    now_secs: u64,
    password: Option<&str>,
) -> Result<String, FrontendError> {
    let attestations = load_key_successor_attestations(service, password)?;
    let canonical = crate::state::canonicalize_did(did)
        .map_err(|e| FrontendError::from(format!("Invalid DID '{}': {}", did.trim(), e)))?;
    match resolve_successor_chain(&canonical, &attestations, now_secs) {
        Ok(resolved) => Ok(resolved),
        Err(e) => {
            log::warn!(
                "Refusing forked/invalid KeySuccessorAttestation chain for {}: {}",
                canonical,
                e
            );
            Ok(canonical)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::fs_helpers::TempDirGuard;
    use humoco_wot::{Ed25519WotSigner, KeyRotationReason, WotSigner};

    #[test]
    fn m5c_resolve_current_did_refuses_forked_attestations() {
        let dir = TempDirGuard(crate::test_support::temp_test_dir("m5c_fork_app"));
        let mut svc = crate::test_support::setup_test_app(
            &dir.0,
            "Alice",
            crate::test_support::ALICE_PHRASE,
            "pw",
        );
        let a = Ed25519WotSigner::new(ed25519_dalek::SigningKey::from_bytes(&[71u8; 32])).unwrap();
        let b = Ed25519WotSigner::new(ed25519_dalek::SigningKey::from_bytes(&[72u8; 32])).unwrap();
        let c = Ed25519WotSigner::new(ed25519_dalek::SigningKey::from_bytes(&[73u8; 32])).unwrap();
        let now = 1_795_000_000u64;
        let att_ab =
            KeySuccessorAttestation::sign_dual(&a, &b, KeyRotationReason::Routine, None, now)
                .unwrap();
        let att_ac = KeySuccessorAttestation::sign_dual(
            &a,
            &c,
            KeyRotationReason::Compromise,
            None,
            now + 10,
        )
        .unwrap();
        save_key_successor_attestations(&mut svc, &[att_ab, att_ac], Some("pw")).unwrap();

        let resolved = resolve_current_did(&mut svc, a.did(), now + 20, Some("pw")).unwrap();
        assert_eq!(resolved, a.did());
    }
}
