use ed25519_dalek::{SigningKey, VerifyingKey};
use human_money_core::models::profile::UserIdentity;
use human_money_core::models::secure_container::{
    ContainerConfig, PayloadType, PrivacyMode, SecureContainer,
};
use human_money_core::ValidatedUserId;
use humoco_market::{
    derive_personal_post_ticket, hash_post_ticket_16, seal_post_box, PostDeliveryReceipt,
    PostEnvelope, PAYLOAD_POST_RECEIPT_V1,
};
use log::warn;
use rand::RngCore;
use sha2::{Digest, Sha256};

use crate::models::{FrontendError, FrontendSyncDescriptor};
use crate::services::common::{are_dids_equal, DropChannelSigner, SyncIdentityContext};
use crate::services::sync_endpoints::{
    is_endpoint_revoked, normalize_sync_url, sanitize_untrusted_sync_descriptors,
};
use crate::session::SessionToken;
use crate::settings::SecurityPolicy;
use crate::state::{
    load_store_opt, load_store_or_default, merge_btree_map_3way, save_store, AppState,
    PostOutboxEntry, StoredPostPollCache, StoredPostState, STORE_MARKET_CARDS,
    STORE_POST_POLL_CACHE, STORE_POST_STATE,
};

pub(crate) mod handlers;
pub mod inbox_poller;
pub mod outbox;
pub(crate) mod postbox_update;
#[cfg(test)]
mod tests;

pub use inbox_poller::{
    accept_pending_non_contact_payment_impl, confirm_outgoing_payment_offline_received_impl,
    confirm_pending_post_payment_impl,
    dismiss_message_thread_impl, dismiss_pending_non_contact_payment_impl,
    dismiss_pending_post_item_impl, get_post_inbox_summary_impl, mark_message_thread_read_impl,
    return_pending_non_contact_payment_impl, rotate_post_open_token_impl, sync_post_channels_impl,
    sync_post_channels_with_options_impl, unmute_post_sender_impl,
    POST_OPEN_TOKEN_ROTATION_COOLDOWN_SECS,
};
#[cfg(test)]
pub use outbox::send_wot_handshake_via_post_impl;
pub use outbox::{
    accept_wot_handshake_impl, delete_sent_sign_request_impl, deposit_transfer_to_post_impl,
    deposit_transfer_to_post_with_hints_impl, get_all_open_sent_sign_requests_impl,
    reply_detached_signature_via_post_impl,
    get_sent_sign_requests_impl, record_sent_sign_request_impl,
    send_payment_request_via_post_impl, send_resolution_endorsement_via_post_impl,
    send_signing_request_via_post_impl, send_signing_request_via_post_with_tracking_impl,
    send_thread_reply_via_post_impl,
    start_message_thread_via_post_impl,
};
pub(crate) use outbox::{
    deposit_transfer_to_post_with_hints_session, deposit_transfer_to_post_with_session,
    flush_post_slots_impl, is_deleted_draft_voucher_id,
    record_deleted_draft_and_clear_sent_requests, send_wot_handshake_via_post_with_session,
};

pub(crate) const MAX_PRUNED_OUTBOX_TAG16S: usize = 512;
pub(crate) const MAX_MUTED_POST_SENDERS: usize = 200;
pub(crate) const MAX_POST_ACL_TICKETS: usize = 2_000;
pub(crate) const MAX_POST_OPEN_TOKENS: usize = 2;
pub(crate) const NON_CONTACT_ANTI_DUST_WINDOW_SECS: u64 = 86_400;
pub(crate) const NON_CONTACT_ANTI_DUST_LIMIT: usize = 3;
pub(crate) const MAX_POST_FUTURE_SKEW_SECS: u64 = 300;
pub(crate) const POST_DEFERRED_RETRY_WINDOW_SECS: u64 = 86_400;
/// Outgoing payment lifecycle thresholds (keep unconfirmed outgoing payments far beyond 90d).
pub(crate) const OUTGOING_PAYMENT_STALL_SECS: u64 = 7 * 86_400;
pub(crate) const OUTGOING_PAYMENT_THROTTLE_SECS: u64 = 86_400;
pub(crate) const OUTGOING_PAYMENT_MAX_AGE_SECS: u64 = 365 * 86_400;
pub(crate) const OUTGOING_PAYMENT_FINAL_REMINDER_LEAD_SECS: u64 = 30 * 86_400;
pub(crate) const OUTGOING_PAYMENT_CONFIRMED_RETENTION_SECS: u64 = 90 * 86_400;
/// Retain processed message IDs slightly longer than `POST_TTL_SECS` (99d vs 90d) to prevent replay after eviction.
pub(crate) const PROCESSED_MSG_RETENTION_SECS: u64 = humoco_market::POST_TTL_SECS + 9 * 86_400;

/// Computes the effective automatic cleanup deadline (Unix seconds) for an outgoing `ValueTransfer`.
/// - Confirmed manually ("received offline"): 90 days after confirmation (so duplicate receipts can still arrive).
/// - Unconfirmed: `min(created_at + 365d, voucher_deadline_at)` when a voucher deadline is known, else `created_at + 365d`.
pub(crate) fn effective_outgoing_payment_deadline(entry: &PostOutboxEntry) -> u64 {
    if let Some(confirmed_at) = entry.manual_received_confirmed_at {
        return confirmed_at.saturating_add(OUTGOING_PAYMENT_CONFIRMED_RETENTION_SECS);
    }
    let max_by_age = entry
        .created_at
        .saturating_add(OUTGOING_PAYMENT_MAX_AGE_SECS);
    match entry.voucher_deadline_at {
        Some(voucher_deadline) => max_by_age.min(voucher_deadline),
        None => max_by_age,
    }
}

/// Returns `true` iff an outbox entry has reached its automatic cleanup deadline at `cleanup_now`.
pub(crate) fn is_outbox_entry_expired(entry: &PostOutboxEntry, cleanup_now: u64) -> bool {
    if entry.message_class == crate::state::OutboxMessageClass::ValueTransfer {
        return cleanup_now >= effective_outgoing_payment_deadline(entry);
    }
    let ttl = if entry
        .msg_id
        .starts_with(postbox_update::POSTBOX_UPDATE_RELAY_PREFIX)
    {
        postbox_update::POSTBOX_UPDATE_RELAY_TTL_SECS
    } else {
        humoco_market::POST_TTL_SECS
    };
    cleanup_now.saturating_sub(entry.created_at) > ttl
}

/// Returns `true` iff an undeposited `ValueTransfer` is aged >= 7 days and already tried in the last 24 hours.
pub(crate) fn is_outbox_entry_throttled(entry: &PostOutboxEntry, now_secs: u64) -> bool {
    if entry.message_class != crate::state::OutboxMessageClass::ValueTransfer
        || entry.deposited_server_count > 0
    {
        return false;
    }
    if now_secs.saturating_sub(entry.created_at) < OUTGOING_PAYMENT_STALL_SECS {
        return false;
    }
    entry
        .last_attempt_at
        .is_some_and(|last| now_secs.saturating_sub(last) < OUTGOING_PAYMENT_THROTTLE_SECS)
}

/// Resolves the maximum final voucher deadline (`valid_until + COURTESY_REDEEM_GRACE_DAYS`) across
/// the sender's local copies of `involved_voucher_ids` as Unix seconds.
pub(crate) fn resolve_voucher_courtesy_deadline_secs(
    service: &human_money_core::app_service::AppService,
    involved_voucher_ids: &[String],
) -> Option<u64> {
    if involved_voucher_ids.is_empty() {
        return None;
    }
    service
        .with_wallet(|wallet| {
            involved_voucher_ids
                .iter()
                .filter_map(|id| wallet.voucher_store.vouchers.get(id))
                .filter_map(|lv| lv.voucher.courtesy_redeem_deadline())
                .filter_map(|dt| u64::try_from(dt.timestamp()).ok())
                .max()
        })
        .ok()
        .flatten()
}

/// Prunes expired `processed_msg_ids` entries older than `PROCESSED_MSG_RETENTION_SECS`.
pub(crate) fn prune_expired_processed_msg_ids(
    map: &mut std::collections::BTreeMap<String, u64>,
    now_secs: u64,
) {
    map.retain(|_, ts| ts.saturating_add(PROCESSED_MSG_RETENTION_SECS) > now_secs);
}

/// Clamps an untrusted peer timestamp to at most `now_secs + MAX_POST_FUTURE_SKEW_SECS`.
pub(crate) fn clamp_post_ts(ts: u64, now_secs: u64) -> u64 {
    ts.min(now_secs.saturating_add(MAX_POST_FUTURE_SKEW_SECS))
}

/// Checks whether a peer envelope timestamp falls within bounded clock skew and the retry window.
pub(crate) fn is_within_retry_window(created_at: u64, now_secs: u64) -> bool {
    created_at <= now_secs.saturating_add(MAX_POST_FUTURE_SKEW_SECS)
        && now_secs.saturating_sub(created_at) <= POST_DEFERRED_RETRY_WINDOW_SECS
}

