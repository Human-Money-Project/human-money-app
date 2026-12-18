use super::trusted_keys::resolve_trusted_lock_keys;
use super::*;
use std::collections::{HashMap, HashSet};

use human_money_core::humoco_proto::{manifest::AnchorManifest, types::LockPubKey};
use human_money_core::services::l2_gateway;

use crate::{models::FrontendError, settings::InternalLifecycleState, sync_client, AppState};

#[derive(Clone)]
pub(super) struct PreparedVoucherContext {
    pub(super) voucher: human_money_core::Voucher,
    pub(super) anchor_id: [u8; 32],
    pub(super) guarantor_dids: Vec<String>,
    pub(super) pow_base_bits: u32,
    pub(super) context: human_money_core::app_service::checkout::CheckoutChallengeContext,
    pub(super) request_chunks: Vec<RequestChunk>,
}

pub(super) struct PreparedCheckoutContext {
    pub(super) opened_bundle: human_money_core::models::profile::TransactionBundle,
    pub(super) merchant_id: String,
    pub(super) security_policy: crate::settings::SecurityPolicy,
    pub(super) active_lifecycle: InternalLifecycleState,
    pub(super) client: reqwest::Client,
    pub(super) vouchers: Vec<PreparedVoucherContext>,
}

pub(super) type RequestChunk = Vec<(
    human_money_core::humoco_proto::ServerEntry,
    human_money_core::models::layer2_api::SyncLockBatchRequest,
)>;

pub(super) struct VoucherDispatchResult {
    pub(super) voucher: human_money_core::Voucher,
    pub(super) anchor_id: [u8; 32],
    pub(super) context: human_money_core::app_service::checkout::CheckoutChallengeContext,
    pub(super) receipts: Vec<human_money_core::humoco_proto::types::LockReceipt>,
    pub(super) had_retention_expired: bool,
    pub(super) pending_retries: Vec<(
        human_money_core::humoco_proto::ServerEntry,
        human_money_core::models::layer2_api::SyncLockBatchRequest,
    )>,
    pub(super) base_trusted_keys: Vec<LockPubKey>,
    pub(super) independently_pinned_creator_keys: Vec<LockPubKey>,
    pub(super) trusted_guarantor_ids: Vec<String>,
}

pub(super) struct CommitteeCheckoutDispatch {
    pub(super) active_lifecycle: InternalLifecycleState,
    pub(super) vouchers: Vec<VoucherDispatchResult>,
    pub(super) all_receipts: Vec<human_money_core::humoco_proto::types::LockReceipt>,
    pub(super) all_competing_entries: Vec<human_money_core::models::layer2_api::LockEntry>,
    pub(super) all_receipts_for_equiv: Vec<human_money_core::humoco_proto::types::LockReceipt>,
}

pub(super) fn build_checkout_hop0_catchup(
    state: &AppState,
    session: &crate::session::SessionToken,
    voucher: &human_money_core::Voucher,
    opened_bundle: &human_money_core::models::profile::TransactionBundle,
    anchor_id: &[u8; 32],
    manifest: &AnchorManifest,
    pow_base_bits: u32,
) -> Option<(
    Vec<String>,
    Vec<human_money_core::humoco_proto::types::QuorumCertificate>,
)> {
    let sidecars = state
        .with_session(session, |service| {
            service
                .with_wallet(|w| {
                    l2_gateway::merge_verified_voucher_l2_sidecars(
                        voucher,
                        anchor_id,
                        manifest,
                        opened_bundle,
                        Some(&w.profile),
                    )
                })
                .map_err(FrontendError::from)
        })
        .ok()
        .flatten()
        .unwrap_or_else(|| {
            l2_gateway::merge_verified_voucher_l2_sidecars(
                voucher,
                anchor_id,
                manifest,
                opened_bundle,
                None,
            )
        });
    let entries = l2_gateway::build_voucher_lock_batch(
        voucher,
        0,
        &sidecars.causal_outputs,
        sidecars.init_mig_sig,
        pow_base_bits,
    )
    .ok()?;
    let mut entries_hex = Vec::with_capacity(entries.len());
    for e in entries {
        entries_hex.push(hex::encode(e.to_wire_bytes().ok()?));
    }
    let active_qcs: Vec<human_money_core::humoco_proto::types::QuorumCertificate> = sidecars
        .quorum_certificates
        .into_iter()
        .filter(|qc| {
            let Ok(rev) = qc.manifest_revision() else {
                return false;
            };
            if rev == manifest.revision {
                true
            } else if rev >= 1 && rev < manifest.revision {
                manifest
                    .committee_for_revision(rev)
                    .is_ok_and(|c| c.threshold >= 2)
            } else {
                false
            }
        })
        .collect();
    Some((entries_hex, active_qcs))
}

