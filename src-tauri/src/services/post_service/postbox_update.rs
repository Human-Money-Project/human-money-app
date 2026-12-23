use std::collections::HashSet;

use human_money_core::models::secure_container::PayloadType;
use human_money_core::ValidatedUserId;
use humoco_market::{
    parse_ed25519_pubkey_hex64, sign_postbox_notice, validate_and_verify_postbox_notice,
    DropDescriptor, PostboxUpdateEnvelope, MAX_CARD_DROPS, MAX_POSTBOX_UPDATE_JSON_BYTES,
    PAYLOAD_POSTBOX_UPDATE_V1, POSTBOX_NOTICE_TTL_SECS,
};
use sha2::{Digest, Sha256};

use crate::models::{FrontendContact, FrontendSyncDescriptor};
use crate::services::common::are_dids_equal;
use crate::services::sync_endpoints::{
    is_endpoint_revoked, normalize_sync_url, sanitize_untrusted_sync_descriptors,
};
use crate::session::SessionToken;
use crate::state::{canonicalize_did, AppState, StoredPostPollCache, StoredPostState};

use super::handlers::{PostDispatchOutcome, PostDispatchStats, PostEnvelopeContext};
use super::{enqueue_post_envelope, PostSigningContext};

pub(crate) const POSTBOX_UPDATE_DIRECT_PREFIX: &str = "pbupd-";
pub(crate) const POSTBOX_UPDATE_RELAY_PREFIX: &str = "pbrel-";
const MAX_DIRECT_POSTBOX_UPDATES_PER_SYNC: usize = 64;
const MAX_RELAY_TARGETS_PER_NOTICE: usize = 16;

fn is_valid_nonzero_hex64(raw: &str) -> bool {
    parse_ed25519_pubkey_hex64(raw.trim()).is_ok()
}

fn owner_short_tag(canonical_owner_did: &str) -> String {
    let digest = Sha256::digest(canonical_owner_did.as_bytes());
    hex::encode(&digest[..8])
}

fn has_usable_target_sync(contact: &FrontendContact) -> bool {
    contact.syncs.iter().any(|d| {
        !is_endpoint_revoked(&d.status)
            && !d.write_url.trim().is_empty()
            && !d.read_url.trim().is_empty()
            && is_valid_nonzero_hex64(&d.drop_pub)
            && d.slot_id.as_deref().is_some_and(is_valid_nonzero_hex64)
    })
}

fn compute_own_syncs_hash(drops: &[DropDescriptor]) -> String {
    let mut keys: Vec<String> = drops
        .iter()
        .map(|d| {
            format!(
                "{}|{}|{}|{}",
                normalize_sync_url(&d.write_url),
                normalize_sync_url(&d.read_url),
                d.drop_pub.trim().to_ascii_lowercase(),
                d.slot_id.as_deref().unwrap_or("").trim().to_ascii_lowercase()
            )
        })
        .collect();
    keys.sort();
    keys.dedup();
    let mut hasher = Sha256::new();
    hasher.update(b"HUMOCO_OWN_POSTBOX_HASH_V1\0");
    for k in keys {
        hasher.update((k.len() as u32).to_le_bytes());
        hasher.update(k.as_bytes());
    }
    hex::encode(hasher.finalize())
}

pub(crate) fn filter_acl_confirmed_own_reply_syncs(
    own_reply_syncs: &[FrontendSyncDescriptor],
    poll_cache: &StoredPostPollCache,
) -> Vec<DropDescriptor> {
    own_reply_syncs
        .iter()
        .filter(|d| !is_endpoint_revoked(&d.status))
        .filter(|d| {
            let norm = normalize_sync_url(&d.write_url);
            !norm.is_empty() && poll_cache.post_acl_hash_by_write_url.contains_key(&norm)
        })
        .filter_map(|d| {
            let slot_id = d
                .slot_id
                .as_deref()
                .map(str::trim)
                .filter(|s| is_valid_nonzero_hex64(s))?
                .to_ascii_lowercase();
            let drop_pub = d.drop_pub.trim().to_ascii_lowercase();
            if !is_valid_nonzero_hex64(&drop_pub)
                || d.write_url.trim().is_empty()
                || d.read_url.trim().is_empty()
            {
                return None;
            }
            Some(DropDescriptor {
                write_url: d.write_url.trim().to_string(),
                read_url: d.read_url.trim().to_string(),
                drop_pub,
                slot_id: Some(slot_id),
            })
        })
        .take(MAX_CARD_DROPS)
        .collect()
}

pub(crate) fn has_unconfirmed_own_post_acl(
    own_reply_syncs: &[FrontendSyncDescriptor],
    poll_cache: &StoredPostPollCache,
) -> bool {
    own_reply_syncs.iter().any(|d| {
        if is_endpoint_revoked(&d.status) {
            return false;
        }
        let norm = normalize_sync_url(&d.write_url);
        !norm.is_empty() && !poll_cache.post_acl_hash_by_write_url.contains_key(&norm)
    })
}