/// Builds the peer-scoped deduplication key `(canonical_peer_did, msg_id)` for processed incoming messages.
pub(crate) fn scoped_processed_msg_key(peer_did: &str, msg_id: &str) -> String {
    let can =
        crate::state::canonicalize_did(peer_did).unwrap_or_else(|_| peer_did.trim().to_string());
    format!("{}\x00{}", can, msg_id)
}

/// Canonical rate-limit key per thread context (`"ad:<id>"`, `"direct"`, or `"skill"`).
pub(crate) fn message_rate_limit_key(context: &crate::models::FrontendThreadContext) -> String {
    match context {
        crate::models::FrontendThreadContext::Ad { ad_id, .. } => format!("ad:{}", ad_id),
        crate::models::FrontendThreadContext::Direct => "direct".to_string(),
        crate::models::FrontendThreadContext::Skill { .. } => "skill".to_string(),
    }
}

/// Deduplication key for outgoing thread starts: `Direct` (1 per contact) and `Ad` (1 per contact + ad_id).
pub(crate) fn thread_dedup_key(context: &crate::models::FrontendThreadContext) -> Option<String> {
    match context {
        crate::models::FrontendThreadContext::Direct => Some("direct".to_string()),
        crate::models::FrontendThreadContext::Ad { ad_id, .. } => Some(format!("ad:{}", ad_id)),
        crate::models::FrontendThreadContext::Skill { .. } => None,
    }
}

pub(crate) fn format_log_host(raw_url: &str) -> String {
    url::Url::parse(raw_url.trim())
        .ok()
        .and_then(|u| match (u.host_str(), u.port()) {
            (Some(host), Some(port)) => Some(format!("{}:{}", host, port)),
            (Some(host), None) => Some(host.to_string()),
            _ => None,
        })
        .unwrap_or_else(|| "<unknown>".to_string())
}