pub(super) async fn dispatch_checkout_with_upgrade_and_equivocation(
    state: &AppState,
    session: &crate::session::SessionToken,
    purchase_id: &str,
    bundle: &[u8],
    prep: PreparedCheckoutContext,
    password: Option<&str>,
) -> Result<CommitteeCheckoutDispatch, FrontendError> {
    let PreparedCheckoutContext {
        opened_bundle,
        security_policy,
        mut active_lifecycle,
        client,
        vouchers,
        ..
    } = prep;

    let mut all_competing_entries = Vec::new();
    let mut all_receipts_for_equiv = Vec::new();
    let mut all_equiv_proofs = Vec::new();
    for qc in &opened_bundle.quorum_certificates {
        all_receipts_for_equiv.extend(qc.receipts.iter().cloned());
    }
    let mut results: Vec<VoucherDispatchResult> = Vec::with_capacity(vouchers.len());
    let mut pending_upgrades_by_anchor: HashMap<[u8; 32], u32> = HashMap::new();

    for (v_idx, mut item) in vouchers.into_iter().enumerate() {
        if let Some(&upgraded_pow) = pending_upgrades_by_anchor.get(&item.anchor_id) {
            item.pow_base_bits = item.pow_base_bits.max(upgraded_pow);
            state.with_session_required(session, "Wallet changed during checkout", |service| {
                let mut heads = HashMap::new();
                heads.insert(
                    item.anchor_id,
                    crate::state::load_known_head_receipts_for_anchor(
                        service,
                        &item.anchor_id,
                        password,
                    )?,
                );
                let mut pairs = service
                    .prepare_multi_checkout_request_chunks(
                        purchase_id,
                        bundle,
                        item.pow_base_bits,
                        super::now()?,
                        &heads,
                        password,
                    )
                    .map_err(FrontendError::from)?;
                if let Some((ctx, chunks)) = pairs.get_mut(v_idx) {
                    item.context = ctx.clone();
                    item.request_chunks = std::mem::take(chunks);
                }
                Ok(())
            })?;
        }

        let trusted_guarantor_ids = crate::checkout::trusted_keys::resolve_trusted_guarantor_ids(
            state,
            session,
            &item.voucher,
        )?;
        let (mut base_trusted_keys, mut independently_pinned_creator_keys) =
            resolve_trusted_lock_keys(
                state,
                session,
                &security_policy,
                &active_lifecycle,
                &client,
                item.voucher.creator_profile.id.as_deref(),
                Some(&item.context.manifest),
                password,
            )
            .await?;

        let initial_offenders = state.with_session_required(
            session,
            "Wallet changed before checkout dispatch",
            |service| state.get_or_load_server_offender_list(service, password),
        )?;
        crate::intent_reconciliation::filter_offender_servers_from_chunks(
            &mut item.request_chunks,
            &initial_offenders,
        );
        let initial_dispatch = crate::gateway_resolver::dispatch_wave_chunks_with_hop0_catchup(
            &client,
            &item.request_chunks,
            CHECKOUT_BATCH_TIMEOUT,
            &active_lifecycle.l2_probe_cache,
            || {
                build_checkout_hop0_catchup(
                    state,
                    session,
                    &item.voucher,
                    &opened_bundle,
                    &item.anchor_id,
                    &item.context.manifest,
                    item.pow_base_bits,
                )
            },
        )
        .await;
        let mut evidence =
            crate::gateway_resolver::WaveDispatchEvidence::from_initial(initial_dispatch);

        let upgrade = resolve_manifest_upgrade_after_dispatch(
            state,
            session,
            &client,
            &item.anchor_id,
            item.voucher.creator_profile.id.as_deref(),
            &item.guarantor_dids,
            &active_lifecycle,
            &item.context.manifest,
            &evidence.dispatch,
            password,
        )
        .await?;
        if upgrade.upgraded_manifest.is_some() || upgrade.relocated {
            let upgraded = upgrade.upgraded_manifest.is_some();
            let (fresh_lifecycle, latest_offenders) = state.with_session_required(
                session,
                "Wallet changed during checkout",
                |service| {
                    let off = state.get_or_load_server_offender_list(service, password)?;
                    if let Some((newer_manifest, upgraded_pow_bits)) = upgrade.upgraded_manifest {
                        item.pow_base_bits = item.pow_base_bits.max(upgraded_pow_bits);
                        pending_upgrades_by_anchor.insert(item.anchor_id, item.pow_base_bits);
                        service
                            .update_l2_anchor_manifest(newer_manifest, password)
                            .map_err(FrontendError::from)?;
                        let mut heads = HashMap::new();
                        heads.insert(
                            item.anchor_id,
                            crate::state::load_known_head_receipts_for_anchor(
                                service,
                                &item.anchor_id,
                                password,
                            )?,
                        );
                        let mut pairs = service
                            .prepare_multi_checkout_request_chunks(
                                purchase_id,
                                bundle,
                                item.pow_base_bits,
                                super::now()?,
                                &heads,
                                password,
                            )
                            .map_err(FrontendError::from)?;
                        if let Some((ctx, chunks)) = pairs.get_mut(v_idx) {
                            item.context = ctx.clone();
                            item.request_chunks = std::mem::take(chunks);
                        }
                        crate::intent_reconciliation::filter_offender_servers_from_chunks(
                            &mut item.request_chunks,
                            &off,
                        );
                    }
                    let lc = state
                        .get_or_load_internal_lifecycle(service, password)
                        .map_err(FrontendError::from)?;
                    Ok((lc, off))
                },
            )?;
            active_lifecycle = fresh_lifecycle;
            let keys = resolve_trusted_lock_keys(
                state,
                session,
                &security_policy,
                &active_lifecycle,
                &client,
                item.voucher.creator_profile.id.as_deref(),
                Some(&item.context.manifest),
                password,
            )
            .await?;
            base_trusted_keys = keys.0;
            independently_pinned_creator_keys = keys.1;
            if upgraded {
                let dispatch2 = crate::gateway_resolver::dispatch_wave_chunks_with_hop0_catchup(
                    &client,
                    &item.request_chunks,
                    CHECKOUT_BATCH_TIMEOUT,
                    &active_lifecycle.l2_probe_cache,
                    || {
                        build_checkout_hop0_catchup(
                            state,
                            session,
                            &item.voucher,
                            &opened_bundle,
                            &item.anchor_id,
                            &item.context.manifest,
                            item.pow_base_bits,
                        )
                    },
                )
                .await;
                evidence.record_from_result(&dispatch2);
                evidence.dispatch = dispatch2;
            } else {
                crate::gateway_resolver::retry_relocated_and_pending_chunks(
                    &client,
                    CHECKOUT_BATCH_TIMEOUT,
                    &active_lifecycle.l2_probe_cache,
                    &item.request_chunks,
                    &upgrade.relocated_lock_pubs,
                    &latest_offenders,
                    &mut evidence,
                    || {
                        build_checkout_hop0_catchup(
                            state,
                            session,
                            &item.voucher,
                            &opened_bundle,
                            &item.anchor_id,
                            &item.context.manifest,
                            item.pow_base_bits,
                        )
                    },
                )
                .await;
            }
        }
        all_competing_entries.extend(evidence.all_competing_entries);
        all_receipts_for_equiv.extend(evidence.all_receipts_for_equiv);
        all_equiv_proofs.extend(evidence.all_equiv_proofs);

        results.push(VoucherDispatchResult {
            voucher: item.voucher,
            anchor_id: item.anchor_id,
            context: item.context,
            receipts: evidence.dispatch.receipts,
            had_retention_expired: evidence.dispatch.had_retention_expired,
            pending_retries: evidence.dispatch.pending_retries,
            base_trusted_keys,
            independently_pinned_creator_keys,
            trusted_guarantor_ids,
        });
    }

    let now_secs = sync_client::current_unix_timestamp().max(1);
    let (_recorded_equiv_proofs, offending_locks, updated_offenders) = state
        .with_session_required(
            session,
            "Wallet session changed before recording checkout equivocations",
            |service| {
                crate::l2_lifecycle::collect_and_record_equivocations(
                    state,
                    service,
                    &active_lifecycle.l2_probe_cache,
                    &all_equiv_proofs,
                    &all_receipts_for_equiv,
                    now_secs,
                    password,
                )
            },
        )?;

    let mut all_receipts = Vec::new();
    for res in &mut results {
        crate::l2_lifecycle::strip_revoked_for_manifest(
            &updated_offenders,
            &offending_locks,
            &res.context.manifest,
            &mut res.base_trusted_keys,
            &mut res.independently_pinned_creator_keys,
        );
        merge_receipts_dedup(&mut all_receipts, res.receipts.clone());
    }

    Ok(CommitteeCheckoutDispatch {
        active_lifecycle,
        vouchers: results,
        all_receipts,
        all_competing_entries,
        all_receipts_for_equiv,
    })
}