fn replace_unsent_outbox_with_prefix(
    post_state: &mut StoredPostState,
    recipient_did: &str,
    prefix: &str,
) {
    post_state.outbox_entries.retain(|e| {
        !(are_dids_equal(&e.recipient_did, recipient_did)
            && e.msg_id.starts_with(prefix)
            && e.deposited_server_count == 0)
    });
}

fn enqueue_postbox_update_for_recipient(
    post_state: &mut StoredPostState,
    signing_ctx: &PostSigningContext,
    recipient_did: &str,
    prefix: &str,
    payload: &PostboxUpdateEnvelope,
    now_secs: u64,
) -> bool {
    let Ok(validated_recipient) = ValidatedUserId::parse(recipient_did) else {
        return false;
    };
    let canonical_recipient = validated_recipient.as_str();
    let recipient_pk = validated_recipient.public_key();
    let Ok(container_bytes) = super::seal_post_container_bytes(
        &signing_ctx.identity,
        canonical_recipient,
        PayloadType::Generic(PAYLOAD_POSTBOX_UPDATE_V1.to_string()),
        payload,
        "postbox update",
    ) else {
        return false;
    };
    replace_unsent_outbox_with_prefix(post_state, canonical_recipient, prefix);
    let msg_id = format!("{}{}", prefix, uuid::Uuid::new_v4());
    enqueue_post_envelope(
        post_state,
        &signing_ctx.identity.user_id,
        &signing_ctx.sync_ctx.my_ed_sk,
        canonical_recipient,
        recipient_pk,
        msg_id,
        None,
        crate::state::OutboxMessageClass::Control,
        &signing_ctx.own_reply_syncs,
        container_bytes,
        now_secs,
    )
    .is_ok()
}

/// Central single-point reconciler invoked during `sync_post_channels_with_options_impl` right
/// after `sync_post_acl_to_own_servers` and before `flush_post_slots_impl`.
/// Sends a silent self-signed `postbox_update_v1` to direct contacts whose stored announced hash
/// differs from our current ACL-confirmed own `post` endpoints.
pub(crate) fn reconcile_own_postbox_announcements(
    state: &AppState,
    session: &SessionToken,
    signing_ctx: &PostSigningContext,
    poll_cache: &StoredPostPollCache,
    post_state: &mut StoredPostState,
    now_secs: u64,
    password: Option<&str>,
) -> usize {
    let Ok(Some((contacts, offender_dids))) = state.with_session(session, |service| {
        let contacts = state
            .load_contacts(service, password)
            .map_err(crate::models::FrontendError::from)?;
        let mut offenders = HashSet::new();
        let _ = service.with_wallet(|w| {
            for c in &contacts {
                let can = canonicalize_did(&c.did).unwrap_or_else(|_| c.did.trim().to_string());
                if w.assert_not_known_offender(&can).is_err() {
                    offenders.insert(can);
                }
            }
        });
        Ok((contacts, offenders))
    }) else {
        return 0;
    };

    let own_can = canonicalize_did(&signing_ctx.identity.user_id)
        .unwrap_or_else(|_| signing_ctx.identity.user_id.trim().to_string());
    let contact_dids: HashSet<String> = contacts
        .iter()
        .map(|c| canonicalize_did(&c.did).unwrap_or_else(|_| c.did.trim().to_string()))
        .filter(|d| !d.is_empty())
        .collect();

    // Prune per-contact announcement and replay-watermarks for removed contacts.
    post_state
        .announced_own_syncs_hash_by_did
        .retain(|d, _| contact_dids.contains(d));
    post_state
        .accepted_postbox_notice_at_by_did
        .retain(|d, _| contact_dids.contains(d));

    let confirmed_drops =
        filter_acl_confirmed_own_reply_syncs(&signing_ctx.own_reply_syncs, poll_cache);
    if confirmed_drops.is_empty() {
        // Only clear announced hashes when the user truly has no active own postbox endpoints.
        // If endpoints exist but ACL upload has not succeeded yet, preserve state and retry later.
        let has_any_active = signing_ctx
            .own_reply_syncs
            .iter()
            .any(|d| !is_endpoint_revoked(&d.status));
        if !has_any_active {
            post_state.announced_own_syncs_hash_by_did.clear();
        }
        return 0;
    }

    let current_hash = compute_own_syncs_hash(&confirmed_drops);
    let muted_dids: HashSet<String> = post_state
        .muted_post_senders
        .iter()
        .map(|d| canonicalize_did(d).unwrap_or_else(|_| d.trim().to_string()))
        .collect();

    let mut targets: Vec<(u8, String)> = contacts
        .iter()
        .filter_map(|c| {
            let can = canonicalize_did(&c.did).unwrap_or_else(|_| c.did.trim().to_string());
            if can.is_empty()
                || can == own_can
                || muted_dids.contains(&can)
                || offender_dids.contains(&can)
                || !has_usable_target_sync(c)
            {
                return None;
            }
            if post_state
                .announced_own_syncs_hash_by_did
                .get(&can)
                .is_some_and(|h| h == &current_hash)
            {
                return None;
            }
            Some((c.trust_level.unwrap_or(0), can))
        })
        .collect();

    if targets.is_empty() {
        return 0;
    }

    targets.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    targets.truncate(MAX_DIRECT_POSTBOX_UPDATES_PER_SYNC);

    let valid_until = now_secs.saturating_add(POSTBOX_NOTICE_TTL_SECS);
    let Ok(notice) = sign_postbox_notice(
        &signing_ctx.identity.user_id,
        &signing_ctx.sync_ctx.my_ed_sk,
        confirmed_drops,
        now_secs,
        valid_until,
    ) else {
        return 0;
    };
    let payload = PostboxUpdateEnvelope {
        relayed: false,
        notice,
    };

    let mut enqueued = 0usize;
    for (_, recipient_can) in targets {
        if enqueue_postbox_update_for_recipient(
            post_state,
            signing_ctx,
            &recipient_can,
            POSTBOX_UPDATE_DIRECT_PREFIX,
            &payload,
            now_secs,
        ) {
            post_state
                .announced_own_syncs_hash_by_did
                .insert(recipient_can, current_hash.clone());
            enqueued += 1;
        }
    }
    enqueued
}