/// Formats up to `max_items` error strings (each truncated to `max_chars`) for concise WARN logs.
fn scrub_sensitive_log_tokens(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(did_idx) = rest.find("did:key:") {
        out.push_str(&rest[..did_idx]);
        let after = &rest[did_idx + "did:key:".len()..];
        let id_len = after
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric())
            .count();
        let id = &after[..id_len];
        if id.len() > 6 {
            out.push_str("did:key:…");
            out.push_str(&id[id.len() - 6..]);
        } else {
            out.push_str("did:key:");
            out.push_str(id);
        }
        rest = &after[id_len..];
    }
    out.push_str(rest);

    let stage = out;
    let mut out = String::with_capacity(stage.len());
    let mut rest = stage.as_str();
    while let Some(drop_idx) = rest.find("/d-") {
        let after = &rest[drop_idx + 3..];
        let hex_len = after.bytes().take_while(|b| b.is_ascii_hexdigit()).count();
        if hex_len >= 8 {
            out.push_str(&rest[..drop_idx]);
            out.push_str("/d-***");
            rest = &after[hex_len..];
        } else {
            out.push_str(&rest[..drop_idx + 3]);
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

pub(crate) fn format_error_preview(
    errors: &[String],
    max_items: usize,
    max_chars: usize,
) -> String {
    errors
        .iter()
        .take(max_items)
        .map(|e| {
            let scrubbed = scrub_sensitive_log_tokens(e.trim());
            if scrubbed.chars().count() > max_chars {
                let mut s: String = scrubbed.chars().take(max_chars).collect();
                s.push('…');
                s
            } else {
                scrubbed
            }
        })
        .collect::<Vec<_>>()
        .join(" | ")
}

/// Inserts a deleted/pruned outbox tag16 hex into the bounded tombstone set (`<= 512`).
pub(crate) fn push_pruned_outbox_tag16(
    set: &mut std::collections::BTreeSet<String>,
    tag16_hex: String,
) {
    if set.contains(&tag16_hex) {
        return;
    }
    while set.len() >= MAX_PRUNED_OUTBOX_TAG16S {
        if let Some(first) = set.iter().next().cloned() {
            set.remove(&first);
        } else {
            break;
        }
    }
    set.insert(tag16_hex);
}

/// Extracted identity and reply-sync configuration required to seal and queue Post messages.
pub(crate) struct PostSigningContext {
    pub identity: UserIdentity,
    pub sync_ctx: SyncIdentityContext,
    pub own_reply_syncs: Vec<FrontendSyncDescriptor>,
}

/// Loads the encrypted Post outbox/inbox state via an already-locked `AppService`, falling back to default only on `StorageError::NotFound`.
pub(crate) fn load_post_state_with_service(
    service: &mut human_money_core::app_service::AppService,
    password: Option<&str>,
) -> Result<StoredPostState, FrontendError> {
    load_store_or_default(service, STORE_POST_STATE, password).map_err(FrontendError::from)
}

/// Persists `StoredPostState` and synchronizes the active profile cache.
pub(crate) fn save_post_state_with_service(
    state: &AppState,
    service: &mut human_money_core::app_service::AppService,
    post_state: &StoredPostState,
    password: Option<&str>,
) -> Result<(), FrontendError> {
    save_store(service, STORE_POST_STATE, post_state, password).map_err(FrontendError::from)?;
    state.write_cache_slot_for_service(service, |c| &mut c.post_state, Some(post_state.clone()));
    Ok(())
}

/// Atomically persists `StoredPostState` at inbox consumption sites and reconciles
/// dependent `STORE_APP_NOTICES` entries 1-way (`STORE_POST_STATE` -> `STORE_APP_NOTICES`).
pub(crate) fn commit_post_state_and_reconcile_notices(
    state: &AppState,
    service: &mut human_money_core::app_service::AppService,
    post_state: &StoredPostState,
    password: Option<&str>,
) -> Result<(), FrontendError> {
    save_post_state_with_service(state, service, post_state, password)?;
    state.reconcile_app_notices_with_post_state(service, post_state, password)?;
    state.wake_sync_coordinator(crate::state::SyncWakeRequest {
        deferred_backup: true,
        ..Default::default()
    });
    Ok(())
}

/// Loads `StoredPostPollCache` (`StorageTier::Cache`), falling back to default on `StorageError::NotFound`.
pub(crate) fn load_post_poll_cache_with_service(
    service: &mut human_money_core::app_service::AppService,
    password: Option<&str>,
) -> Result<StoredPostPollCache, FrontendError> {
    load_store_or_default(service, STORE_POST_POLL_CACHE, password).map_err(FrontendError::from)
}

/// Persists `StoredPostPollCache` (`StorageTier::Cache`) and synchronizes the active profile cache.
pub(crate) fn save_post_poll_cache_with_service(
    state: &AppState,
    service: &mut human_money_core::app_service::AppService,
    poll_cache: &StoredPostPollCache,
    password: Option<&str>,
) -> Result<(), FrontendError> {
    save_store(service, STORE_POST_POLL_CACHE, poll_cache, password)
        .map_err(FrontendError::from)?;
    state.write_cache_slot_for_service(
        service,
        |c| &mut c.post_poll_cache,
        Some(poll_cache.clone()),
    );
    Ok(())
}

/// 3-way merges `StoredPostPollCache` relative to `baseline` into `working`.
pub(crate) fn merge_post_poll_cache_3way(
    baseline: &StoredPostPollCache,
    working: &mut StoredPostPollCache,
    latest: &StoredPostPollCache,
) {
    // Exhaustiveness guard: keep every field of StoredPostPollCache merged here.
    let StoredPostPollCache {
        slot_etags_by_write_url: _,
        read_index_etags: _,
        read_index_last_modified: _,
        read_slot_etags: _,
        last_senders_fingerprint: _,
        last_poll_at: _,
        post_acl_hash_by_write_url: _,
        peer_post_salt_cache: _,
        inbox_etags_by_write_url: _,
        club_slot_discovery: _,
    } = baseline;
    if latest == baseline {
        return;
    }
    merge_btree_map_3way(
        &baseline.slot_etags_by_write_url,
        &mut working.slot_etags_by_write_url,
        &latest.slot_etags_by_write_url,
    );
    merge_btree_map_3way(
        &baseline.read_index_etags,
        &mut working.read_index_etags,
        &latest.read_index_etags,
    );
    merge_btree_map_3way(
        &baseline.read_index_last_modified,
        &mut working.read_index_last_modified,
        &latest.read_index_last_modified,
    );
    merge_btree_map_3way(
        &baseline.read_slot_etags,
        &mut working.read_slot_etags,
        &latest.read_slot_etags,
    );
    if working.last_senders_fingerprint == baseline.last_senders_fingerprint
        && latest.last_senders_fingerprint != baseline.last_senders_fingerprint
    {
        working.last_senders_fingerprint = latest.last_senders_fingerprint.clone();
    }
    working.last_poll_at = match (working.last_poll_at, latest.last_poll_at) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    };
    merge_btree_map_3way(
        &baseline.post_acl_hash_by_write_url,
        &mut working.post_acl_hash_by_write_url,
        &latest.post_acl_hash_by_write_url,
    );
    merge_btree_map_3way(
        &baseline.peer_post_salt_cache,
        &mut working.peer_post_salt_cache,
        &latest.peer_post_salt_cache,
    );
    merge_btree_map_3way(
        &baseline.inbox_etags_by_write_url,
        &mut working.inbox_etags_by_write_url,
        &latest.inbox_etags_by_write_url,
    );
    merge_btree_map_3way(
        &baseline.club_slot_discovery,
        &mut working.club_slot_discovery,
        &latest.club_slot_discovery,
    );
}

/// Atomically merges `StoredPostPollCache` (`StorageTier::Cache`) relative to `baseline` and persists it.
pub(crate) fn merge_and_save_post_poll_cache(
    state: &AppState,
    session: &SessionToken,
    baseline: &StoredPostPollCache,
    working: &mut StoredPostPollCache,
    password: Option<&str>,
) -> Result<(), FrontendError> {
    state.with_session_required(
        session,
        "Active wallet session changed before post poll cache could be saved",
        |service| {
            let latest = load_post_poll_cache_with_service(service, password)?;
            merge_post_poll_cache_3way(baseline, working, &latest);
            save_post_poll_cache_with_service(state, service, working, password)
        },
    )
}

/// Reads `StoredPostState` for read-only views (using the session cache when `session_timeout_seconds == 0`).
pub(crate) fn load_post_state_read_only_for_session(
    state: &AppState,
    session: &SessionToken,
    password: Option<&str>,
) -> Result<StoredPostState, FrontendError> {
    state.with_session_required(
        session,
        "Active wallet session changed before post state could be loaded",
        |service| {
            if password.is_none() && !service.is_session_active() {
                if let Some(cached) = state.read_cache_slot_for_service(service, |c| &c.post_state)
                {
                    return Ok(cached);
                }
            }
            let loaded = load_post_state_with_service(service, password)?;
            state.write_cache_slot_for_service(
                service,
                |c| &mut c.post_state,
                Some(loaded.clone()),
            );
            Ok(loaded)
        },
    )
}

/// Loads the encrypted Post outbox/inbox state only if `session` is still active.
pub(crate) fn load_post_state_for_session(
    state: &AppState,
    session: &SessionToken,
    password: Option<&str>,
) -> Result<StoredPostState, FrontendError> {
    state.with_session_required(
        session,
        "Active wallet session changed before post state could be loaded",
        |service| {
            let loaded = load_post_state_with_service(service, password)?;
            state.write_cache_slot_for_service(
                service,
                |c| &mut c.post_state,
                Some(loaded.clone()),
            );
            Ok(loaded)
        },
    )
}

/// Loads the encrypted Post outbox/inbox state, falling back to default only on `StorageError::NotFound`.
#[cfg(test)]
pub(crate) fn load_post_state(
    state: &AppState,
    password: Option<&str>,
) -> Result<StoredPostState, FrontendError> {
    let mut service = state.service.lock().unwrap();
    load_post_state_with_service(&mut service, password)
}

fn merge_vec_by_id<T: Clone, F: Fn(&T) -> String>(
    baseline: &[T],
    working: &mut Vec<T>,
    latest: &[T],
    id_fn: F,
) {
    let base_ids: std::collections::HashSet<String> = baseline.iter().map(&id_fn).collect();
    let latest_ids: std::collections::HashSet<String> = latest.iter().map(&id_fn).collect();

    // Respect concurrent removals of items that existed in the baseline snapshot.
    working.retain(|item| {
        let id = id_fn(item);
        !base_ids.contains(&id) || latest_ids.contains(&id)
    });

    let working_ids: std::collections::HashSet<String> = working.iter().map(&id_fn).collect();

    for item in latest {
        let id = id_fn(item);
        if !base_ids.contains(&id) && !working_ids.contains(&id) {
            working.push(item.clone());
        }
    }
}

fn merge_string_set_3way(
    baseline: &std::collections::BTreeSet<String>,
    working: &mut std::collections::BTreeSet<String>,
    latest: &std::collections::BTreeSet<String>,
) {
    for k in baseline {
        if !latest.contains(k) {
            working.remove(k);
        }
    }
    for k in latest {
        if !baseline.contains(k) {
            working.insert(k.clone());
        }
    }
}

fn merge_threads_3way(
    baseline: &[crate::models::FrontendMessageThread],
    working: &mut Vec<crate::models::FrontendMessageThread>,
    latest: &[crate::models::FrontendMessageThread],
) {
    let base_ids: std::collections::HashSet<&str> =
        baseline.iter().map(|t| t.thread_id.as_str()).collect();
    let latest_ids: std::collections::HashSet<&str> =
        latest.iter().map(|t| t.thread_id.as_str()).collect();

    working.retain(|item| {
        !base_ids.contains(item.thread_id.as_str()) || latest_ids.contains(item.thread_id.as_str())
    });

    for latest_item in latest {
        if let Some(w_item) = working
            .iter_mut()
            .find(|t| t.thread_id == latest_item.thread_id)
        {
            let base_opt = baseline
                .iter()
                .find(|t| t.thread_id == latest_item.thread_id);
            let working_added_msgs =
                w_item.messages.len() > base_opt.map_or(0, |b| b.messages.len());
            let mut existing_msg_ids: std::collections::HashSet<String> =
                w_item.messages.iter().map(|m| m.msg_id.clone()).collect();
            let mut added_msg = false;
            for msg in &latest_item.messages {
                if w_item.messages.len() >= humoco_market::MAX_MESSAGES_PER_THREAD {
                    break;
                }
                if existing_msg_ids.insert(msg.msg_id.clone()) {
                    w_item.messages.push(msg.clone());
                    added_msg = true;
                }
            }
            if added_msg {
                w_item.messages.sort_by_key(|m| m.created_at);
            }
            w_item.updated_at = w_item.updated_at.max(latest_item.updated_at);
            if base_opt.is_none_or(|b| b.reply_syncs == w_item.reply_syncs)
                && base_opt.is_none_or(|b| b.reply_syncs != latest_item.reply_syncs)
            {
                w_item.reply_syncs = latest_item.reply_syncs.clone();
            }
            if (added_msg && latest_item.unread) || (working_added_msgs && w_item.unread) {
                w_item.unread = true;
            } else if base_opt.is_some_and(|b| b.unread == w_item.unread) {
                w_item.unread = latest_item.unread;
            }
        } else if !base_ids.contains(latest_item.thread_id.as_str())
            && working.len() < humoco_market::MAX_STORED_THREADS
        {
            working.push(latest_item.clone());
        }
    }
}

/// Loads the latest on-disk `StoredPostState` and 3-way merges any concurrent
/// modifications relative to `baseline` into `working` without persisting yet.
pub(crate) fn merge_post_state_with_service(
    service: &mut human_money_core::app_service::AppService,
    baseline: &StoredPostState,
    working: &mut StoredPostState,
    password: Option<&str>,
) -> Result<(), FrontendError> {
    // Exhaustiveness guard: keep every field of StoredPostState merged here.
    let StoredPostState {
        outbox_entries: _,
        processed_msg_ids: _,
        pending_sign_requests: _,
        pending_wot_handshakes: _,
        pending_payment_requests: _,
        pending_wot_packages_by_msg_id: _,
        message_threads: _,
        unsupported_messages: _,
        pending_tolerance_payments: _,
        message_rate_tracker: _,
        outbox_rotation_tick: _,
        replied_sign_request_ids: _,
        pruned_outbox_tag16s: _,
        post_inbox_salt: _,
        post_open_tokens: _,
        post_open_token_created_at: _,
        post_open_token_last_rotated_at: _,
        muted_post_senders: _,
        non_contact_auto_accept_log: _,
        announced_own_syncs_hash_by_did: _,
        accepted_postbox_notice_at_by_did: _,
    } = baseline;
    let latest: StoredPostState =
        load_store_or_default(service, STORE_POST_STATE, password).map_err(FrontendError::from)?;

    if &latest != baseline {
        merge_vec_by_id(
            &baseline.outbox_entries,
            &mut working.outbox_entries,
            &latest.outbox_entries,
            |e| e.tag16_hex.clone(),
        );
        for entry in &mut working.outbox_entries {
            if let Some(latest_entry) = latest
                .outbox_entries
                .iter()
                .find(|l| l.tag16_hex == entry.tag16_hex)
            {
                let base_entry = baseline
                    .outbox_entries
                    .iter()
                    .find(|b| b.tag16_hex == entry.tag16_hex);
                entry.deposited_server_count = entry
                    .deposited_server_count
                    .max(latest_entry.deposited_server_count);
                let working_changed_attempt =
                    base_entry.is_some_and(|b| b.last_attempt_at != entry.last_attempt_at);
                let latest_changed_attempt =
                    base_entry.is_some_and(|b| b.last_attempt_at != latest_entry.last_attempt_at);
                if !working_changed_attempt {
                    if latest_changed_attempt {
                        entry.last_attempt_at = latest_entry.last_attempt_at;
                    } else if base_entry.is_none() {
                        entry.last_attempt_at =
                            match (entry.last_attempt_at, latest_entry.last_attempt_at) {
                                (Some(a), Some(b)) => Some(a.max(b)),
                                (a, b) => a.or(b),
                            };
                    }
                }
                entry.voucher_deadline_at =
                    entry.voucher_deadline_at.or(latest_entry.voucher_deadline_at);
                entry.manual_received_confirmed_at = match (
                    entry.manual_received_confirmed_at,
                    latest_entry.manual_received_confirmed_at,
                ) {
                    (Some(a), Some(b)) => Some(a.min(b)),
                    (a, b) => a.or(b),
                };
                entry.reminded_7d_at = entry.reminded_7d_at.or(latest_entry.reminded_7d_at);
                entry.reminded_335d_at = entry.reminded_335d_at.or(latest_entry.reminded_335d_at);
            }
        }
        let cleanup_now_secs = service.conservative_cleanup_now_secs();
        if let Some(cleanup_now) = cleanup_now_secs {
            prune_expired_processed_msg_ids(&mut working.processed_msg_ids, cleanup_now);
        }
        merge_btree_map_3way(
            &baseline.processed_msg_ids,
            &mut working.processed_msg_ids,
            &latest.processed_msg_ids,
        );
        if let Some(cleanup_now) = cleanup_now_secs {
            prune_expired_processed_msg_ids(&mut working.processed_msg_ids, cleanup_now);
        }
        merge_vec_by_id(
            &baseline.pending_sign_requests,
            &mut working.pending_sign_requests,
            &latest.pending_sign_requests,
            |r| scoped_processed_msg_key(&r.sender_did, &r.msg_id),
        );
        merge_vec_by_id(
            &baseline.pending_wot_handshakes,
            &mut working.pending_wot_handshakes,
            &latest.pending_wot_handshakes,
            |h| scoped_processed_msg_key(&h.sender_did, &h.msg_id),
        );
        merge_vec_by_id(
            &baseline.pending_payment_requests,
            &mut working.pending_payment_requests,
            &latest.pending_payment_requests,
            |p| scoped_processed_msg_key(&p.sender_did, &p.msg_id),
        );
        merge_btree_map_3way(
            &baseline.pending_wot_packages_by_msg_id,
            &mut working.pending_wot_packages_by_msg_id,
            &latest.pending_wot_packages_by_msg_id,
        );
        merge_threads_3way(
            &baseline.message_threads,
            &mut working.message_threads,
            &latest.message_threads,
        );
        merge_vec_by_id(
            &baseline.unsupported_messages,
            &mut working.unsupported_messages,
            &latest.unsupported_messages,
            |u| scoped_processed_msg_key(&u.sender_did, &u.msg_id),
        );
        merge_vec_by_id(
            &baseline.pending_tolerance_payments,
            &mut working.pending_tolerance_payments,
            &latest.pending_tolerance_payments,
            |p| scoped_processed_msg_key(&p.sender_did, &p.msg_id),
        );
        {
            let base_map = &baseline.message_rate_tracker.threads;
            let latest_map = &latest.message_rate_tracker.threads;
            let mut keys: std::collections::HashSet<String> = base_map.keys().cloned().collect();
            keys.extend(working.message_rate_tracker.threads.keys().cloned());
            keys.extend(latest_map.keys().cloned());
            let empty = std::collections::BTreeSet::new();
            for k in keys {
                let b_set = base_map.get(&k).unwrap_or(&empty);
                let l_set = latest_map.get(&k).unwrap_or(&empty);
                let w_set = working
                    .message_rate_tracker
                    .threads
                    .entry(k.clone())
                    .or_default();
                merge_string_set_3way(b_set, w_set, l_set);
                if w_set.is_empty() {
                    working.message_rate_tracker.threads.remove(&k);
                }
            }
        }
        working.outbox_rotation_tick = working
            .outbox_rotation_tick
            .max(latest.outbox_rotation_tick);
        merge_string_set_3way(
            &baseline.replied_sign_request_ids,
            &mut working.replied_sign_request_ids,
            &latest.replied_sign_request_ids,
        );
        merge_string_set_3way(
            &baseline.pruned_outbox_tag16s,
            &mut working.pruned_outbox_tag16s,
            &latest.pruned_outbox_tag16s,
        );
        while working.pruned_outbox_tag16s.len() > MAX_PRUNED_OUTBOX_TAG16S {
            if let Some(first) = working.pruned_outbox_tag16s.iter().next().cloned() {
                working.pruned_outbox_tag16s.remove(&first);
            } else {
                break;
            }
        }
        if (working.post_inbox_salt == baseline.post_inbox_salt
            && latest.post_inbox_salt != baseline.post_inbox_salt)
            || working.post_inbox_salt.is_none()
        {
            working.post_inbox_salt = latest.post_inbox_salt;
        }
        if (working.post_open_tokens == baseline.post_open_tokens
            && latest.post_open_tokens != baseline.post_open_tokens)
            || working.post_open_tokens.is_empty()
        {
            working.post_open_tokens = latest.post_open_tokens.clone();
        }
        while working.post_open_tokens.len() > MAX_POST_OPEN_TOKENS {
            working.post_open_tokens.remove(0);
        }
        if (working.post_open_token_created_at == baseline.post_open_token_created_at
            && latest.post_open_token_created_at != baseline.post_open_token_created_at)
            || working.post_open_token_created_at.is_none()
        {
            working.post_open_token_created_at = latest.post_open_token_created_at;
        }
        working.post_open_token_last_rotated_at = match (
            working.post_open_token_last_rotated_at,
            latest.post_open_token_last_rotated_at,
        ) {
            (Some(w), Some(l)) => Some(w.max(l)),
            (w, l) => w.or(l),
        };
        merge_vec_by_id(
            &baseline.muted_post_senders,
            &mut working.muted_post_senders,
            &latest.muted_post_senders,
            |did| crate::state::canonicalize_did(did).unwrap_or_else(|_| did.trim().to_string()),
        );
        if working.muted_post_senders.len() > MAX_MUTED_POST_SENDERS {
            working.muted_post_senders.truncate(MAX_MUTED_POST_SENDERS);
        }
        {
            let mut keys: std::collections::HashSet<String> = baseline
                .non_contact_auto_accept_log
                .keys()
                .cloned()
                .collect();
            keys.extend(working.non_contact_auto_accept_log.keys().cloned());
            keys.extend(latest.non_contact_auto_accept_log.keys().cloned());
            for k in keys {
                let mut combined = working
                    .non_contact_auto_accept_log
                    .get(&k)
                    .cloned()
                    .unwrap_or_default();
                if let Some(l_ts) = latest.non_contact_auto_accept_log.get(&k) {
                    combined.extend(l_ts.iter().copied());
                }
                if let Some(now) = cleanup_now_secs {
                    let cutoff = now.saturating_sub(NON_CONTACT_ANTI_DUST_WINDOW_SECS);
                    combined.retain(|ts| *ts > cutoff);
                }
                combined.sort_unstable();
                combined.dedup();
                if combined.is_empty() {
                    working.non_contact_auto_accept_log.remove(&k);
                } else {
                    working.non_contact_auto_accept_log.insert(k, combined);
                }
            }
        }
        merge_btree_map_3way(
            &baseline.announced_own_syncs_hash_by_did,
            &mut working.announced_own_syncs_hash_by_did,
            &latest.announced_own_syncs_hash_by_did,
        );
        {
            let mut notice_keys: std::collections::HashSet<String> = baseline
                .accepted_postbox_notice_at_by_did
                .keys()
                .cloned()
                .collect();
            notice_keys.extend(working.accepted_postbox_notice_at_by_did.keys().cloned());
            notice_keys.extend(latest.accepted_postbox_notice_at_by_did.keys().cloned());
            for k in notice_keys {
                let w_val = working.accepted_postbox_notice_at_by_did.get(&k).copied();
                let l_val = latest.accepted_postbox_notice_at_by_did.get(&k).copied();
                let b_val = baseline.accepted_postbox_notice_at_by_did.get(&k).copied();
                let merged = match (b_val, w_val, l_val) {
                    (Some(_), None, _) | (Some(_), _, None) => None,
                    (_, Some(w), Some(l)) => Some(w.max(l)),
                    (_, w, l) => w.or(l),
                };
                if let Some(ts) = merged {
                    working.accepted_postbox_notice_at_by_did.insert(k, ts);
                } else {
                    working.accepted_postbox_notice_at_by_did.remove(&k);
                }
            }
        }
    }
    Ok(())
}

/// Atomically loads the latest on-disk `StoredPostState` for `session`, 3-way merges any
/// concurrent modifications relative to `baseline` into `working`, and persists `working`.
pub(crate) fn merge_and_save_post_state(
    state: &AppState,
    session: &SessionToken,
    baseline: &StoredPostState,
    working: &mut StoredPostState,
    password: Option<&str>,
) -> Result<(), FrontendError> {
    let res = state.with_session_required(
        session,
        "Active wallet session changed before post state could be saved",
        |service| {
            merge_post_state_with_service(service, baseline, working, password)?;
            save_post_state_with_service(state, service, working, password)
        },
    );
    if res.is_ok() {
        state.wake_sync_coordinator(crate::state::SyncWakeRequest {
            deferred_backup: true,
            ..Default::default()
        });
    }
    res
}

/// Persists the encrypted Post outbox/inbox state directly (test helper).
#[cfg(test)]
pub(crate) fn save_post_state(
    state: &AppState,
    post_state: &StoredPostState,
    password: Option<&str>,
) -> Result<(), FrontendError> {
    let mut service = state.service.lock().unwrap();
    save_post_state_with_service(state, &mut service, post_state, password)
}

/// Collects up to 3 active own `"post"` server targets in canonical priority order
/// (`Own > Contact > Public`, respecting custom priority and paused syncs).
/// Intended ONLY for own server writes/polls; outbound `reply_drops` MUST use `collect_own_reply_syncs`.
pub(crate) fn collect_own_post_server_targets(
    security_policy: &SecurityPolicy,
    own_sync: Option<&FrontendSyncDescriptor>,
) -> Vec<FrontendSyncDescriptor> {
    crate::services::sync_endpoints::resolve_active_prioritized_sync_descriptors(
        security_policy,
        own_sync,
        &[],
        Some("post"),
        Some(humoco_market::MAX_CARD_DROPS),
    )
}

/// Collects up to 3 active own `"post"` reply descriptors and ALWAYS resolves each entry's
/// 64-hex `slot_id` (including private/own servers whose stored descriptor omits `slot_id`).
pub(crate) fn collect_own_reply_syncs(
    sync_ctx: &SyncIdentityContext,
    security_policy: &SecurityPolicy,
    own_sync: Option<&FrontendSyncDescriptor>,
) -> Vec<FrontendSyncDescriptor> {
    let mut syncs = collect_own_post_server_targets(security_policy, own_sync);
    attach_own_slot_ids_fe(sync_ctx, &mut syncs);
    syncs
}

/// Ensures `post_state` has a 16-byte `post_inbox_salt` and at least one 16-byte `open_token`
/// persisted in `StoredPostState` (`StorageTier::Sealed`). Returns `true` if modified.
pub(crate) fn ensure_post_inbox_keys(post_state: &mut StoredPostState) -> bool {
    let mut changed = false;
    if post_state.post_inbox_salt.is_none() {
        let mut salt = [0u8; 16];
        rand::rngs::OsRng.fill_bytes(&mut salt);
        post_state.post_inbox_salt = Some(salt);
        changed = true;
    }
    if post_state.post_open_tokens.is_empty() {
        let mut token = [0u8; 16];
        rand::rngs::OsRng.fill_bytes(&mut token);
        post_state.post_open_tokens.push(token);
        post_state.post_open_token_created_at = Some(crate::sync_client::current_unix_timestamp());
        changed = true;
    }
    while post_state.post_open_tokens.len() > MAX_POST_OPEN_TOKENS {
        post_state.post_open_tokens.remove(0);
        changed = true;
    }
    changed
}

/// Populates explicit derived `slot_id` (64-hex public or stealth slot key) on outbound descriptors
/// that do not yet carry a resolved 64-hex slot key.
pub(crate) fn attach_own_slot_ids_drop(
    sync_ctx: &SyncIdentityContext,
    drops: &mut [humoco_market::DropDescriptor],
) {
    for desc in drops.iter_mut() {
        let already_hex64 = desc
            .slot_id
            .as_deref()
            .map(str::trim)
            .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()));
        if already_hex64 {
            continue;
        }
        if let Ok(slot_hex) = DropChannelSigner::from_identity(sync_ctx, desc).derive_slot_pubkey()
        {
            desc.slot_id = Some(slot_hex);
        }
    }
}