pub(crate) struct DispatchUpgradeResult {
    pub upgraded_manifest: Option<(AnchorManifest, u32)>,
    pub relocated: bool,
    pub relocated_lock_pubs: HashSet<LockPubKey>,
}

/// Records `410 revoked` notices and resolves any verified newer `AnchorManifest` from
/// `409 epoch_frozen` responses or manifest discovery (H7/H10 shared path for checkout, PoST & intents).
#[allow(clippy::too_many_arguments)]
pub(crate) async fn resolve_manifest_upgrade_after_dispatch(
    state: &AppState,
    session: &crate::session::SessionToken,
    client: &reqwest::Client,
    anchor_id: &[u8; 32],
    creator_id: Option<&str>,
    guarantor_dids: &[String],
    lifecycle: &InternalLifecycleState,
    current_manifest: &AnchorManifest,
    dispatch: &crate::gateway_resolver::CommitteeDispatchResult,
    password: Option<&str>,
) -> Result<DispatchUpgradeResult, FrontendError> {
    let now_secs = sync_client::current_unix_timestamp();
    let mut relocated = false;
    let mut relocated_lock_pubs: HashSet<LockPubKey> = HashSet::new();
    if !dispatch.revoked_notices.is_empty() {
        let mut scratch_cache = lifecycle.l2_probe_cache.clone();
        let mut probe_cache_deltas = Vec::new();
        for (lock_pub, notice) in &dispatch.revoked_notices {
            if notice.replacement.is_some() {
                if let Some(expected_srv) = current_manifest
                    .servers
                    .iter()
                    .find(|s| s.lock_pub == *lock_pub)
                {
                    if let Some(probe) = crate::l2_lifecycle::try_follow_relocation_notice(
                        client,
                        &mut scratch_cache,
                        expected_srv,
                        notice,
                    )
                    .await
                    {
                        relocated_lock_pubs.insert(*lock_pub);
                        probe_cache_deltas.push(probe);
                    }
                }
            }
        }
        if !probe_cache_deltas.is_empty() {
            relocated = true;
            let _ = state.mutate_internal_lifecycle_for_session(session, password, |lc| {
                let mut changed = false;
                for probe in probe_cache_deltas {
                    changed |= crate::services::common::upsert_verified_lock_probe(
                        &mut lc.l2_probe_cache,
                        probe,
                    );
                }
                changed
            });
        }
        let _ = state.with_session(session, |service| {
            let _ = crate::l2_lifecycle::record_revoked_servers(
                service,
                anchor_id,
                &dispatch.revoked_notices,
                &current_manifest.servers,
                &relocated_lock_pubs,
                now_secs,
                password,
            );
            Ok(())
        });
    }

    let mut merged_candidate = current_manifest.clone();
    for m in &dispatch.epoch_frozen_manifests {
        if m.revision >= merged_candidate.revision && m.verify_anchor_id(anchor_id).is_ok() {
            if let Ok(Some(merged)) =
                AnchorManifest::merge_verified_pair(anchor_id, Some(&merged_candidate), Some(m))
            {
                merged_candidate = merged;
            }
        }
    }

    let all_unreachable = dispatch.receipts.is_empty()
        && dispatch.competing_entries.is_empty()
        && !dispatch.had_retention_expired
        && (!dispatch.transport_errors.is_empty() || !dispatch.rejected_errors.is_empty());
    if merged_candidate == *current_manifest
        && (all_unreachable
            || dispatch.had_epoch_frozen
            || !dispatch.epoch_frozen_manifests.is_empty())
    {
        if let Ok(Some(discovered)) = crate::l2_lifecycle::discover_anchor_manifest(
            state,
            session,
            client,
            anchor_id,
            creator_id,
            guarantor_dids,
            password,
        )
        .await
        {
            if discovered.revision >= merged_candidate.revision
                && discovered.verify_anchor_id(anchor_id).is_ok()
            {
                if let Ok(Some(merged)) = AnchorManifest::merge_verified_pair(
                    anchor_id,
                    Some(&merged_candidate),
                    Some(&discovered),
                ) {
                    merged_candidate = merged;
                }
            }
        }
    }
    let best_upgraded = (merged_candidate != *current_manifest).then_some(merged_candidate);

    Ok(DispatchUpgradeResult {
        upgraded_manifest: best_upgraded.map(|m| {
            let pow_bits = crate::services::common::max_pow_base_bits_for_servers(
                lifecycle,
                m.servers.iter().map(|s| s.lock_pub),
            );
            (m, pow_bits)
        }),
        relocated,
        relocated_lock_pubs,
    })
}