fn has_directed_edge(
    graph: &humoco_wot::EgoGraphCache,
    from_id: u32,
    to_id: u32,
) -> bool {
    graph
        .outgoing
        .get(from_id as usize)
        .is_some_and(|edges| edges.iter().any(|e| e.to == to_id && e.level >= 1))
}

fn select_mutual_wot_relay_targets(
    reg: &humoco_wot::TrustRegister,
    contacts: &[FrontendContact],
    owner_can: &str,
    own_can: &str,
    muted_dids: &HashSet<String>,
    offender_dids: &HashSet<String>,
) -> Vec<String> {
    let graph = reg.get_or_build_graph_cache();
    let Some(&owner_id) = graph.did_to_id.get(owner_can) else {
        return Vec::new();
    };

    let mut candidates: Vec<(u8, String)> = contacts
        .iter()
        .filter_map(|c| {
            let can = canonicalize_did(&c.did).unwrap_or_else(|_| c.did.trim().to_string());
            if can.is_empty()
                || can == owner_can
                || can == own_can
                || muted_dids.contains(&can)
                || offender_dids.contains(&can)
                || !has_usable_target_sync(c)
            {
                return None;
            }
            let &target_id = graph.did_to_id.get(&can)?;
            if has_directed_edge(&graph, owner_id, target_id)
                && has_directed_edge(&graph, target_id, owner_id)
            {
                Some((c.trust_level.unwrap_or(0), can))
            } else {
                None
            }
        })
        .collect();

    candidates.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    candidates.truncate(MAX_RELAY_TARGETS_PER_NOTICE);
    candidates.into_iter().map(|(_, did)| did).collect()
}