/// Populates explicit derived `slot_id` (64-hex public or stealth slot key) on outbound
/// `FrontendSyncDescriptor`s that do not yet carry a resolved 64-hex slot key.
pub(crate) fn attach_own_slot_ids_fe(
    sync_ctx: &SyncIdentityContext,
    syncs: &mut [FrontendSyncDescriptor],
) {
    for fe in syncs.iter_mut() {
        let already_hex64 = fe
            .slot_id
            .as_deref()
            .map(str::trim)
            .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()));
        if already_hex64 {
            continue;
        }
        let market_desc: humoco_market::DropDescriptor = fe.clone().into();
        if let Ok(slot_hex) =
            DropChannelSigner::from_identity(sync_ctx, &market_desc).derive_slot_pubkey()
        {
            fe.slot_id = Some(slot_hex);
        }
    }
}

/// Builds a `DropChannelSigner`-backed signing closure for `sync_client::post_api` calls.
pub(crate) fn make_post_drop_signer<'a>(
    sync_ctx: &'a SyncIdentityContext,
    drop_desc: &'a humoco_market::DropDescriptor,
) -> impl FnMut(
    &str,
    &str,
    &[u8],
) -> Result<humoco_market::SignedDropHeaders, crate::sync_client::SyncClientError>
       + 'a {
    move |method, channel, payload| {
        DropChannelSigner::from_identity(sync_ctx, drop_desc)
            .sign_request(
                method,
                channel,
                crate::sync_client::current_unix_timestamp(),
                &crate::sync_client::generate_sync_nonce(),
                payload,
            )
            .map_err(crate::sync_client::SyncClientError::LocalValidation)
    }
}

#[derive(Debug, Clone)]
pub(crate) struct PostAclSnapshot {
    pub salt: [u8; 16],
    pub ticket_hashes: Vec<[u8; 16]>,
    pub open_token_hashes: Vec<[u8; 16]>,
    pub acl_hash_hex: String,
}

fn push_acl_candidate(
    out: &mut Vec<String>,
    seen: &mut std::collections::HashSet<String>,
    muted: &std::collections::HashSet<String>,
    own_can: &str,
    raw_did: &str,
) {
    if out.len() >= MAX_POST_ACL_TICKETS {
        return;
    }
    let can =
        crate::state::canonicalize_did(raw_did).unwrap_or_else(|_| raw_did.trim().to_string());
    if can.is_empty() || can == own_can || muted.contains(&can) || seen.contains(&can) {
        return;
    }
    if ValidatedUserId::parse(&can).is_ok() {
        seen.insert(can.clone());
        out.push(can);
    }
}

/// Builds the lexicographically sorted 16-byte ticket-hash snapshot + open-token hashes for `PUT ?post_acl`.
pub(crate) fn build_post_acl_snapshot(
    state: &AppState,
    service: &mut human_money_core::app_service::AppService,
    post_state: &mut StoredPostState,
    password: Option<&str>,
) -> Result<PostAclSnapshot, FrontendError> {
    let keys_created = ensure_post_inbox_keys(post_state);
    if keys_created {
        save_post_state_with_service(state, service, post_state, password)?;
    }
    let salt = post_state
        .post_inbox_salt
        .ok_or_else(|| FrontendError::from("Missing post_inbox_salt".to_string()))?;

    let sync_ctx = SyncIdentityContext::from_service(service, password)?;
    let own_can = crate::state::canonicalize_did(&sync_ctx.my_did)
        .unwrap_or_else(|_| sync_ctx.my_did.clone());
    let muted: std::collections::HashSet<String> = post_state
        .muted_post_senders
        .iter()
        .map(|d| crate::state::canonicalize_did(d).unwrap_or_else(|_| d.trim().to_string()))
        .collect();

    let mut eligible_dids: Vec<String> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();

    // 1. Direct contacts, active message threads, and open outbox recipients.
    if let Ok(contacts) = state.load_contacts(service, password) {
        for c in contacts {
            push_acl_candidate(&mut eligible_dids, &mut seen, &muted, &own_can, &c.did);
        }
    }
    for t in &post_state.message_threads {
        push_acl_candidate(
            &mut eligible_dids,
            &mut seen,
            &muted,
            &own_can,
            &t.counterparty_did,
        );
    }
    for e in &post_state.outbox_entries {
        push_acl_candidate(
            &mut eligible_dids,
            &mut seen,
            &muted,
            &own_can,
            &e.recipient_did,
        );
    }

    // 2. Reachable 1..=3 hop peers in WoT (sorted by minimum hop distance).
    if let Ok(reg) = state.get_or_load_wot_register(service, password) {
        let graph = reg.get_or_build_graph_cache();
        let mut hop_visited = vec![false; graph.id_to_did.len()];
        let mut queue = std::collections::VecDeque::new();
        if !hop_visited.is_empty() {
            hop_visited[0] = true;
            queue.push_back((0u32, 0u8));
        }
        while let Some((node_idx, dist)) = queue.pop_front() {
            if eligible_dids.len() >= MAX_POST_ACL_TICKETS {
                break;
            }
            if dist >= 3 {
                continue;
            }
            if let Some(edges) = graph.outgoing.get(node_idx as usize) {
                for edge in edges {
                    if edge.level == 0 {
                        continue;
                    }
                    let next_idx = edge.to as usize;
                    if next_idx < hop_visited.len() && !hop_visited[next_idx] {
                        hop_visited[next_idx] = true;
                        let next_dist = dist + 1;
                        push_acl_candidate(
                            &mut eligible_dids,
                            &mut seen,
                            &muted,
                            &own_can,
                            &graph.id_to_did[next_idx],
                        );
                        queue.push_back((edge.to, next_dist));
                    }
                }
            }
        }
    }

    // 3. Cached market cards (<= 3 hops).
    if let Ok(Some(cards)) =
        load_store_opt::<humoco_market::CardStore>(service, STORE_MARKET_CARDS, password)
    {
        for sc in cards.cards.values() {
            if sc.hops <= 3 {
                push_acl_candidate(
                    &mut eligible_dids,
                    &mut seen,
                    &muted,
                    &own_can,
                    &sc.card.payload.did,
                );
            }
        }
    }

    // 4. Issuers & recent counterparties from vouchers in the wallet.
    let _ = service.with_wallet(|w| {
        for instance in w.voucher_store.vouchers.values() {
            if eligible_dids.len() >= MAX_POST_ACL_TICKETS {
                break;
            }
            if let Some(ref cid) = instance.voucher.creator_profile.id {
                push_acl_candidate(&mut eligible_dids, &mut seen, &muted, &own_can, cid);
            }
            for tx in &instance.voucher.transactions {
                if eligible_dids.len() >= MAX_POST_ACL_TICKETS {
                    break;
                }
                if let Some(ref sid) = tx.sender_id {
                    push_acl_candidate(&mut eligible_dids, &mut seen, &muted, &own_can, sid);
                }
                if !tx.recipient_id.is_empty() {
                    push_acl_candidate(
                        &mut eligible_dids,
                        &mut seen,
                        &muted,
                        &own_can,
                        &tx.recipient_id,
                    );
                }
            }
        }
    });

    let mut ticket_hashes: Vec<[u8; 16]> = Vec::with_capacity(eligible_dids.len());
    for did in eligible_dids {
        if let Ok(validated) = ValidatedUserId::parse(&did) {
            if let Ok(raw_ticket) =
                derive_personal_post_ticket(&sync_ctx.my_ed_sk, validated.public_key(), &salt)
            {
                ticket_hashes.push(hash_post_ticket_16(&raw_ticket));
            }
        }
    }
    ticket_hashes.sort_unstable();
    ticket_hashes.dedup();
    if ticket_hashes.len() > MAX_POST_ACL_TICKETS {
        ticket_hashes.truncate(MAX_POST_ACL_TICKETS);
    }

    let mut open_token_hashes: Vec<[u8; 16]> = post_state
        .post_open_tokens
        .iter()
        .take(MAX_POST_OPEN_TOKENS)
        .map(|tok| hash_post_ticket_16(tok))
        .collect();
    open_token_hashes.sort_unstable();
    open_token_hashes.dedup();

    let canonical_body =
        crate::sync_client::serialize_post_acl_body(&salt, &ticket_hashes, &open_token_hashes)
            .map_err(|e| FrontendError::from(e.to_string()))?;
    let acl_hash_hex = hex::encode(Sha256::digest(canonical_body.as_bytes()));

    Ok(PostAclSnapshot {
        salt,
        ticket_hashes,
        open_token_hashes,
        acl_hash_hex,
    })
}