/// Validates and silently applies an incoming `postbox_update_v1` (direct or 1-hop relayed).
/// Callers must already have enforced `sender_class == SenderTrustClass::FullContact` in §5.2.
pub(crate) fn handle_postbox_update(
    ctx: &PostEnvelopeContext<'_>,
    post_state: &mut StoredPostState,
    stats: &mut PostDispatchStats,
) -> PostDispatchOutcome {
    if ctx.decrypted_bytes.len() > MAX_POSTBOX_UPDATE_JSON_BYTES {
        stats.errors.push(format!(
            "Rejected oversized postbox_update_v1 payload ({} bytes)",
            ctx.decrypted_bytes.len()
        ));
        return PostDispatchOutcome::Handled;
    }

    let update = match serde_json::from_slice::<PostboxUpdateEnvelope>(ctx.decrypted_bytes) {
        Ok(u) => u,
        Err(e) => {
            stats
                .errors
                .push(format!("Failed to parse PostboxUpdateEnvelope: {}", e));
            return PostDispatchOutcome::Handled;
        }
    };

    if let Err(e) = validate_and_verify_postbox_notice(&update.notice, ctx.now_secs) {
        stats
            .errors
            .push(format!("Rejected invalid SignedPostboxNotice: {}", e));
        return PostDispatchOutcome::Handled;
    }

    if !update.relayed && !are_dids_equal(&update.notice.owner_did, ctx.sender_did) {
        stats.errors.push(
            "Rejected direct postbox_update_v1 with mismatched owner_did and outer sender"
                .to_string(),
        );
        return PostDispatchOutcome::Handled;
    }

    let owner_can = canonicalize_did(&update.notice.owner_did)
        .unwrap_or_else(|_| update.notice.owner_did.trim().to_string());
    let own_can = canonicalize_did(&ctx.my_identity.user_id)
        .unwrap_or_else(|_| ctx.my_identity.user_id.trim().to_string());
    if owner_can.is_empty() || owner_can == own_can {
        return PostDispatchOutcome::Handled;
    }

    let muted_dids: HashSet<String> = post_state
        .muted_post_senders
        .iter()
        .map(|d| canonicalize_did(d).unwrap_or_else(|_| d.trim().to_string()))
        .collect();
    if muted_dids.contains(&owner_can) {
        return PostDispatchOutcome::Handled;
    }

    // Strict replay / stale-update guard: only accept strictly newer updated_at per owner_did.
    if post_state
        .accepted_postbox_notice_at_by_did
        .get(&owner_can)
        .is_some_and(|&prev| update.notice.updated_at <= prev)
    {
        return PostDispatchOutcome::Handled;
    }

    let sanitized_fe: Vec<FrontendSyncDescriptor> =
        sanitize_untrusted_sync_descriptors(&update.notice.drops, MAX_CARD_DROPS)
            .into_iter()
            .filter(|d| d.slot_id.as_deref().is_some_and(is_valid_nonzero_hex64))
            .collect();
    if sanitized_fe.is_empty() {
        return PostDispatchOutcome::Handled;
    }

    let outcome = ctx.state.with_session(ctx.session, |service| {
        let contacts = ctx
            .state
            .load_contacts(service, ctx.password)
            .map_err(crate::models::FrontendError::from)?;
        let owner_is_contact = contacts
            .iter()
            .any(|c| are_dids_equal(&c.did, &owner_can));
        if !owner_is_contact {
            return Ok(None);
        }
        let mut offender_dids = HashSet::new();
        let _ = service.with_wallet(|w| {
            for c in &contacts {
                let can = canonicalize_did(&c.did).unwrap_or_else(|_| c.did.trim().to_string());
                if w.assert_not_known_offender(&can).is_err() {
                    offender_dids.insert(can);
                }
            }
        });
        if offender_dids.contains(&owner_can) {
            return Ok(None);
        }

        let changed = ctx.state.update_contact_from_card(
            service,
            &owner_can,
            &sanitized_fe,
            None,
            ctx.password,
        )?;

        let (relay_targets, relay_sync_ctx) = if !update.relayed {
            let targets = ctx
                .state
                .get_or_load_wot_register(service, ctx.password)
                .ok()
                .map(|reg| {
                    select_mutual_wot_relay_targets(
                        &reg,
                        &contacts,
                        &owner_can,
                        &own_can,
                        &muted_dids,
                        &offender_dids,
                    )
                })
                .unwrap_or_default();
            let sync_ctx = if !targets.is_empty() {
                crate::services::common::SyncIdentityContext::from_service(service, ctx.password)
                    .ok()
            } else {
                None
            };
            (targets, sync_ctx)
        } else {
            (Vec::new(), None)
        };

        Ok(Some((changed, relay_targets, relay_sync_ctx)))
    });

    match outcome {
        Ok(Some(Some((changed, relay_targets, relay_sync_ctx)))) => {
            post_state
                .accepted_postbox_notice_at_by_did
                .insert(owner_can.clone(), update.notice.updated_at);
            if changed {
                stats.updated_contact_syncs += 1;
            }
            if let Some(sync_ctx) = relay_sync_ctx {
                let relayed_payload = PostboxUpdateEnvelope {
                    relayed: true,
                    notice: update.notice.clone(),
                };
                let prefix =
                    format!("{}{}-", POSTBOX_UPDATE_RELAY_PREFIX, owner_short_tag(&owner_can));
                let signing_ctx = PostSigningContext {
                    identity: ctx.my_identity.clone(),
                    sync_ctx,
                    own_reply_syncs: ctx.own_reply_syncs.to_vec(),
                };
                for target_did in relay_targets {
                    enqueue_postbox_update_for_recipient(
                        post_state,
                        &signing_ctx,
                        &target_did,
                        &prefix,
                        &relayed_payload,
                        ctx.now_secs,
                    );
                }
            }
            PostDispatchOutcome::Handled
        }
        Ok(Some(None)) => PostDispatchOutcome::Handled,
        Ok(None) => PostDispatchOutcome::RetryLater,
        Err(e) => {
            stats.errors.push(format!(
                "Failed to apply postbox_update_v1 for {}: {}",
                owner_can, e.message
            ));
            PostDispatchOutcome::RetryLater
        }
    }
}