pub(crate) struct PostAclSyncOutcome {
    pub uploaded_count: usize,
    pub errors: Vec<String>,
}

/// Diff-checks and uploads `PUT ?post_acl` to all active writable own `"post"` servers,
/// returning both how many servers were actually updated and any per-server errors.
pub(crate) async fn sync_post_acl_to_own_servers_with_outcome(
    client: &reqwest::Client,
    state: &AppState,
    session: &SessionToken,
    post_state: &mut StoredPostState,
    force: bool,
    password: Option<&str>,
) -> PostAclSyncOutcome {
    let prep = state.with_session_required(
        session,
        "Active wallet session changed before post ACL could be prepared",
        |service| {
            let sync_ctx = SyncIdentityContext::from_service(service, password)?;
            let security_policy = state
                .get_or_load_security_policy(service, password)
                .map_err(FrontendError::from)?;
            let own_sync_fe =
                crate::services::common::load_active_own_sync_descriptor(state, service, password);
            let targets = collect_own_post_server_targets(&security_policy, own_sync_fe.as_ref());
            let snapshot = build_post_acl_snapshot(state, service, post_state, password)?;
            let poll_cache = load_post_poll_cache_with_service(service, password)?;
            Ok((sync_ctx, targets, snapshot, poll_cache))
        },
    );

    let (sync_ctx, targets, snapshot, baseline_cache) = match prep {
        Ok(v) => v,
        Err(e) => {
            return PostAclSyncOutcome {
                uploaded_count: 0,
                errors: vec![e.message],
            };
        }
    };

    if targets.is_empty() {
        return PostAclSyncOutcome {
            uploaded_count: 0,
            errors: Vec::new(),
        };
    }

    let mut working_cache = baseline_cache.clone();
    let mut errors = Vec::new();
    let mut uploaded_count = 0usize;
    let mut any_cache_changed = false;

    for target_fe in targets {
        if !state.is_generation_current(session.generation) {
            break;
        }
        let norm_url = normalize_sync_url(&target_fe.write_url);
        if !force
            && working_cache
                .post_acl_hash_by_write_url
                .get(&norm_url)
                .is_some_and(|h| h == &snapshot.acl_hash_hex)
        {
            continue;
        }
        let market_desc: humoco_market::DropDescriptor = target_fe.into();
        let mut signer = make_post_drop_signer(&sync_ctx, &market_desc);
        match crate::sync_client::put_post_acl(
            client,
            &market_desc.write_url,
            &snapshot.salt,
            &snapshot.ticket_hashes,
            &snapshot.open_token_hashes,
            &mut signer,
        )
        .await
        {
            Ok(_) => {
                working_cache
                    .post_acl_hash_by_write_url
                    .insert(norm_url, snapshot.acl_hash_hex.clone());
                log::info!(
                    "Uploaded PoST ACL to {} (tickets={}, open_tokens={})",
                    format_log_host(&market_desc.write_url),
                    snapshot.ticket_hashes.len(),
                    snapshot.open_token_hashes.len()
                );
                uploaded_count += 1;
                any_cache_changed = true;
            }
            Err(e) => {
                errors.push(format!("Failed PUT ?post_acl on {}: {}", norm_url, e));
            }
        }
    }

    if any_cache_changed {
        let _ = merge_and_save_post_poll_cache(
            state,
            session,
            &baseline_cache,
            &mut working_cache,
            password,
        );
    }

    PostAclSyncOutcome {
        uploaded_count,
        errors,
    }
}

/// Diff-checks and uploads `PUT ?post_acl` to all active writable own `"post"` servers.
pub(crate) async fn sync_post_acl_to_own_servers(
    client: &reqwest::Client,
    state: &AppState,
    session: &SessionToken,
    post_state: &mut StoredPostState,
    force: bool,
    password: Option<&str>,
) -> Vec<String> {
    sync_post_acl_to_own_servers_with_outcome(client, state, session, post_state, force, password)
        .await
        .errors
}

/// Returns active open token (16 bytes) formatted as 22-char base64url if present.
pub(crate) fn current_post_open_token_b64(post_state: &StoredPostState) -> Option<String> {
    post_state
        .post_open_tokens
        .last()
        .map(humoco_market::encode_open_token_b64)
}

/// Loads identity, signing context, and own reply sync descriptors under `service -> security_policy`.
pub(crate) fn load_post_signing_context_for_service(
    state: &AppState,
    service: &mut human_money_core::app_service::AppService,
    password: Option<&str>,
) -> Result<PostSigningContext, FrontendError> {
    let identity = service
        .with_wallet_and_identity(|_w, id| id.clone())
        .map_err(FrontendError::from)?;
    let sync_ctx = SyncIdentityContext::from_service(service, password)?;
    let security_policy = state
        .get_or_load_security_policy(service, password)
        .map_err(FrontendError::from)?;
    let own_sync_fe =
        crate::services::common::load_active_own_sync_descriptor(state, service, password);
    let own_reply_syncs =
        collect_own_reply_syncs(&sync_ctx, &security_policy, own_sync_fe.as_ref());
    Ok(PostSigningContext {
        identity,
        sync_ctx,
        own_reply_syncs,
    })
}

/// Loads identity, signing context, and own reply sync descriptors only if `session` is still active.
pub(crate) fn load_post_signing_context_for_session(
    state: &AppState,
    session: &SessionToken,
    password: Option<&str>,
) -> Result<PostSigningContext, FrontendError> {
    state.with_session_required(
        session,
        "Active wallet session changed before post signing context could be loaded",
        |service| load_post_signing_context_for_service(state, service, password),
    )
}

/// Loads identity, signing context, and own reply sync descriptors (test helper).
#[cfg(test)]
pub(crate) fn load_post_signing_context(
    state: &AppState,
    password: Option<&str>,
) -> Result<PostSigningContext, FrontendError> {
    let mut service = state.service.lock().unwrap();
    load_post_signing_context_for_service(state, &mut service, password)
}

fn format_name_parts(
    first_name: Option<&str>,
    last_name: Option<&str>,
    organization: Option<&str>,
    community: Option<&str>,
) -> Option<String> {
    let first = first_name.unwrap_or("").trim();
    let last = last_name.unwrap_or("").trim();
    let full = format!("{} {}", first, last).trim().to_string();
    if !full.is_empty() {
        return Some(full);
    }
    let org = organization.unwrap_or("").trim();
    if !org.is_empty() {
        return Some(org.to_string());
    }
    let com = community.unwrap_or("").trim();
    if !com.is_empty() {
        return Some(com.to_string());
    }
    None
}

fn find_card_in_store<'a>(
    card_store: &'a humoco_market::CardStore,
    did: &str,
) -> Option<&'a humoco_market::StoredCard> {
    crate::state::find_card_in_store(card_store, did)
}

/// Batch counterparty resolver loaded once per session call to avoid N+1 disk decryption.
pub(crate) struct CounterpartyInfoResolver {
    contacts: Vec<crate::models::FrontendContact>,
    card_store: Option<humoco_market::CardStore>,
}

impl CounterpartyInfoResolver {
    pub(crate) fn load_for_session_read_only(
        state: &AppState,
        session: &SessionToken,
        password: Option<&str>,
    ) -> Result<Self, FrontendError> {
        state.with_session_required(
            session,
            "Active wallet session changed before counterparty metadata could be loaded",
            |service| {
                let can_decrypt_disk = password.is_some() || service.is_session_active();
                let contacts = if can_decrypt_disk {
                    state.load_contacts(service, password).unwrap_or_else(|e| {
                        warn!("Failed to load contacts in CounterpartyInfoResolver: {}", e);
                        Vec::new()
                    })
                } else if let Some(ab) = state.read_cache_slot_for_service(service, |c| &c.contacts)
                {
                    ab.contacts.into_values().collect()
                } else {
                    Vec::new()
                };

                let card_store = if can_decrypt_disk {
                    match load_store_opt(service, STORE_MARKET_CARDS, password) {
                        Ok(opt) => opt,
                        Err(e) => {
                            warn!(
                                "Failed to load CardStore in CounterpartyInfoResolver: {}",
                                e
                            );
                            None
                        }
                    }
                } else {
                    state.read_cache_slot_for_service(service, |c| &c.card_store)
                };
                Ok(Self {
                    contacts,
                    card_store,
                })
            },
        )
    }

    pub(crate) fn resolve(&self, did: &str) -> (Option<String>, Option<String>, bool) {
        let mut name: Option<String> = None;
        let mut picture_url: Option<String> = None;
        let mut is_contact = false;
        let trimmed = did.trim();

        if let Some(c) = self
            .contacts
            .iter()
            .find(|c| c.did.trim() == trimmed)
            .or_else(|| self.contacts.iter().find(|c| are_dids_equal(&c.did, did)))
        {
            is_contact = true;
            name = format_name_parts(
                c.profile.first_name.as_deref(),
                c.profile.last_name.as_deref(),
                c.profile.organization.as_deref(),
                c.profile.community.as_deref(),
            );
            picture_url = c
                .profile
                .picture_url
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
        }

        if !is_contact || name.is_none() || picture_url.is_none() {
            if let Some(ref card_store) = self.card_store {
                if let Some(stored) = find_card_in_store(card_store, trimmed) {
                    let card_prof = humoco_market::extract_public_profile(&stored.card);
                    if name.is_none() {
                        name = crate::state::format_public_profile_name(&card_prof);
                    }
                    if picture_url.is_none() {
                        picture_url = card_prof
                            .picture_url
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string);
                    }
                }
            }
        }

        (name, picture_url, is_contact)
    }
}

/// Resolves `(display_name, picture_url, is_contact)` for a DID across the
/// address book and local marketplace card store using an already-locked `AppService`.
pub(crate) fn resolve_counterparty_info_with_service(
    state: &AppState,
    service: &mut human_money_core::app_service::AppService,
    did: &str,
    password: Option<&str>,
) -> (Option<String>, Option<String>, bool) {
    let mut name: Option<String> = None;
    let mut picture_url: Option<String> = None;
    let mut is_contact = false;
    let trimmed = did.trim();

    if let Ok(contacts) = state.load_contacts(service, password) {
        if let Some(c) = contacts
            .iter()
            .find(|c| c.did.trim() == trimmed)
            .or_else(|| contacts.iter().find(|c| are_dids_equal(&c.did, did)))
        {
            is_contact = true;
            name = format_name_parts(
                c.profile.first_name.as_deref(),
                c.profile.last_name.as_deref(),
                c.profile.organization.as_deref(),
                c.profile.community.as_deref(),
            );
            picture_url = c
                .profile
                .picture_url
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
        }
    }

    if !is_contact || name.is_none() || picture_url.is_none() {
        match load_store_opt(service, STORE_MARKET_CARDS, password) {
            Ok(Some(card_store)) => {
                if let Some(stored) = find_card_in_store(&card_store, trimmed) {
                    let card_prof = humoco_market::extract_public_profile(&stored.card);
                    if name.is_none() {
                        name = crate::state::format_public_profile_name(&card_prof);
                    }
                    if picture_url.is_none() {
                        picture_url = card_prof
                            .picture_url
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string);
                    }
                }
            }
            Ok(None) => {}
            Err(e) => {
                log::warn!(
                    "Failed to load CardStore in resolve_counterparty_info: {}",
                    e
                );
            }
        }
    }

    (name, picture_url, is_contact)
}

/// Resolves `(display_name, picture_url, is_contact)` for a DID pinned to `session`.
pub(crate) fn resolve_counterparty_info_for_session(
    state: &AppState,
    session: &SessionToken,
    did: &str,
    password: Option<&str>,
) -> (Option<String>, Option<String>, bool) {
    state
        .with_session(session, |service| {
            Ok(resolve_counterparty_info_with_service(
                state, service, did, password,
            ))
        })
        .ok()
        .flatten()
        .unwrap_or((None, None, false))
}

/// Looks up Sync endpoints for a counterparty across contacts and the local card store.
pub(crate) fn lookup_counterparty_syncs(
    state: &AppState,
    session: &SessionToken,
    did: &str,
    password: Option<&str>,
) -> Vec<FrontendSyncDescriptor> {
    state
        .with_session(session, |service| {
            let mut result = Vec::new();
            if let Ok(contacts) = state.load_contacts(service, password) {
                let trimmed = did.trim();
                if let Some(c) = contacts
                    .iter()
                    .find(|c| c.did.trim() == trimmed)
                    .or_else(|| contacts.iter().find(|c| are_dids_equal(&c.did, trimmed)))
                {
                    result.extend(
                        c.syncs
                            .iter()
                            .filter(|d| !is_endpoint_revoked(&d.status))
                            .cloned(),
                    );
                }
            }
            if result.is_empty() {
                match load_store_opt(service, STORE_MARKET_CARDS, password) {
                    Ok(Some(card_store)) => {
                        if let Some(stored) = find_card_in_store(&card_store, did) {
                            result.extend(sanitize_untrusted_sync_descriptors(
                                &stored.card.payload.drops,
                                humoco_market::MAX_CARD_DROPS,
                            ));
                        }
                    }
                    Ok(None) => {}
                    Err(e) => {
                        log::warn!(
                            "Failed to load CardStore in lookup_counterparty_syncs: {}",
                            e
                        );
                    }
                }
            }
            Ok(result)
        })
        .ok()
        .flatten()
        .unwrap_or_default()
}

/// Checks whether an incoming `MessageThreadStart` context is allowed by our local policy
/// and returns the canonicalized `ThreadContext` (e.g. local ad title against spoofing).
pub(crate) fn check_message_thread_context(
    state: &AppState,
    session: &SessionToken,
    context: &humoco_market::ThreadContext,
    is_contact: bool,
    now_secs: u64,
    password: Option<&str>,
) -> Option<humoco_market::ThreadContext> {
    state
        .with_session(session, |service| {
            let stored_opt = crate::services::market_service::load_own_market_profile_state(
                state, service, password,
            )
            .ok();
            match context {
                humoco_market::ThreadContext::Direct => {
                    let market_open = stored_opt
                        .as_ref()
                        .is_some_and(|s| s.published && s.allow_inquiries);
                    if is_contact || market_open {
                        Ok(Some(humoco_market::ThreadContext::Direct))
                    } else {
                        Ok(None)
                    }
                }
                humoco_market::ThreadContext::Ad { ad_id, ad_title } => {
                    if let Some(stored) = stored_opt.as_ref() {
                        if let Some(entry) = stored.ads.iter().find(|a| &a.ad.id == ad_id) {
                            let ad_open = stored.published
                                && entry.is_published_active(now_secs)
                                && entry.ad.allow_inquiries;
                            if ad_open || is_contact {
                                return Ok(Some(humoco_market::ThreadContext::Ad {
                                    ad_id: entry.ad.id.clone(),
                                    ad_title: entry.ad.title.clone(),
                                }));
                            }
                            return Ok(None);
                        }
                    }
                    if is_contact {
                        Ok(Some(humoco_market::ThreadContext::Ad {
                            ad_id: ad_id.clone(),
                            ad_title: ad_title.clone(),
                        }))
                    } else {
                        Ok(None)
                    }
                }
                humoco_market::ThreadContext::Skill { skill_title } => {
                    let market_open = stored_opt
                        .as_ref()
                        .is_some_and(|s| s.published && s.allow_inquiries);
                    if is_contact || market_open {
                        Ok(Some(humoco_market::ThreadContext::Skill {
                            skill_title: skill_title.clone(),
                        }))
                    } else {
                        Ok(None)
                    }
                }
            }
        })
        .ok()
        .flatten()
        .flatten()
}

/// Serializes `payload`, seals it into a `SecureContainer` targeted at `recipient_did`,
/// and returns the JSON-encoded container bytes.
pub(crate) fn seal_post_container_bytes<T: serde::Serialize>(
    my_identity: &UserIdentity,
    recipient_did: &str,
    payload_type: PayloadType,
    payload: &T,
    label: &str,
) -> Result<Vec<u8>, FrontendError> {
    let payload_bytes = serde_json::to_vec(payload)
        .map_err(|e| FrontendError::from(format!("Failed to serialize {}: {}", label, e)))?;
    let container = SecureContainer::seal(
        my_identity,
        &ContainerConfig::TargetDid(recipient_did.to_string(), PrivacyMode::HashedRouting),
        &payload_bytes,
        payload_type,
    )
    .map_err(FrontendError::from)?;
    serde_json::to_vec(&container)
        .map_err(|e| FrontendError::from(format!("Failed to serialize container: {}", e)))
}

/// Returns a stable error string for `post_deposit_error` fields: preserves structured i18n error codes
/// when available instead of raw English messages, falling back to `err.message` only for generic errors.
pub(crate) fn format_post_deposit_error(err: FrontendError) -> String {
    if !err.code.is_empty() && err.code != "error.internal.unknown" {
        err.code
    } else {
        err.message
    }
}

/// Wraps `container_bytes` in a signed recipient-bound `PostEnvelope`, seals a `PostBoxEntry`,
/// and queues it into `post_state.outbox_entries`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn enqueue_post_envelope_with_target(
    post_state: &mut StoredPostState,
    sender_did: &str,
    my_ed_sk: &SigningKey,
    recipient_did: &str,
    recipient_ed_pk: &VerifyingKey,
    msg_id: String,
    bundle_id: Option<String>,
    message_class: crate::state::OutboxMessageClass,
    own_reply_syncs: &[FrontendSyncDescriptor],
    container_bytes: Vec<u8>,
    now_secs: u64,
    target_open_token_b64: Option<String>,
    target_syncs: Vec<FrontendSyncDescriptor>,
) -> Result<(), FrontendError> {
    ensure_post_inbox_keys(post_state);
    let reply_open_token = post_state.post_open_tokens.last().copied();
    let envelope = PostEnvelope::new_signed(
        my_ed_sk,
        sender_did,
        recipient_ed_pk,
        msg_id.clone(),
        now_secs,
        own_reply_syncs.iter().cloned().map(Into::into).collect(),
        reply_open_token,
        container_bytes,
    )
    .map_err(FrontendError::from)?;
    let entry = seal_post_box(my_ed_sk, recipient_ed_pk, &envelope).map_err(|e| match e {
        humoco_market::MarketError::PayloadTooLarge(msg) => {
            FrontendError::with_code("error.post.payloadTooLarge", msg)
        }
        other => FrontendError::from(other),
    })?;
    post_state.outbox_entries.push(PostOutboxEntry {
        msg_id,
        recipient_did: recipient_did.to_string(),
        tag16_hex: hex::encode(entry.tag16),
        bundle_id,
        message_class,
        entry,
        created_at: now_secs,
        deposited_server_count: 0,
        target_open_token_b64,
        target_syncs: target_syncs.into_iter().map(Into::into).collect(),
        last_attempt_at: None,
        voucher_deadline_at: None,
        manual_received_confirmed_at: None,
        reminded_7d_at: None,
        reminded_335d_at: None,
    });
    Ok(())
}

/// Wraps `container_bytes` in a signed `PostEnvelope`, seals a `PostBoxEntry`, and queues it
/// into `post_state.outbox_entries`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn enqueue_post_envelope(
    post_state: &mut StoredPostState,
    sender_did: &str,
    my_ed_sk: &SigningKey,
    recipient_did: &str,
    recipient_ed_pk: &VerifyingKey,
    msg_id: String,
    bundle_id: Option<String>,
    message_class: crate::state::OutboxMessageClass,
    own_reply_syncs: &[FrontendSyncDescriptor],
    container_bytes: Vec<u8>,
    now_secs: u64,
) -> Result<(), FrontendError> {
    enqueue_post_envelope_with_target(
        post_state,
        sender_did,
        my_ed_sk,
        recipient_did,
        recipient_ed_pk,
        msg_id,
        bundle_id,
        message_class,
        own_reply_syncs,
        container_bytes,
        now_secs,
        None,
        Vec::new(),
    )
}

/// Best-effort helper to seal and queue an automatic reply payload into `post_state.outbox_entries`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn queue_sealed_reply<T: serde::Serialize>(
    post_state: &mut StoredPostState,
    my_identity: &UserIdentity,
    my_ed_sk: &SigningKey,
    recipient_did: &str,
    payload_type: PayloadType,
    payload: &T,
    msg_id: String,
    own_reply_syncs: &[FrontendSyncDescriptor],
    now_secs: u64,
    label: &str,
) {
    let Ok(validated_recipient) = ValidatedUserId::parse(recipient_did) else {
        return;
    };
    let recipient_did = validated_recipient.as_str();
    let recipient_pk = validated_recipient.public_key();
    let Ok(container_bytes) =
        seal_post_container_bytes(my_identity, recipient_did, payload_type, payload, label)
    else {
        return;
    };
    let _ = enqueue_post_envelope(
        post_state,
        &my_identity.user_id,
        my_ed_sk,
        recipient_did,
        recipient_pk,
        msg_id,
        None,
        crate::state::OutboxMessageClass::Control,
        own_reply_syncs,
        container_bytes,
        now_secs,
    );
}

/// Queues a signed `PostDeliveryReceipt` acknowledging an incoming Post message.
#[allow(clippy::too_many_arguments)]
pub(crate) fn queue_receipt(
    post_state: &mut StoredPostState,
    my_identity: &UserIdentity,
    my_ed_sk: &SigningKey,
    sender_did: &str,
    msg_id: &str,
    tag16: &[u8; 16],
    bundle_id: Option<&str>,
    own_reply_syncs: &[FrontendSyncDescriptor],
    now_secs: u64,
) {
    queue_receipt_with_target(
        post_state,
        my_identity,
        my_ed_sk,
        sender_did,
        msg_id,
        tag16,
        bundle_id,
        own_reply_syncs,
        now_secs,
        None,
        Vec::new(),
    );
}

/// Queues a signed `PostDeliveryReceipt` with optional explicit return `open_token` & `reply_drops`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn queue_receipt_with_target(
    post_state: &mut StoredPostState,
    my_identity: &UserIdentity,
    my_ed_sk: &SigningKey,
    sender_did: &str,
    msg_id: &str,
    tag16: &[u8; 16],
    bundle_id: Option<&str>,
    own_reply_syncs: &[FrontendSyncDescriptor],
    now_secs: u64,
    target_open_token_b64: Option<String>,
    target_syncs: Vec<FrontendSyncDescriptor>,
) {
    let receipt_msg_id = format!("{}{}", outbox::POST_RECEIPT_PREFIX, msg_id);
    if post_state
        .outbox_entries
        .iter()
        .any(|e| e.msg_id == receipt_msg_id && are_dids_equal(&e.recipient_did, sender_did))
    {
        return;
    }
    let receipt = PostDeliveryReceipt {
        acknowledged_msg_id: msg_id.to_string(),
        acknowledged_tag16_hex: hex::encode(tag16),
        bundle_id: bundle_id.map(ToString::to_string),
        received_at: now_secs,
    };
    let container_bytes = match seal_post_container_bytes(
        my_identity,
        sender_did,
        PayloadType::Generic(PAYLOAD_POST_RECEIPT_V1.to_string()),
        &receipt,
        "delivery receipt",
    ) {
        Ok(b) => b,
        Err(e) => {
            warn!("Failed to prepare delivery receipt: {}", e.message);
            return;
        }
    };
    let validated_sender = match ValidatedUserId::parse(sender_did) {
        Ok(v) => v,
        Err(e) => {
            warn!("Invalid recipient DID for delivery receipt: {}", e);
            return;
        }
    };
    let sender_did = validated_sender.as_str();
    let recipient_pk = validated_sender.public_key();
    if let Err(e) = enqueue_post_envelope_with_target(
        post_state,
        &my_identity.user_id,
        my_ed_sk,
        sender_did,
        recipient_pk,
        receipt_msg_id,
        None,
        crate::state::OutboxMessageClass::Control,
        own_reply_syncs,
        container_bytes,
        now_secs,
        target_open_token_b64,
        target_syncs,
    ) {
        warn!(
            "Failed to seal post box for delivery receipt: {}",
            e.message
        );
    }
}
