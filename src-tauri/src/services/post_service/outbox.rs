use chrono::Utc;
use human_money_core::models::secure_container::{EncryptionType, PayloadType, SecureContainer};
use human_money_core::ValidatedUserId;
use humoco_market::{
    decode_open_token_b64, derive_personal_post_ticket, encode_post_box_entry,
    extract_card_post_open_token, validate_message_thread_reply, validate_message_thread_start,
    validate_wot_handshake_assertion, DropDescriptor, MessageThreadReply, MessageThreadStart,
    WotHandshakeAssertion, MAX_MESSAGES_PER_THREAD, MAX_STORED_THREADS,
    PAYLOAD_MESSAGE_THREAD_REPLY_V1, PAYLOAD_MESSAGE_THREAD_START_V1,
};
use log::warn;

use crate::models::{
    FrontendContact, FrontendError, FrontendMessageThread, FrontendPostDepositResult,
    FrontendSyncDescriptor, FrontendThreadContext, FrontendThreadMessage, FrontendUserProfile,
};
use crate::services::common::{are_dids_equal, normalize_sync_url, SyncIdentityContext};
use crate::session::SessionToken;
use crate::state::{AppState, StoredPostPollCache, StoredPostState};
use crate::sync_client;

use super::{
    enqueue_post_envelope, load_post_signing_context_for_service,
    load_post_signing_context_for_session, load_post_state_for_session,
    load_post_state_with_service, lookup_counterparty_syncs, merge_and_save_post_poll_cache,
    merge_and_save_post_state, merge_post_state_with_service,
    resolve_counterparty_info_for_session, scoped_processed_msg_key, seal_post_container_bytes,
    thread_dedup_key,
};
use crate::services::sync_endpoints::{
    canonical_drop_pub_hex, is_endpoint_revoked, sanitize_untrusted_frontend_sync_descriptors,
    sanitize_untrusted_sync_descriptors,
};

const PEER_SALT_CACHE_TTL_SECS: u64 = 900;
const POST_507_AUTO_COOLDOWN_SECS: u64 = 30;
const POST_SPACE_LOW_TTL_SECS: u64 = 15 * 60;
pub(crate) const POST_GUARDIAN_PREFIX: &str = "grd-";
pub(crate) const POST_RESOLUTION_PREFIX: &str = "res-";
pub(crate) const POST_WOT_HANDSHAKE_PREFIX: &str = "wot-";
pub(crate) const POST_RECEIPT_PREFIX: &str = "ack-";

struct FlushContext {
    id_ctx: SyncIdentityContext,
    targets_by_recipient: std::collections::HashMap<String, Vec<DropDescriptor>>,
    open_tokens_by_recipient: std::collections::HashMap<String, [u8; 16]>,
    direct_contact_dids: std::collections::HashSet<String>,
    baseline_poll_cache: StoredPostPollCache,
    poll_cache: StoredPostPollCache,
    value_outflow_blocked: bool,
    blocked_offender_dids: std::collections::HashSet<String>,
    now_secs: u64,
}

#[derive(Debug, Default)]
pub(crate) struct FlushPostSlotsOutcome {
    pub deposited_to: usize,
    pub recipient_deposited_to: usize,
    pub recipient_uploaded_tags: std::collections::HashSet<[u8; 16]>,
    pub uploaded_counts_by_tag: std::collections::HashMap<[u8; 16], usize>,
    pub recipient_uploaded_counts_by_tag: std::collections::HashMap<[u8; 16], usize>,
    pub direct_contact_tags: std::collections::HashSet<[u8; 16]>,
    pub deferred_tags: std::collections::HashSet<[u8; 16]>,
    pub deferred_count: usize,
    pub errors: Vec<String>,
    pub global_errors: Vec<String>,
    pub errors_by_tag: std::collections::HashMap<[u8; 16], Vec<String>>,
    pub max_retry_after_secs: Option<u64>,
}

impl FlushPostSlotsOutcome {
    pub(crate) fn errors_for_tag(&self, target_tag16: Option<[u8; 16]>) -> Vec<String> {
        let mut out = target_tag16
            .map(|t| self.errors_by_tag.get(&t).cloned().unwrap_or_default())
            .unwrap_or_else(|| self.errors.clone());
        for g in &self.global_errors {
            if !out.contains(g) {
                out.push(g.clone());
            }
        }
        out
    }
}

fn sanitize_hint_descriptors_for_outbox(
    raw: &[FrontendSyncDescriptor],
    max_len: usize,
) -> Vec<FrontendSyncDescriptor> {
    let mut out = sanitize_untrusted_frontend_sync_descriptors(raw, max_len);
    let mut seen: std::collections::HashSet<String> = out
        .iter()
        .map(|d| {
            format!(
                "{}\x00{}",
                normalize_sync_url(&d.write_url),
                d.slot_id.as_deref().unwrap_or("")
            )
        })
        .collect();

    for d in raw {
        if out.len() >= max_len {
            break;
        }
        if is_endpoint_revoked(&d.status) {
            continue;
        }
        let read_trimmed = d.read_url.trim();
        let drop_trimmed = d.drop_pub.trim();
        if !read_trimmed.is_empty() && !drop_trimmed.is_empty() {
            continue;
        }
        if !read_trimmed.is_empty() && sync_client::validate_sync_read_url(read_trimmed).is_err() {
            continue;
        }
        if !drop_trimmed.is_empty() && canonical_drop_pub_hex(drop_trimmed).is_err() {
            continue;
        }
        let write_url = d.write_url.trim().to_string();
        if sync_client::validate_sync_url(&write_url).is_err() {
            continue;
        }
        let Some(raw_slot) = d
            .slot_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        if humoco_market::parse_ed25519_pubkey_hex64(raw_slot).is_err() {
            continue;
        }
        let slot_lower = raw_slot.to_ascii_lowercase();
        let dedup_key = format!("{}\x00{}", normalize_sync_url(&write_url), slot_lower);
        if !seen.insert(dedup_key) {
            continue;
        }
        let mut clean = d.clone();
        clean.write_url = write_url;
        clean.read_url = read_trimmed.to_string();
        clean.drop_pub = if drop_trimmed.is_empty() {
            String::new()
        } else {
            canonical_drop_pub_hex(drop_trimmed).unwrap_or_default()
        };
        clean.slot_id = Some(slot_lower);
        out.push(clean);
    }
    out
}

fn record_entry_error(
    errors: &mut Vec<String>,
    errors_by_tag: &mut std::collections::HashMap<[u8; 16], Vec<String>>,
    tag16: [u8; 16],
    msg: String,
) {
    let tag_list = errors_by_tag.entry(tag16).or_default();
    if !tag_list.contains(&msg) {
        tag_list.push(msg.clone());
    }
    if msg == "error.sync.noRecipientAddress" {
        if !errors.iter().any(|e| e == "error.sync.noRecipientAddress") {
            errors.push(msg);
        }
    } else {
        errors.push(msg);
    }
}

async fn resolve_partial_sync_hints_session(
    mut raw: Vec<crate::models::FrontendSyncDescriptor>,
) -> Vec<crate::models::FrontendSyncDescriptor> {
    let mut client_opt: Option<reqwest::Client> = None;
    for d in raw.iter_mut().take(humoco_market::MAX_CARD_DROPS) {
        if is_endpoint_revoked(&d.status) {
            continue;
        }
        let needs_resolution = d.read_url.trim().is_empty() || d.drop_pub.trim().is_empty();
        if !needs_resolution {
            continue;
        }
        let write_url = d.write_url.trim().to_string();
        if sync_client::validate_sync_url(&write_url).is_err() {
            continue;
        }
        let has_valid_slot = d
            .slot_id
            .as_deref()
            .map(str::trim)
            .is_some_and(is_valid_slot_hex64);
        if !has_valid_slot {
            continue;
        }
        let client = client_opt.get_or_insert_with(sync_client::create_sync_http_client);
        if let Ok(info) = sync_client::fetch_sync_info(client, &write_url).await {
            if info.revocation.is_some() {
                d.status = "revoked".to_string();
                continue;
            }
            if d.read_url.trim().is_empty() {
                let info_read_norm = normalize_sync_url(&info.read_url);
                if !info_read_norm.is_empty()
                    && sync_client::validate_sync_read_url(&info_read_norm).is_ok()
                {
                    d.read_url = info_read_norm;
                }
            }
            if d.drop_pub.trim().is_empty() {
                if let Ok(clean_dp) =
                    crate::services::common::canonical_drop_pub_hex(&info.drop_pub)
                {
                    d.drop_pub = clean_dp;
                }
            }
        } else {
            log::debug!(
                "Failed to resolve partial PoST sync hint for {}",
                crate::services::post_service::format_log_host(&write_url)
            );
        }
    }
    raw
}

fn resolve_delivery_status(is_direct_contact: bool, recipient_deposited_to: usize) -> String {
    if recipient_deposited_to == 0 {
        "not_deposited_or_retrying".to_string()
    } else if is_direct_contact {
        "deposited_direct_contact".to_string()
    } else {
        "deposited_may_need_review".to_string()
    }
}

fn is_valid_slot_hex64(slot_id: &str) -> bool {
    slot_id.len() == 64
        && slot_id.bytes().all(|b| b.is_ascii_hexdigit())
        && !slot_id.bytes().all(|b| b == b'0')
}

fn salt_cache_key(write_url: &str, slot_hex64: &str) -> String {
    format!(
        "{}|{}",
        normalize_sync_url(write_url),
        slot_hex64.to_ascii_lowercase()
    )
}

fn verify_outgoing_post_container(
    container_bytes: &[u8],
    expected_payload: PayloadType,
    expected_sender_did: &str,
    label: &str,
) -> Result<(), FrontendError> {
    let container: SecureContainer =
        SecureContainer::from_json_bytes(container_bytes).map_err(|e| match e {
            human_money_core::Error::UnsupportedFutureFormat { .. } => FrontendError::from(e),
            other => FrontendError::from(format!("Invalid {} container JSON: {}", label, other)),
        })?;
    if container.et != EncryptionType::Asymmetric || container.c != expected_payload {
        return Err(FrontendError::from(format!(
            "{} must be an asymmetrically encrypted {:?} container",
            label, expected_payload
        )));
    }
    container.verify_integrity().map_err(FrontendError::from)?;
    container
        .verify_container_signature(expected_sender_did)
        .map_err(FrontendError::from)
}

fn push_recipient_target(
    targets_by_recipient: &mut std::collections::HashMap<String, Vec<DropDescriptor>>,
    can_did: &str,
    descriptor: DropDescriptor,
) {
    let Some(raw_slot) = descriptor.slot_id.as_deref().map(str::trim) else {
        return;
    };
    if !is_valid_slot_hex64(raw_slot) {
        return;
    }
    if sync_client::validate_sync_url(&descriptor.write_url).is_err()
        || sync_client::validate_sync_read_url(&descriptor.read_url).is_err()
        || canonical_drop_pub_hex(&descriptor.drop_pub).is_err()
    {
        return;
    }
    let norm_w = normalize_sync_url(&descriptor.write_url);
    let slot_lower = raw_slot.to_ascii_lowercase();
    let mut clean = descriptor;
    clean.slot_id = Some(slot_lower.clone());
    let vec = targets_by_recipient.entry(can_did.to_string()).or_default();
    if !vec.iter().any(|existing| {
        normalize_sync_url(&existing.write_url) == norm_w
            && existing
                .slot_id
                .as_deref()
                .is_some_and(|s| s.eq_ignore_ascii_case(&slot_lower))
    }) {
        vec.push(clean);
    }
}

fn push_recipient_frontend_syncs(
    targets_by_recipient: &mut std::collections::HashMap<String, Vec<DropDescriptor>>,
    can_did: &str,
    syncs: &[FrontendSyncDescriptor],
) {
    for d in syncs {
        if is_endpoint_revoked(&d.status) {
            continue;
        }
        push_recipient_target(targets_by_recipient, can_did, d.clone().into());
    }
}

pub(crate) fn map_seal_lock_error(
    reason: human_money_core::models::seal::SealLockReason,
) -> FrontendError {
    match reason {
        human_money_core::models::seal::SealLockReason::SupersededByHandover {
            target_epoch,
            is_seed_recovery,
            ..
        } => {
            let mut err = FrontendError::with_code(
                "error.security.supersededByHandover",
                format!(
                    "Wallet profile was handed over to another device (epoch #{}).",
                    target_epoch
                ),
            );
            err.details
                .insert("targetEpoch".to_string(), target_epoch.to_string());
            err.details
                .insert("isSeedRecovery".to_string(), is_seed_recovery.to_string());
            err
        }
        human_money_core::models::seal::SealLockReason::ConcurrentCloneDetected { .. } => {
            FrontendError::with_code(
                "error.security.concurrentCloneDetected",
                "Security Lockdown: Concurrent clone detected.",
            )
        }
        human_money_core::models::seal::SealLockReason::ForkDetected => FrontendError::with_code(
            "error.security.walletLockedDueToFork",
            "Security Lockdown: Wallet is locked due to a detected fork in the transaction history. Recovery required.",
        ),
    }
}

fn refresh_outbox_security_guards_with_service(
    state: &AppState,
    service: &mut human_money_core::app_service::AppService,
    post_state: &StoredPostState,
    password: Option<&str>,
) -> (bool, std::collections::HashSet<String>) {
    let mut value_outflow_blocked =
        crate::services::common::ensure_restore_l2_reconciled(state, service, password).is_err()
            || service
                .get_seal_lock_reason(password)
                .map_or(true, |reason| reason.is_some());

    let mut blocked_offender_dids = std::collections::HashSet::new();
    let guarded_recipients: Vec<String> = post_state
        .outbox_entries
        .iter()
        .filter(|e| e.message_class.requires_outflow_guard())
        .map(|e| e.recipient_did.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if !value_outflow_blocked && !guarded_recipients.is_empty() {
        let check_res = service.with_wallet(|wallet| {
            for rcpt in &guarded_recipients {
                if wallet.assert_not_known_offender(rcpt).is_err() {
                    blocked_offender_dids.insert(rcpt.clone());
                }
            }
        });
        if check_res.is_err() {
            value_outflow_blocked = true;
        }
    }
    (value_outflow_blocked, blocked_offender_dids)
}

#[cfg(test)]
fn refresh_outbox_security_guards(
    state: &AppState,
    session: &SessionToken,
    post_state: &StoredPostState,
    password: Option<&str>,
) -> Result<(bool, std::collections::HashSet<String>), String> {
    state
        .with_session_required(
            session,
            "Active wallet session changed before outbox security check",
            |service| {
                Ok(refresh_outbox_security_guards_with_service(
                    state, service, post_state, password,
                ))
            },
        )
        .map_err(|e| e.message)
}

#[cfg(test)]
pub(crate) fn collect_flush_security_for_test(
    state: &AppState,
    session: &SessionToken,
    post_state: &StoredPostState,
    password: Option<&str>,
) -> (bool, std::collections::HashSet<String>) {
    refresh_outbox_security_guards(state, session, post_state, password)
        .unwrap_or((true, Default::default()))
}

fn collect_flush_context(
    state: &AppState,
    session: &SessionToken,
    post_state: &StoredPostState,
    extra_recipient_did: Option<&str>,
    extra_recipient_syncs: &[FrontendSyncDescriptor],
    password: Option<&str>,
) -> Result<FlushContext, String> {
    state
        .with_session_required(
            session,
            "Active wallet session changed before outbox flush could be prepared",
            |service| {
                let id_ctx = SyncIdentityContext::from_service(service, password).map_err(|e| {
                    FrontendError::from(format!(
                        "Failed to access wallet signing key: {}",
                        e.message
                    ))
                })?;

                let mut targets_by_recipient: std::collections::HashMap<
                    String,
                    Vec<DropDescriptor>,
                > = std::collections::HashMap::new();
                let mut open_tokens_by_recipient: std::collections::HashMap<String, [u8; 16]> =
                    std::collections::HashMap::new();
                let mut direct_contact_dids: std::collections::HashSet<String> =
                    std::collections::HashSet::new();

                let own_can = crate::state::canonicalize_did(&id_ctx.my_did)
                    .unwrap_or_else(|_| id_ctx.my_did.clone());
                direct_contact_dids.insert(own_can);

                let now_instant = std::time::Instant::now();
                let mut health_by_write_url: std::collections::HashMap<String, (u8, u32)> =
                    std::collections::HashMap::new();
                let mut note_health = |d: &FrontendSyncDescriptor| {
                    let norm = normalize_sync_url(&d.write_url);
                    if norm.is_empty() {
                        return;
                    }
                    let tier: u8 = if state.is_origin_cooling_down(&d.write_url, now_instant) {
                        2
                    } else if d.status == "active" && d.fail_count == 0 {
                        0
                    } else if matches!(
                        d.status.as_str(),
                        "active" | "deprecating" | "unverified" | ""
                    ) {
                        1
                    } else {
                        2
                    };
                    let cand = (tier, d.fail_count);
                    health_by_write_url
                        .entry(norm)
                        .and_modify(|prev| {
                            if cand < *prev {
                                *prev = cand;
                            }
                        })
                        .or_insert(cand);
                };

                let contacts = state.load_contacts(service, password)?;
                for c in &contacts {
                    let can_c = crate::state::canonicalize_did(&c.did)
                        .unwrap_or_else(|_| c.did.trim().to_string());
                    if !can_c.is_empty() {
                        direct_contact_dids.insert(can_c.clone());
                        for d in &c.syncs {
                            note_health(d);
                        }
                        push_recipient_frontend_syncs(&mut targets_by_recipient, &can_c, &c.syncs);
                    }
                }
                for t in &post_state.message_threads {
                    let can_t = crate::state::canonicalize_did(&t.counterparty_did)
                        .unwrap_or_else(|_| t.counterparty_did.trim().to_string());
                    if !can_t.is_empty() {
                        direct_contact_dids.insert(can_t.clone());
                        for d in &t.reply_syncs {
                            note_health(d);
                        }
                        push_recipient_frontend_syncs(
                            &mut targets_by_recipient,
                            &can_t,
                            &t.reply_syncs,
                        );
                    }
                }
                for req in &post_state.pending_sign_requests {
                    let can_r = crate::state::canonicalize_did(&req.sender_did)
                        .unwrap_or_else(|_| req.sender_did.trim().to_string());
                    if !can_r.is_empty() {
                        for d in &req.reply_syncs {
                            note_health(d);
                        }
                        push_recipient_frontend_syncs(
                            &mut targets_by_recipient,
                            &can_r,
                            &req.reply_syncs,
                        );
                    }
                }

                if let Some(extra_did) =
                    extra_recipient_did.map(str::trim).filter(|s| !s.is_empty())
                {
                    let can_extra = crate::state::canonicalize_did(extra_did)
                        .unwrap_or_else(|_| extra_did.to_string());
                    for d in extra_recipient_syncs {
                        note_health(d);
                    }
                    push_recipient_frontend_syncs(
                        &mut targets_by_recipient,
                        &can_extra,
                        extra_recipient_syncs,
                    );
                }

                let baseline_poll_cache =
                    super::load_post_poll_cache_with_service(service, password)?;
                let poll_cache = baseline_poll_cache.clone();

                let card_store = crate::state::load_store_opt::<humoco_market::CardStore>(
                    service,
                    crate::state::STORE_MARKET_CARDS,
                    password,
                )
                .map_err(|e| {
                    FrontendError::from(format!(
                        "Failed to load CardStore in collect_flush_context: {}",
                        e
                    ))
                })?;

                for entry in &post_state.outbox_entries {
                    let can_rcpt = crate::state::canonicalize_did(&entry.recipient_did)
                        .unwrap_or_else(|_| entry.recipient_did.trim().to_string());
                    if can_rcpt.is_empty() {
                        continue;
                    }
                    if !entry.target_syncs.is_empty() {
                        let clean_entry_syncs = sanitize_untrusted_sync_descriptors(
                            &entry.target_syncs,
                            humoco_market::MAX_CARD_DROPS,
                        );
                        for d in &clean_entry_syncs {
                            note_health(d);
                        }
                        let existing = targets_by_recipient.remove(&can_rcpt).unwrap_or_default();
                        push_recipient_frontend_syncs(
                            &mut targets_by_recipient,
                            &can_rcpt,
                            &clean_entry_syncs,
                        );
                        for prev in existing {
                            push_recipient_target(&mut targets_by_recipient, &can_rcpt, prev);
                        }
                    }
                    if let Some(ref store) = card_store {
                        if let Some(sc) =
                            store.cards.get(entry.recipient_did.trim()).or_else(|| {
                                store.cards.values().find(|c| {
                                    crate::state::canonicalize_did(&c.card.payload.did)
                                        .unwrap_or_default()
                                        == can_rcpt
                                })
                            })
                        {
                            for d in sanitize_untrusted_sync_descriptors(
                                &sc.card.payload.drops,
                                humoco_market::MAX_CARD_DROPS,
                            ) {
                                push_recipient_target(
                                    &mut targets_by_recipient,
                                    &can_rcpt,
                                    d.into(),
                                );
                            }
                            if let Some(tok) = extract_card_post_open_token(&sc.card) {
                                open_tokens_by_recipient
                                    .entry(can_rcpt.clone())
                                    .or_insert(tok);
                            }
                        }
                    }
                    if let Some(hints) = poll_cache.club_slot_discovery.get(&can_rcpt) {
                        for hint in hints {
                            push_recipient_target(
                                &mut targets_by_recipient,
                                &can_rcpt,
                                hint.descriptor.clone(),
                            );
                        }
                    }
                }

                // Build active same-operator relocation map and revoked URL set from security_policy + own_sync.
                let mut active_by_drop_pub: std::collections::HashMap<String, (String, String)> =
                    std::collections::HashMap::new();
                let mut revoked_write_urls: std::collections::HashSet<String> =
                    std::collections::HashSet::new();
                let mut record_active = |dp: &str, w: &str, r: &str| {
                    let clean_dp = dp.trim().to_ascii_lowercase();
                    let nw = normalize_sync_url(w);
                    let nr = normalize_sync_url(r);
                    if clean_dp.len() == 64
                        && !clean_dp.bytes().all(|b| b == b'0')
                        && !nw.is_empty()
                        && !nr.is_empty()
                    {
                        active_by_drop_pub
                            .entry(clean_dp)
                            .or_insert_with(|| (w.trim().to_string(), r.trim().to_string()));
                    }
                };
                if let Ok(policy) = state.get_or_load_security_policy(service, password) {
                    for d in &policy.market_selected_syncs {
                        if is_endpoint_revoked(&d.status) {
                            let nw = normalize_sync_url(&d.write_url);
                            if !nw.is_empty() {
                                revoked_write_urls.insert(nw);
                            }
                        } else if !crate::services::sync_endpoints::is_endpoint_deprecating(
                            &d.status,
                        ) {
                            record_active(&d.drop_pub, &d.write_url, &d.read_url);
                        }
                    }
                    for ps in &policy.public_syncs {
                        if is_endpoint_revoked(&ps.status) {
                            let nw = normalize_sync_url(&ps.write_url);
                            if !nw.is_empty() {
                                revoked_write_urls.insert(nw);
                            }
                        } else if ps.enabled
                            && !crate::services::sync_endpoints::is_endpoint_deprecating(&ps.status)
                        {
                            record_active(&ps.drop_pub, &ps.write_url, &ps.read_url);
                        }
                    }
                }
                if let Ok(Some(own)) = state.get_or_load_own_sync_descriptor(service, password) {
                    record_active(&own.drop_pub, &own.write_url, &own.read_url);
                }

                for targets in targets_by_recipient.values_mut() {
                    let mut remapped: Vec<DropDescriptor> = Vec::with_capacity(targets.len());
                    for mut t in targets.drain(..) {
                        let norm_w = normalize_sync_url(&t.write_url);
                        let clean_dp = t.drop_pub.trim().to_ascii_lowercase();
                        if let Some((active_w, active_r)) = active_by_drop_pub.get(&clean_dp) {
                            if normalize_sync_url(active_w) != norm_w {
                                // Remap stale URL to active same-operator server while preserving slot_id.
                                t.write_url = active_w.clone();
                                t.read_url = active_r.clone();
                            }
                        } else if revoked_write_urls.contains(&norm_w) {
                            continue;
                        }
                        let new_norm_w = normalize_sync_url(&t.write_url);
                        if !remapped
                            .iter()
                            .any(|e| normalize_sync_url(&e.write_url) == new_norm_w)
                        {
                            remapped.push(t);
                        }
                    }
                    remapped.sort_by_key(|t| {
                        let norm = normalize_sync_url(&t.write_url);
                        let cooling =
                            u8::from(state.is_origin_cooling_down(&t.write_url, now_instant));
                        let (tier, fails) =
                            health_by_write_url.get(&norm).copied().unwrap_or((1, 0));
                        (cooling, tier, fails)
                    });
                    *targets = remapped;
                }

                let (value_outflow_blocked, blocked_offender_dids) =
                    refresh_outbox_security_guards_with_service(
                        state, service, post_state, password,
                    );

                Ok(FlushContext {
                    id_ctx,
                    targets_by_recipient,
                    open_tokens_by_recipient,
                    direct_contact_dids,
                    baseline_poll_cache,
                    poll_cache,
                    value_outflow_blocked,
                    blocked_offender_dids,
                    now_secs: sync_client::current_unix_timestamp(),
                })
            },
        )
        .map_err(|e| e.message)
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn try_follow_post_410_relocation(
    client: &reqwest::Client,
    old_target: &DropDescriptor,
    notice: &sync_client::SyncRevocationNotice,
    slot_lower: &str,
    explicit_open_token: Option<[u8; 16]>,
    card_open_token: Option<[u8; 16]>,
    my_ed_sk: &ed25519_dalek::SigningKey,
    recipient_pk: &ed25519_dalek::VerifyingKey,
    raw_entry: &[u8],
) -> Option<(String, String, &'static str, sync_client::PostDepositResponse)> {
    let old_pub = old_target.drop_pub.trim().to_ascii_lowercase();
    if old_pub.len() != 64 || old_pub.bytes().all(|b| b == b'0') {
        return None;
    }
    if !crate::services::sync_endpoints::drop_pub_matches(&old_pub, &notice.drop_pub) {
        return None;
    }
    let rep = notice.replacement.as_ref()?;
    if !crate::services::sync_endpoints::drop_pub_matches(&old_pub, &rep.drop_pub) {
        return None;
    }
    if normalize_sync_url(&rep.write_url) == normalize_sync_url(&old_target.write_url) {
        return None;
    }
    sync_client::validate_sync_url(&rep.write_url).ok()?;
    sync_client::validate_sync_read_url(&rep.read_url).ok()?;
    sync_client::verify_revocation_notice(notice, &old_pub, &old_target.write_url).ok()?;

    let (new_w, new_r) = crate::services::sync_engine::verify_same_operator_relocation_live(
        client,
        &rep.write_url,
        &rep.read_url,
        &old_pub,
    )
    .await?;
    if normalize_sync_url(&new_w) == normalize_sync_url(&old_target.write_url) {
        return None;
    }

    // Retry at most 1 hop against canonicalized replacement write URL with the same slot_lower.
    if let Some(tok) = explicit_open_token {
        if let Ok(ok) = sync_client::post_deposit(client, &new_w, slot_lower, &tok, raw_entry).await
        {
            return Some((new_w, new_r, "open_token", ok));
        }
    }
    if let Ok(Some(fresh)) = sync_client::get_post_salt(client, &new_w, slot_lower).await {
        if let Ok(ticket) = derive_personal_post_ticket(my_ed_sk, recipient_pk, &fresh.salt) {
            if let Ok(ok) =
                sync_client::post_deposit(client, &new_w, slot_lower, &ticket, raw_entry).await
            {
                return Some((new_w, new_r, "personal", ok));
            }
        }
    }
    if let Some(tok) = card_open_token {
        if let Ok(ok) = sync_client::post_deposit(client, &new_w, slot_lower, &tok, raw_entry).await
        {
            return Some((new_w, new_r, "open_token", ok));
        }
    }
    None
}

/// Priority class for outgoing PoST envelopes (0 = highest, 3 = own low-prio gossip, 4 = relayed gossip).
/// Stored implicitly via encrypted `msg_id` prefixes (zero disk-schema migration; legacy bare UUIDs stay level 2).
pub(crate) fn outbox_entry_priority(entry: &crate::state::PostOutboxEntry) -> u8 {
    match entry.message_class {
        crate::state::OutboxMessageClass::ValueTransfer => 0,
        crate::state::OutboxMessageClass::ClaimBearing => 1,
        crate::state::OutboxMessageClass::Control => {
            if entry.msg_id.starts_with(POST_GUARDIAN_PREFIX)
                || entry.msg_id.starts_with(POST_RESOLUTION_PREFIX)
                || entry.msg_id.starts_with(POST_RECEIPT_PREFIX)
            {
                1
            } else if entry
                .msg_id
                .starts_with(super::postbox_update::POSTBOX_UPDATE_DIRECT_PREFIX)
                || entry.msg_id.starts_with(POST_WOT_HANDSHAKE_PREFIX)
            {
                3
            } else if entry
                .msg_id
                .starts_with(super::postbox_update::POSTBOX_UPDATE_RELAY_PREFIX)
            {
                4
            } else {
                // Normal Control: chat, payment request, or legacy bare-UUID Control (TEMP-COMPAT(v0.13.1)).
                2
            }
        }
    }
}

/// Returns `true` iff any **undeposited** high/normal priority entry (levels 0..=2) is waiting
/// and not currently paused behind a recipient-scoped HTTP `507` auto-cooldown.
pub(crate) fn has_undeposited_urgent_outbox(
    post_state: &crate::state::StoredPostState,
    state: &AppState,
    now: std::time::Instant,
) -> bool {
    let now_secs = sync_client::current_unix_timestamp();
    post_state.outbox_entries.iter().any(|e| {
        if e.deposited_server_count > 0
            || outbox_entry_priority(e) > 2
            || e.manual_received_confirmed_at.is_some()
        {
            return false;
        }
        if super::is_outbox_entry_throttled(e, now_secs) {
            return false;
        }
        let can_rcpt = crate::state::canonicalize_did(&e.recipient_did)
            .unwrap_or_else(|_| e.recipient_did.trim().to_string());
        !state.is_recipient_post_507_cooling_down(&can_rcpt, now)
    })
}

fn sync_error_to_deposit_code(err: &crate::sync_client::SyncClientError) -> &'static str {
    use crate::sync_client::SyncClientError;
    match err {
        SyncClientError::Transport(_) => "error.sync.unreachable",
        SyncClientError::RateLimited { .. } => "error.sync.rateLimitedDeposit",
        SyncClientError::HttpStatus {
            status, snippet, ..
        } => match *status {
            401 | 403 => "error.sync.unauthorized",
            409 | 412 => "error.sync.conflict",
            413 => "error.sync.payloadTooLarge",
            429 => "error.sync.rateLimitedDeposit",
            507 => {
                if snippet.contains("open_token_quota_exceeded") {
                    "error.sync.openTokenQuotaExceeded"
                } else if snippet.contains("ticket_quota_exceeded") {
                    "error.sync.ticketQuotaExceeded"
                } else {
                    "error.sync.inboxFull"
                }
            }
            s if s >= 500 => "error.sync.unreachable",
            _ => "error.sync.uploadFailed",
        },
        SyncClientError::LocalValidation(_) => "error.sync.localValidation",
        SyncClientError::InvalidPayload(_) | SyncClientError::UnsupportedFutureFormat { .. } => {
            "error.sync.invalidPayload"
        }
        SyncClientError::ResponseTooLarge { .. } | SyncClientError::ServerRevoked { .. } => {
            "error.sync.uploadFailed"
        }
    }
}

/// Deposits queued un-deposited outbox entries into their respective recipient sync inboxes
/// via `GET ?post_salt` + DH ticket (or `open_token`) + `POST ?post_deposit&slot=<slot_hex64>`.
pub(crate) async fn flush_post_slots_impl(
    state: &AppState,
    session: &SessionToken,
    post_state: &mut StoredPostState,
    extra_recipient_did: Option<&str>,
    extra_recipient_syncs: &[FrontendSyncDescriptor],
    password: Option<&str>,
) -> FlushPostSlotsOutcome {
    flush_post_slots_impl_inner(
        state,
        session,
        post_state,
        extra_recipient_did,
        extra_recipient_syncs,
        password,
        None,
    )
    .await
}

async fn flush_post_slots_impl_inner(
    state: &AppState,
    session: &SessionToken,
    post_state: &mut StoredPostState,
    extra_recipient_did: Option<&str>,
    extra_recipient_syncs: &[FrontendSyncDescriptor],
    password: Option<&str>,
    force_retry_tag: Option<[u8; 16]>,
) -> FlushPostSlotsOutcome {
    let mut unresolved_hint_tags = std::collections::HashSet::new();
    for entry in &mut post_state.outbox_entries {
        if !state.is_generation_current(session.generation) {
            break;
        }
        let is_forced = force_retry_tag.is_some_and(|t| t == entry.entry.tag16);
        if (entry.deposited_server_count > 0 && !is_forced) || entry.target_syncs.is_empty() {
            continue;
        }
        let needs_hint_resolution = entry
            .target_syncs
            .iter()
            .any(|d| d.read_url.trim().is_empty() || d.drop_pub.trim().is_empty());
        if !needs_hint_resolution {
            continue;
        }
        let raw_hints: Vec<FrontendSyncDescriptor> =
            entry.target_syncs.iter().cloned().map(Into::into).collect();
        let resolved = resolve_partial_sync_hints_session(raw_hints).await;
        if resolved.iter().any(|d| {
            !is_endpoint_revoked(&d.status)
                && (d.read_url.trim().is_empty() || d.drop_pub.trim().is_empty())
                && sync_client::validate_sync_url(d.write_url.trim()).is_ok()
                && d.slot_id
                    .as_deref()
                    .map(str::trim)
                    .is_some_and(is_valid_slot_hex64)
        }) {
            unresolved_hint_tags.insert(entry.entry.tag16);
        }
        entry.target_syncs = resolved.into_iter().map(Into::into).collect();
    }

    let mut flush_ctx = match collect_flush_context(
        state,
        session,
        post_state,
        extra_recipient_did,
        extra_recipient_syncs,
        password,
    ) {
        Ok(ctx) => ctx,
        Err(err) => {
            return FlushPostSlotsOutcome {
                errors: vec![err.clone()],
                global_errors: vec![err],
                ..Default::default()
            };
        }
    };

    let client = sync_client::create_sync_http_client();
    let mut deposited_to = 0usize;
    let mut recipient_deposited_to = 0usize;
    let mut errors = Vec::new();
    let mut errors_by_tag: std::collections::HashMap<[u8; 16], Vec<String>> =
        std::collections::HashMap::new();
    let mut max_retry_after_secs: Option<u64> = None;
    let mut health_updates: Vec<(String, bool)> = Vec::new();
    let mut recipient_uploaded_tags = std::collections::HashSet::new();
    let mut uploaded_counts_by_tag = std::collections::HashMap::new();
    let mut recipient_uploaded_counts_by_tag = std::collections::HashMap::new();
    let mut direct_contact_tags = std::collections::HashSet::new();
    let mut deferred_tags = std::collections::HashSet::new();
    let mut salt_cache_dirty = false;
    let mut full_recipient_servers: std::collections::HashMap<(String, String), &'static str> =
        std::collections::HashMap::new();
    let mut relay_sent_per_recipient: std::collections::HashSet<String> =
        std::collections::HashSet::new();
    let recipients_with_pending_value: std::collections::HashSet<String> = post_state
        .outbox_entries
        .iter()
        .filter(|e| {
            e.deposited_server_count == 0
                && e.message_class == crate::state::OutboxMessageClass::ValueTransfer
                && e.manual_received_confirmed_at.is_none()
                && !super::is_outbox_entry_throttled(e, flush_ctx.now_secs)
        })
        .map(|e| {
            crate::state::canonicalize_did(&e.recipient_did)
                .unwrap_or_else(|_| e.recipient_did.trim().to_string())
        })
        .collect();
    let flush_now_instant = std::time::Instant::now();

    // Sort indices only so post_state.outbox_entries is not mutated on no-op sync passes.
    let mut order: Vec<usize> = (0..post_state.outbox_entries.len()).collect();
    order.sort_by_key(|&i| (outbox_entry_priority(&post_state.outbox_entries[i]), i));

    for idx in order {
        let entry = &mut post_state.outbox_entries[idx];
        if !state.is_generation_current(session.generation) {
            break;
        }
        let can_rcpt = crate::state::canonicalize_did(&entry.recipient_did)
            .unwrap_or_else(|_| entry.recipient_did.trim().to_string());
        if flush_ctx.direct_contact_dids.contains(&can_rcpt) {
            direct_contact_tags.insert(entry.entry.tag16);
        }
        let is_forced_retry = force_retry_tag.is_some_and(|t| t == entry.entry.tag16);
        if entry.deposited_server_count > 0 && !is_forced_retry {
            continue;
        }
        // Throttle automatic retries for undeposited ValueTransfer entries aged >= 7 days to 1x/day.
        // Manual retries (is_forced_retry) and fresh postbox_update resets bypass this throttle.
        if !is_forced_retry && super::is_outbox_entry_throttled(entry, flush_ctx.now_secs) {
            deferred_tags.insert(entry.entry.tag16);
            continue;
        }
        let entry_prio = outbox_entry_priority(entry);
        // Protect value/recovery traffic: defer silent low-priority gossip (pbupd-/pbrel-/wot-)
        // whenever a payment is queued for this recipient, a 507 cooldown is active, or space_low is set.
        if entry_prio >= 3
            && !is_forced_retry
            && (recipients_with_pending_value.contains(&can_rcpt)
                || state.is_recipient_post_507_cooling_down(&can_rcpt, flush_now_instant)
                || state.is_recipient_post_space_low(&can_rcpt, flush_now_instant))
        {
            deferred_tags.insert(entry.entry.tag16);
            continue;
        }
        let is_relay = entry
            .msg_id
            .starts_with(super::postbox_update::POSTBOX_UPDATE_RELAY_PREFIX);
        if is_relay && relay_sent_per_recipient.contains(&can_rcpt) {
            deferred_tags.insert(entry.entry.tag16);
            continue;
        }
        if entry.message_class.requires_outflow_guard()
            && (flush_ctx.value_outflow_blocked
                || flush_ctx
                    .blocked_offender_dids
                    .contains(entry.recipient_did.trim()))
        {
            deferred_tags.insert(entry.entry.tag16);
            record_entry_error(
                &mut errors,
                &mut errors_by_tag,
                entry.entry.tag16,
                "error.security.outflowBlocked".to_string(),
            );
            continue;
        }

        let validated_rcpt = match ValidatedUserId::parse(&entry.recipient_did) {
            Ok(v) => v,
            Err(e) => {
                record_entry_error(
                    &mut errors,
                    &mut errors_by_tag,
                    entry.entry.tag16,
                    format!("Invalid recipient DID {}: {}", entry.recipient_did, e),
                );
                continue;
            }
        };
        let recipient_pk = validated_rcpt.public_key();
        let raw_entry = match encode_post_box_entry(&entry.entry) {
            Ok(bytes) => bytes,
            Err(e) => {
                record_entry_error(
                    &mut errors,
                    &mut errors_by_tag,
                    entry.entry.tag16,
                    format!("Failed to encode PostBoxEntry: {}", e),
                );
                continue;
            }
        };

        let explicit_open_token = entry
            .target_open_token_b64
            .as_deref()
            .and_then(|s| decode_open_token_b64(s).ok());
        let card_open_token = flush_ctx.open_tokens_by_recipient.get(&can_rcpt).copied();

        let candidate_targets = flush_ctx
            .targets_by_recipient
            .get(&can_rcpt)
            .cloned()
            .unwrap_or_default();
        if candidate_targets.is_empty() {
            deferred_tags.insert(entry.entry.tag16);
            let err_code = if unresolved_hint_tags.contains(&entry.entry.tag16) {
                "error.sync.unreachable"
            } else {
                "error.sync.noRecipientAddress"
            };
            record_entry_error(
                &mut errors,
                &mut errors_by_tag,
                entry.entry.tag16,
                err_code.to_string(),
            );
            continue;
        }

        let mut deposited_for_entry = 0usize;
        let mut attempted_target = false;
        for target in candidate_targets {
            if deposited_for_entry >= 2 || !state.is_generation_current(session.generation) {
                break;
            }
            let Some(slot_hex64) = target.slot_id.as_deref().map(str::trim) else {
                continue;
            };
            if !is_valid_slot_hex64(slot_hex64) {
                continue;
            }
            let slot_lower = slot_hex64.to_ascii_lowercase();
            let norm_target_url = normalize_sync_url(&target.write_url);
            if let Some(&full_code) =
                full_recipient_servers.get(&(can_rcpt.clone(), norm_target_url.clone()))
            {
                if !is_forced_retry {
                    record_entry_error(
                        &mut errors,
                        &mut errors_by_tag,
                        entry.entry.tag16,
                        full_code.to_string(),
                    );
                    continue;
                }
            }
            if !is_forced_retry {
                if let Some(code) = state.post_507_cooldown_code(
                    &can_rcpt,
                    &target.write_url,
                    flush_now_instant,
                ) {
                    record_entry_error(
                        &mut errors,
                        &mut errors_by_tag,
                        entry.entry.tag16,
                        code.to_string(),
                    );
                    continue;
                }
            }
            if state.is_origin_cooling_down(&target.write_url, flush_now_instant) {
                record_entry_error(
                    &mut errors,
                    &mut errors_by_tag,
                    entry.entry.tag16,
                    "error.sync.rateLimitedDeposit".to_string(),
                );
                continue;
            }

            let c_key = salt_cache_key(&target.write_url, &slot_lower);
            attempted_target = true;
            let mut deposit_res: Option<
                Result<sync_client::PostDepositResponse, sync_client::SyncClientError>,
            > = None;
            let mut ticket_kind: &'static str = "personal";

            // Always try personal DH ticket FIRST so address-book contacts never waste the stranger open_token pool.
            let cached_salt = flush_ctx
                .poll_cache
                .peer_post_salt_cache
                .get(&c_key)
                .filter(|s| {
                    flush_ctx.now_secs.saturating_sub(s.fetched_at) <= PEER_SALT_CACHE_TTL_SECS
                })
                .map(|s| s.salt);

            let (salt_opt, used_cached) = if let Some(s) = cached_salt {
                (Some(s), true)
            } else {
                match sync_client::get_post_salt(&client, &target.write_url, &slot_lower).await {
                    Ok(Some(resp)) => {
                        flush_ctx.poll_cache.peer_post_salt_cache.insert(
                            c_key.clone(),
                            crate::state::CachedPeerPostSalt {
                                salt: resp.salt,
                                fetched_at: flush_ctx.now_secs,
                            },
                        );
                        salt_cache_dirty = true;
                        (Some(resp.salt), false)
                    }
                    Ok(None) => (None, false),
                    Err(e) => {
                        deposit_res = Some(Err(e));
                        (None, false)
                    }
                }
            };

            if deposit_res.is_none() {
                if let Some(salt) = salt_opt {
                    match derive_personal_post_ticket(
                        &flush_ctx.id_ctx.my_ed_sk,
                        recipient_pk,
                        &salt,
                    ) {
                        Ok(raw_ticket) => {
                            let res = sync_client::post_deposit(
                                &client,
                                &target.write_url,
                                &slot_lower,
                                &raw_ticket,
                                &raw_entry,
                            )
                            .await;
                            if used_cached
                                && res.as_ref().err().and_then(|e| e.http_status()) == Some(403)
                            {
                                flush_ctx.poll_cache.peer_post_salt_cache.remove(&c_key);
                                salt_cache_dirty = true;
                                match sync_client::get_post_salt(
                                    &client,
                                    &target.write_url,
                                    &slot_lower,
                                )
                                .await
                                {
                                    Ok(Some(fresh)) => {
                                        flush_ctx.poll_cache.peer_post_salt_cache.insert(
                                            c_key.clone(),
                                            crate::state::CachedPeerPostSalt {
                                                salt: fresh.salt,
                                                fetched_at: flush_ctx.now_secs,
                                            },
                                        );
                                        if let Ok(fresh_ticket) = derive_personal_post_ticket(
                                            &flush_ctx.id_ctx.my_ed_sk,
                                            recipient_pk,
                                            &fresh.salt,
                                        ) {
                                            deposit_res = Some(
                                                sync_client::post_deposit(
                                                    &client,
                                                    &target.write_url,
                                                    &slot_lower,
                                                    &fresh_ticket,
                                                    &raw_entry,
                                                )
                                                .await,
                                            );
                                        }
                                    }
                                    Ok(None) => {}
                                    Err(e) => {
                                        deposit_res = Some(Err(e));
                                    }
                                }
                            } else {
                                deposit_res = Some(res);
                            }
                        }
                        Err(e) => {
                            record_entry_error(
                                &mut errors,
                                &mut errors_by_tag,
                                entry.entry.tag16,
                                format!("DH ticket derivation failed: {}", e),
                            );
                        }
                    }
                }

                // Fallback to open_token ONLY when no salt exists or personal ticket was rejected with 403.
                let should_try_open_token = match &deposit_res {
                    None => true,
                    Some(Err(e)) if e.http_status() == Some(403) => true,
                    _ => false,
                };
                if should_try_open_token {
                    if let Some(tok) = explicit_open_token {
                        ticket_kind = "open_token";
                        let res = sync_client::post_deposit(
                            &client,
                            &target.write_url,
                            &slot_lower,
                            &tok,
                            &raw_entry,
                        )
                        .await;
                        deposit_res = Some(res);
                    }
                    let try_card_fallback = match &deposit_res {
                        None => true,
                        Some(Err(e)) if e.http_status() == Some(403) => true,
                        _ => false,
                    };
                    if try_card_fallback {
                        if let Some(tok) = card_open_token.filter(|c| explicit_open_token != Some(*c))
                        {
                            ticket_kind = "open_token";
                            deposit_res = Some(
                                sync_client::post_deposit(
                                    &client,
                                    &target.write_url,
                                    &slot_lower,
                                    &tok,
                                    &raw_entry,
                                )
                                .await,
                            );
                        }
                    }
                }
            }

            let mut effective_health_url = target.write_url.clone();
            if let Some(Err(sync_client::SyncClientError::ServerRevoked {
                notice: Some(ref notice),
                ..
            })) = deposit_res
            {
                if let Some((new_w, new_r, relocated_ticket_kind, ok_resp)) =
                    try_follow_post_410_relocation(
                    &client,
                    &target,
                    notice,
                    &slot_lower,
                    explicit_open_token,
                    card_open_token,
                    &flush_ctx.id_ctx.my_ed_sk,
                    recipient_pk,
                    &raw_entry,
                )
                .await
                {
                    let _ = state.with_session(session, |service| {
                        let mut batch = crate::state::ProfileBatchCommit::new();
                        let _ =
                            crate::services::sync_engine::apply_verified_relocations_to_local_stores(
                                state,
                                service,
                                password,
                                &[crate::services::sync_engine::VerifiedRelocation {
                                    old_write_url: target.write_url.clone(),
                                    old_read_url: target.read_url.clone(),
                                    new_write_url: new_w.clone(),
                                    new_read_url: new_r.clone(),
                                    drop_pub: target.drop_pub.clone(),
                                }],
                                flush_ctx.now_secs,
                                &mut batch,
                            );
                        let _ = batch.commit(state, service, password);
                        Ok(())
                    });
                    // Keep in-memory salt cache consistent with persisted cache eviction.
                    let old_prefix = format!("{}|", normalize_sync_url(&target.write_url));
                    let before_len = flush_ctx.poll_cache.peer_post_salt_cache.len();
                    flush_ctx
                        .poll_cache
                        .peer_post_salt_cache
                        .retain(|k, _| !k.starts_with(&old_prefix));
                    if flush_ctx.poll_cache.peer_post_salt_cache.len() != before_len {
                        salt_cache_dirty = true;
                    }
                    effective_health_url = new_w;
                    ticket_kind = relocated_ticket_kind;
                    deposit_res = Some(Ok(ok_resp));
                }
            }

            match deposit_res {
                Some(Ok(ok_resp)) => {
                    state.clear_post_507_cooldown(&can_rcpt, &effective_health_url);
                    if ticket_kind == "personal" {
                        state.set_post_space_low(
                            &can_rcpt,
                            &effective_health_url,
                            ok_resp.space_low,
                            POST_SPACE_LOW_TTL_SECS,
                        );
                    }
                    deposited_for_entry += 1;
                    deposited_to += 1;
                    recipient_deposited_to += 1;
                    recipient_uploaded_tags.insert(entry.entry.tag16);
                    *uploaded_counts_by_tag.entry(entry.entry.tag16).or_insert(0) += 1;
                    *recipient_uploaded_counts_by_tag
                        .entry(entry.entry.tag16)
                        .or_insert(0) += 1;
                    log::info!(
                        "Deposited PoST box tag={}.. to {} (slot={}..)",
                        &entry.tag16_hex[..entry.tag16_hex.len().min(8)],
                        super::format_log_host(&effective_health_url),
                        &slot_lower[..slot_lower.len().min(8)]
                    );
                    health_updates.push((effective_health_url, true));
                }
                Some(Err(err)) => {
                    if err.http_status() == Some(410)
                        && flush_ctx
                            .poll_cache
                            .peer_post_salt_cache
                            .remove(&c_key)
                            .is_some()
                    {
                        salt_cache_dirty = true;
                    }
                    let is_open_token_ip_quota = matches!(
                        &err,
                        sync_client::SyncClientError::RateLimited { snippet, .. }
                            if snippet.contains("open_token_ip_quota_exceeded")
                    );
                    // HTTP 507 on a recipient postbox slot is a per-ticket/inbox quota error,
                    // not proof that our entire sync host is globally out of disk space.
                    if !is_open_token_ip_quota && err.http_status() != Some(507) {
                        state.record_origin_cooldown_for_sync_error(&target.write_url, &err);
                    }
                    if let Some(secs) = err.retry_after_secs() {
                        max_retry_after_secs =
                            Some(max_retry_after_secs.map_or(secs, |prev| prev.max(secs)));
                    }
                    let status = err.http_status();
                    let code = sync_error_to_deposit_code(&err);
                    if matches!(status, Some(507)) {
                        full_recipient_servers
                            .insert((can_rcpt.clone(), norm_target_url.clone()), code);
                        state.record_post_507_cooldown(
                            &can_rcpt,
                            &target.write_url,
                            POST_507_AUTO_COOLDOWN_SECS,
                            code,
                        );
                        health_updates.push((target.write_url.clone(), true));
                    } else if !err.is_local_validation()
                        && !matches!(status, Some(401 | 403 | 404 | 429))
                    {
                        health_updates.push((target.write_url.clone(), false));
                    }
                    warn!(
                        "POST ?post_deposit tag={}.. ticket={} to {} (slot={}..) failed ({}): {}",
                        &entry.tag16_hex[..entry.tag16_hex.len().min(8)],
                        ticket_kind,
                        super::format_log_host(&target.write_url),
                        &slot_lower[..slot_lower.len().min(8)],
                        code,
                        err
                    );
                    record_entry_error(
                        &mut errors,
                        &mut errors_by_tag,
                        entry.entry.tag16,
                        code.to_string(),
                    );
                }
                None => {
                    record_entry_error(
                        &mut errors,
                        &mut errors_by_tag,
                        entry.entry.tag16,
                        "error.sync.unauthorized".to_string(),
                    );
                }
            }
        }

        if attempted_target
            && entry.message_class == crate::state::OutboxMessageClass::ValueTransfer
            && deposited_for_entry == 0
        {
            entry.last_attempt_at = Some(flush_ctx.now_secs);
        }
        if deposited_for_entry > 0 {
            entry.deposited_server_count =
                entry.deposited_server_count.max(deposited_for_entry as u32);
            if is_relay {
                relay_sent_per_recipient.insert(can_rcpt);
            }
        } else {
            deferred_tags.insert(entry.entry.tag16);
        }
    }

    // Control entries never receive delivery receipts; prune them immediately once deposited
    // to prevent unbounded encrypted outbox bloat in backups.
    let mut pruned_tags = std::mem::take(&mut post_state.pruned_outbox_tag16s);
    post_state.outbox_entries.retain(|entry| {
        if entry.message_class == crate::state::OutboxMessageClass::Control
            && entry.deposited_server_count > 0
        {
            super::push_pruned_outbox_tag16(&mut pruned_tags, entry.tag16_hex.clone());
            false
        } else {
            true
        }
    });
    post_state.pruned_outbox_tag16s = pruned_tags;

    if !health_updates.is_empty() {
        let _ = state.with_session(session, |service| {
            state.record_contact_sync_health_batch(
                service,
                &health_updates,
                flush_ctx.now_secs,
                password,
            );
            Ok(())
        });
    }

    if salt_cache_dirty {
        while flush_ctx.poll_cache.peer_post_salt_cache.len() > 500 {
            if let Some(oldest_k) = flush_ctx
                .poll_cache
                .peer_post_salt_cache
                .iter()
                .min_by_key(|(_, v)| v.fetched_at)
                .map(|(k, _)| k.clone())
            {
                flush_ctx.poll_cache.peer_post_salt_cache.remove(&oldest_k);
            } else {
                break;
            }
        }
        let _ = merge_and_save_post_poll_cache(
            state,
            session,
            &flush_ctx.baseline_poll_cache,
            &mut flush_ctx.poll_cache,
            password,
        );
    }

    let deferred_count = deferred_tags.len();
    FlushPostSlotsOutcome {
        deposited_to,
        recipient_deposited_to,
        recipient_uploaded_tags,
        uploaded_counts_by_tag,
        recipient_uploaded_counts_by_tag,
        direct_contact_tags,
        deferred_tags,
        deferred_count,
        errors,
        global_errors: Vec::new(),
        errors_by_tag,
        max_retry_after_secs,
    }
}

async fn persist_and_flush_post_box(
    state: &AppState,
    session: &SessionToken,
    baseline: &StoredPostState,
    post_state: &mut StoredPostState,
    msg_id: String,
    password: Option<&str>,
) -> Result<FrontendPostDepositResult, FrontendError> {
    persist_and_flush_post_box_with_retry(state, session, baseline, post_state, msg_id, None, password).await
}

async fn persist_and_flush_post_box_with_retry(
    state: &AppState,
    session: &SessionToken,
    baseline: &StoredPostState,
    post_state: &mut StoredPostState,
    msg_id: String,
    force_retry_tag: Option<[u8; 16]>,
    password: Option<&str>,
) -> Result<FrontendPostDepositResult, FrontendError> {
    let target_tag16 = post_state
        .outbox_entries
        .iter()
        .find(|e| e.msg_id == msg_id)
        .map(|e| e.entry.tag16);

    // Persist the sealed outbox entry BEFORE network flush so slow or unreachable
    // sync servers never lose an outgoing transfer box if the app closes.
    merge_and_save_post_state(state, session, baseline, post_state, password)?;
    let mid_baseline = post_state.clone();

    let outcome = flush_post_slots_impl_inner(
        state,
        session,
        post_state,
        None,
        &[],
        password,
        force_retry_tag,
    )
    .await;
    if !outcome.errors.is_empty() || outcome.deferred_count > 0 {
        warn!(
            "Post deposit status: deposited={}, recipient_deposited={}, deferred={}, failed={}",
            outcome.deposited_to,
            outcome.recipient_deposited_to,
            outcome.deferred_count,
            outcome.errors.len()
        );
    }
    merge_and_save_post_state(state, session, &mid_baseline, post_state, password)?;

    let target_deposited_to = target_tag16
        .and_then(|t| outcome.uploaded_counts_by_tag.get(&t).copied())
        .unwrap_or(0);
    let target_recipient_deposited_to = target_tag16
        .and_then(|t| outcome.recipient_uploaded_counts_by_tag.get(&t).copied())
        .unwrap_or(0);
    let queued_for_next_flush = target_deposited_to == 0
        && target_tag16.is_some_and(|t| outcome.deferred_tags.contains(&t));
    let mut errors = outcome.errors_for_tag(target_tag16);
    let (deposited_to, recipient_deposited_to) =
        if outcome.deposited_to > 0 && target_deposited_to == 0 && !queued_for_next_flush {
            warn!(
                "Message {} was excluded or omitted during PoST flush and not deposited",
                msg_id
            );
            errors.push("error.sync.uploadFailed".to_string());
            (0, 0)
        } else {
            (target_deposited_to, target_recipient_deposited_to)
        };

    let is_direct_contact = target_tag16.is_some_and(|t| outcome.direct_contact_tags.contains(&t));
    let delivery_status = resolve_delivery_status(is_direct_contact, recipient_deposited_to);

    Ok(FrontendPostDepositResult {
        deposited_to,
        recipient_deposited_to,
        msg_id,
        deferred_count: outcome.deferred_count,
        queued_for_next_flush,
        delivery_status,
        errors,
    })
}

/// Deposits a previously created outgoing transfer bundle (verbatim bytes) into the recipient's
/// sync inbox using an already-authorized session without re-consuming a one-shot PIN grant.
pub(crate) async fn deposit_transfer_to_post_with_hints_session(
    session: &SessionToken,
    bundle_id: String,
    recipient_open_token_b64: Option<String>,
    recipient_syncs: Vec<FrontendSyncDescriptor>,
    password: Option<&str>,
    state: &AppState,
) -> Result<FrontendPostDepositResult, FrontendError> {
    let (record, bundle_bytes, voucher_deadline_at) = state.with_session_required(
        session,
        "Active wallet session changed before PoST deposit",
        |service| {
            let history = state
                .load_history_from_disk(service, password)
                .map_err(FrontendError::from)?;
            let record = history
                .into_iter()
                .find(|r| r.bundle_id == bundle_id || r.id == bundle_id)
                .ok_or_else(|| {
                    FrontendError::from(format!(
                        "Transaction record with bundle_id {} not found",
                        bundle_id
                    ))
                })?;
            if record.direction == "sent" && record.acknowledged_at.is_some() {
                return Ok((record, Vec::new(), None));
            }
            let recipient_refs = [record.recipient_id.as_str()];
            let preflight = crate::services::preflight::ValueOutflowPreflight {
                require_restore_reconciled: true,
                check_known_offender_dids: &recipient_refs,
                check_blocking_intent_local_ids: &[],
                check_anchor_id_quorum_health: None,
                preverified_anchor_manifest: None,
            };
            crate::services::preflight::run_value_outflow_preflight(
                state, service, password, &preflight,
            )?;
            let bundle_bytes =
                crate::state::get_outgoing_bundle_bytes(service, &record.bundle_id, password)?
                    .filter(|b| !b.is_empty())
                    .ok_or_else(|| {
                        FrontendError::from(
                            "Outgoing bundle bytes not found (expired or not retained)".to_string(),
                        )
                    })?;
            let voucher_deadline_at =
                super::resolve_voucher_courtesy_deadline_secs(service, &record.involved_vouchers);
            Ok((record, bundle_bytes, voucher_deadline_at))
        },
    )?;

    if record.direction == "sent" && record.acknowledged_at.is_some() {
        return Ok(FrontendPostDepositResult {
            deposited_to: 1,
            recipient_deposited_to: 1,
            msg_id: String::new(),
            deferred_count: 0,
            queued_for_next_flush: false,
            delivery_status: "acknowledged".to_string(),
            errors: Vec::new(),
        });
    }

    let clean_syncs =
        sanitize_hint_descriptors_for_outbox(&recipient_syncs, humoco_market::MAX_CARD_DROPS);

    let _post_guard = state.post_op_lock.lock().await;
    let mut post_state = load_post_state_for_session(state, session, password)?;
    let baseline = post_state.clone();

    let (msg_id, force_retry_tag) = if let Some(existing) = post_state.outbox_entries.iter_mut().find(|e| {
        e.bundle_id.as_deref() == Some(&bundle_id)
            || e.bundle_id.as_deref() == Some(&record.bundle_id)
    }) {
        if existing.target_open_token_b64.is_none() && recipient_open_token_b64.is_some() {
            existing.target_open_token_b64 = recipient_open_token_b64;
        }
        if existing.target_syncs.is_empty() && !clean_syncs.is_empty() {
            existing.target_syncs = clean_syncs.clone().into_iter().map(Into::into).collect();
        }
        if existing.voucher_deadline_at.is_none() {
            existing.voucher_deadline_at = voucher_deadline_at;
        }
        if existing.manual_received_confirmed_at.is_none() {
            existing.manual_received_confirmed_at = record.manual_received_confirmed_at;
        }
        existing.last_attempt_at = None;
        let forced = Some(existing.entry.tag16);
        (existing.msg_id.clone(), forced)
    } else {
        let validated_recipient =
            ValidatedUserId::parse(&record.recipient_id).map_err(FrontendError::from)?;
        let recipient_ed_pk = validated_recipient.public_key();
        let signing_ctx = load_post_signing_context_for_session(state, session, password)?;
        let now_secs = sync_client::current_unix_timestamp();
        let fresh_msg_id = uuid::Uuid::new_v4().to_string();

        super::enqueue_post_envelope_with_target(
            &mut post_state,
            &signing_ctx.identity.user_id,
            &signing_ctx.sync_ctx.my_ed_sk,
            validated_recipient.as_str(),
            recipient_ed_pk,
            fresh_msg_id.clone(),
            Some(record.bundle_id.clone()),
            crate::state::OutboxMessageClass::ValueTransfer,
            &signing_ctx.own_reply_syncs,
            bundle_bytes, // EXACT bytes! Never call create_transfer_bundle!
            now_secs,
            recipient_open_token_b64,
            clean_syncs,
        )?;
        if let Some(created) = post_state
            .outbox_entries
            .iter_mut()
            .find(|e| e.msg_id == fresh_msg_id)
        {
            created.voucher_deadline_at = voucher_deadline_at;
            created.manual_received_confirmed_at = record.manual_received_confirmed_at;
            log::info!(
                "Queued PoST transfer bundle={}.. tag={}..",
                &record.bundle_id[..record.bundle_id.len().min(12)],
                &created.tag16_hex[..created.tag16_hex.len().min(8)]
            );
        }
        (fresh_msg_id, None)
    };

    persist_and_flush_post_box_with_retry(
        state,
        session,
        &baseline,
        &mut post_state,
        msg_id,
        force_retry_tag,
        password,
    )
    .await
}

/// Deposits a previously created outgoing transfer bundle (verbatim bytes) into Post slots
/// using an already-authorized session without re-consuming a one-shot PIN grant.
pub(crate) async fn deposit_transfer_to_post_with_session(
    session: &SessionToken,
    bundle_id: String,
    password: Option<&str>,
    state: &AppState,
) -> Result<FrontendPostDepositResult, FrontendError> {
    deposit_transfer_to_post_with_hints_session(
        session,
        bundle_id,
        None,
        Vec::new(),
        password,
        state,
    )
    .await
}

pub async fn deposit_transfer_to_post_with_hints_impl(
    bundle_id: String,
    recipient_open_token_b64: Option<String>,
    recipient_syncs: Vec<FrontendSyncDescriptor>,
    password: Option<String>,
    state: &AppState,
) -> Result<FrontendPostDepositResult, FrontendError> {
    let (session, resolved_pw) = state.authorize_and_begin_session_secret(
        crate::state::RequiredAccess::DailyPay,
        password.as_deref(),
    )?;
    let pw = resolved_pw.as_deref().map(String::as_str);
    deposit_transfer_to_post_with_hints_session(
        &session,
        bundle_id,
        recipient_open_token_b64,
        recipient_syncs,
        pw,
        state,
    )
    .await
}

/// Deposits a previously created outgoing transfer bundle (verbatim bytes) into Post slots.
pub async fn deposit_transfer_to_post_impl(
    bundle_id: String,
    password: Option<String>,
    state: &AppState,
) -> Result<FrontendPostDepositResult, FrontendError> {
    let (session, resolved_pw) = state.authorize_and_begin_session_secret(
        crate::state::RequiredAccess::DailyPay,
        password.as_deref(),
    )?;
    let pw = resolved_pw.as_deref().map(String::as_str);
    deposit_transfer_to_post_with_session(&session, bundle_id, pw, state).await
}

/// Sends a voucher co-signing request container to a guarantor via Post.
///
/// The `container_bytes` payload is already a signed, AEAD-encrypted Core `SecureContainer`
/// (`SigningRequestBundle`) carrying the voucher together with its anchor manifest and
/// delegations inside the ciphertext.
const SENT_SIGN_REQUEST_TTL_SECS: u64 = 30 * 86_400;
const MAX_SENT_SIGN_REQUEST_VOUCHERS: usize = 200;
const MAX_SENT_SIGN_REQUEST_VOUCHER_ID_LEN: usize = 128;
const MAX_SENT_SIGN_REQUEST_RECIPIENTS_PER_VOUCHER: usize = 50;

fn record_sent_sign_request_for_session(
    voucher_id: &str,
    recipient_did: &str,
    channel: &str,
    session: &crate::session::SessionToken,
    pw: Option<&str>,
    state: &AppState,
) -> Result<(), FrontendError> {
    let vid = voucher_id.trim();
    if vid.is_empty() {
        return Ok(());
    }
    if vid.len() > MAX_SENT_SIGN_REQUEST_VOUCHER_ID_LEN {
        return Err(FrontendError::from("Invalid voucher ID".to_string()));
    }
    let validated_recipient = ValidatedUserId::parse(recipient_did).map_err(FrontendError::from)?;
    let did = validated_recipient.as_str().to_string();
    let ch = match channel {
        "postbox" | "file" => channel.to_string(),
        _ => {
            return Err(FrontendError::from(
                "Invalid signing request channel".to_string(),
            ))
        }
    };
    let now_secs = sync_client::current_unix_timestamp();
    state.with_session_required(
        session,
        "Active wallet session changed before recording signing request",
        |service| {
            let mut map: crate::models::SentSignRequestsMap = crate::state::load_store_or_default(
                service,
                crate::state::STORE_SENT_SIGN_REQUESTS,
                pw,
            )
            .map_err(FrontendError::from)?;
            let cutoff = now_secs.saturating_sub(SENT_SIGN_REQUEST_TTL_SECS);
            map.retain(|_, recipients| {
                recipients.retain(|_, entry| entry.sent_at >= cutoff);
                !recipients.is_empty()
            });
            while !map.contains_key(vid) && map.len() >= MAX_SENT_SIGN_REQUEST_VOUCHERS {
                if let Some(oldest_key) = map
                    .iter()
                    .min_by_key(|(_, recs)| recs.values().map(|e| e.sent_at).max().unwrap_or(0))
                    .map(|(k, _)| k.clone())
                {
                    map.remove(&oldest_key);
                } else {
                    break;
                }
            }
            let entry_map = map.entry(vid.to_string()).or_default();
            while !entry_map.contains_key(&did)
                && entry_map.len() >= MAX_SENT_SIGN_REQUEST_RECIPIENTS_PER_VOUCHER
            {
                if let Some(oldest_rec) = entry_map
                    .iter()
                    .min_by_key(|(_, e)| e.sent_at)
                    .map(|(k, _)| k.clone())
                {
                    entry_map.remove(&oldest_rec);
                } else {
                    break;
                }
            }
            entry_map.insert(
                did,
                crate::models::SentSignRequestEntry {
                    sent_at: now_secs,
                    channel: ch,
                },
            );
            crate::state::save_store(service, crate::state::STORE_SENT_SIGN_REQUESTS, &map, pw)
                .map_err(FrontendError::from)?;
            Ok(())
        },
    )
}

/// Records a sent signing request in the bounded local `StorageTier::Cache` store.
/// Never bumps `WalletSeal` and is excluded from backups.
pub fn record_sent_sign_request_impl(
    voucher_id: &str,
    recipient_did: &str,
    channel: &str,
    password: Option<&str>,
    state: &AppState,
) -> Result<(), FrontendError> {
    let vid = voucher_id.trim();
    if vid.is_empty() {
        return Ok(());
    }
    if vid.len() > MAX_SENT_SIGN_REQUEST_VOUCHER_ID_LEN {
        return Err(FrontendError::from("Invalid voucher ID".to_string()));
    }
    let (session, resolved_pw) =
        state.authorize_and_begin_session_secret(crate::state::RequiredAccess::DailyPay, password)?;
    let pw = resolved_pw.as_deref().map(String::as_str);
    record_sent_sign_request_for_session(vid, recipient_did, channel, &session, pw, state)
}

/// Returns non-expired outgoing signing request records for a single `voucher_id`.
pub fn get_sent_sign_requests_impl(
    voucher_id: &str,
    state: &AppState,
) -> Result<Vec<crate::models::FrontendSentSignRequestDto>, FrontendError> {
    let vid = voucher_id.trim();
    if vid.is_empty() || vid.len() > MAX_SENT_SIGN_REQUEST_VOUCHER_ID_LEN {
        return Ok(Vec::new());
    }
    let now_secs = sync_client::current_unix_timestamp();
    let cutoff = now_secs.saturating_sub(SENT_SIGN_REQUEST_TTL_SECS);
    let mut service = state.authorize_and_lock(crate::state::RequiredAccess::Unlocked, None)?;
    let map: crate::models::SentSignRequestsMap = crate::state::load_store_or_default(
        &mut service,
        crate::state::STORE_SENT_SIGN_REQUESTS,
        None,
    )
    .map_err(FrontendError::from)?;
    let mut out: Vec<crate::models::FrontendSentSignRequestDto> = map
        .get(vid)
        .map(|recipients| {
            recipients
                .iter()
                .filter(|(_, e)| e.sent_at >= cutoff)
                .map(|(did, e)| crate::models::FrontendSentSignRequestDto {
                    recipient_did: did.clone(),
                    sent_at: e.sent_at,
                    channel: e.channel.clone(),
                })
                .collect()
        })
        .unwrap_or_default();
    out.sort_by_key(|r| std::cmp::Reverse(r.sent_at));
    Ok(out)
}

const DELETED_DRAFT_TTL_SECS: u64 = 90 * 86_400;
const MAX_DELETED_DRAFT_VOUCHER_IDS: usize = 200;

/// Returns all open outgoing signing requests joined live against currently `Incomplete`
/// vouchers, excluding any recipient whose signature is already attached.
pub fn get_all_open_sent_sign_requests_impl(
    state: &AppState,
) -> Result<Vec<crate::models::FrontendOpenSentSignRequestDto>, FrontendError> {
    let now_secs = sync_client::current_unix_timestamp();
    let cutoff = now_secs.saturating_sub(SENT_SIGN_REQUEST_TTL_SECS);
    let mut service = state.authorize_and_lock(crate::state::RequiredAccess::Unlocked, None)?;
    let map: crate::models::SentSignRequestsMap = crate::state::load_store_or_default(
        &mut service,
        crate::state::STORE_SENT_SIGN_REQUESTS,
        None,
    )
    .map_err(FrontendError::from)?;
    if map.is_empty() {
        return Ok(Vec::new());
    }
    let out = service
        .with_wallet_and_identity(|w, id| {
            let summaries = w.list_vouchers(id, None, None, None);
            let mut by_vid: std::collections::HashMap<
                String,
                (
                    crate::models::FrontendVoucherSummary,
                    String,
                    Vec<String>,
                ),
            > = std::collections::HashMap::new();
            for summary in summaries {
                let fe_summary: crate::models::FrontendVoucherSummary = summary.into();
                if fe_summary.status != "incomplete" {
                    continue;
                }
                let Some(inst) = w.voucher_store.vouchers.get(&fe_summary.local_instance_id) else {
                    continue;
                };
                if !matches!(
                    inst.status,
                    human_money_core::wallet::instance::VoucherStatus::Incomplete { .. }
                ) {
                    continue;
                }
                if !inst
                    .voucher
                    .creator_profile
                    .id
                    .as_deref()
                    .is_some_and(|cid| are_dids_equal(cid, &id.user_id))
                {
                    continue;
                }
                let signed_dids = inst
                    .voucher
                    .signatures
                    .iter()
                    .map(|s| s.signer_id.clone())
                    .collect::<Vec<_>>();
                by_vid.insert(
                    inst.voucher.voucher_id.clone(),
                    (fe_summary, inst.voucher.nominal_value.amount.clone(), signed_dids),
                );
            }
            let mut rows = Vec::new();
            for (vid, recipients) in &map {
                let Some((summary, nominal_amount, signed_dids)) = by_vid.get(vid) else {
                    continue;
                };
                for (recipient_did, entry) in recipients {
                    if entry.sent_at < cutoff {
                        continue;
                    }
                    if signed_dids.iter().any(|s| are_dids_equal(s, recipient_did)) {
                        continue;
                    }
                    rows.push(crate::models::FrontendOpenSentSignRequestDto {
                        voucher_id: vid.clone(),
                        local_instance_id: summary.local_instance_id.clone(),
                        recipient_did: recipient_did.clone(),
                        sent_at: entry.sent_at,
                        channel: entry.channel.clone(),
                        nominal_amount: nominal_amount.clone(),
                        display_currency: summary.display_currency.clone(),
                        display_standard_name: summary.display_standard_name.clone(),
                        is_test_voucher: summary.is_test_voucher,
                    });
                }
            }
            rows.sort_by_key(|r| std::cmp::Reverse(r.sent_at));
            rows
        })
        .map_err(FrontendError::from)?;
    Ok(out)
}

/// Removes one outgoing signing request tracking entry from the local cache store.
pub fn delete_sent_sign_request_impl(
    voucher_id: &str,
    recipient_did: &str,
    password: Option<&str>,
    state: &AppState,
) -> Result<(), FrontendError> {
    let vid = voucher_id.trim();
    if vid.is_empty() || vid.len() > MAX_SENT_SIGN_REQUEST_VOUCHER_ID_LEN {
        return Ok(());
    }
    let target = recipient_did.trim();
    if target.is_empty() {
        return Ok(());
    }
    let (mut service, resolved_pw) =
        state.authorize_and_lock_secret(crate::state::RequiredAccess::DailyPay, password)?;
    let pw = resolved_pw.as_deref().map(String::as_str);
    let mut map: crate::models::SentSignRequestsMap = crate::state::load_store_or_default(
        &mut service,
        crate::state::STORE_SENT_SIGN_REQUESTS,
        pw,
    )
    .map_err(FrontendError::from)?;
    let mut changed = false;
    if let Some(recipients) = map.get_mut(vid) {
        let before = recipients.len();
        recipients.retain(|did, _| !are_dids_equal(did, target));
        if recipients.len() != before {
            changed = true;
        }
        if recipients.is_empty() {
            map.remove(vid);
        }
    }
    if changed {
        crate::state::save_store(
            &mut service,
            crate::state::STORE_SENT_SIGN_REQUESTS,
            &map,
            pw,
        )
        .map_err(FrontendError::from)?;
    }
    Ok(())
}

/// Clears all sent-request entries for a deleted draft and records its `voucher_id` in the
/// bounded cache tombstone map so late incoming `DetachedSignature` replies ACK cleanly.
pub(crate) fn record_deleted_draft_and_clear_sent_requests(
    service: &mut human_money_core::app_service::AppService,
    voucher_id: &str,
    pw: Option<&str>,
) -> Result<(), FrontendError> {
    let vid = voucher_id.trim();
    if vid.is_empty() || vid.len() > MAX_SENT_SIGN_REQUEST_VOUCHER_ID_LEN {
        return Ok(());
    }
    let now_secs = sync_client::current_unix_timestamp();

    let mut sent_map: crate::models::SentSignRequestsMap = crate::state::load_store_or_default(
        service,
        crate::state::STORE_SENT_SIGN_REQUESTS,
        pw,
    )
    .map_err(FrontendError::from)?;
    if sent_map.remove(vid).is_some() {
        crate::state::save_store(
            service,
            crate::state::STORE_SENT_SIGN_REQUESTS,
            &sent_map,
            pw,
        )
        .map_err(FrontendError::from)?;
    }

    let mut deleted_map: crate::models::DeletedDraftVoucherIdsMap =
        crate::state::load_store_or_default(
            service,
            crate::state::STORE_DELETED_DRAFT_VOUCHER_IDS,
            pw,
        )
        .map_err(FrontendError::from)?;
    let cutoff = now_secs.saturating_sub(DELETED_DRAFT_TTL_SECS);
    deleted_map.retain(|_, ts| *ts >= cutoff);
    while !deleted_map.contains_key(vid) && deleted_map.len() >= MAX_DELETED_DRAFT_VOUCHER_IDS {
        if let Some(oldest) = deleted_map
            .iter()
            .min_by_key(|(_, ts)| **ts)
            .map(|(k, _)| k.clone())
        {
            deleted_map.remove(&oldest);
        } else {
            break;
        }
    }
    deleted_map.insert(vid.to_string(), now_secs);
    crate::state::save_store(
        service,
        crate::state::STORE_DELETED_DRAFT_VOUCHER_IDS,
        &deleted_map,
        pw,
    )
    .map_err(FrontendError::from)?;
    Ok(())
}

/// Checks whether `voucher_id` belongs to a draft explicitly deleted by this user.
pub(crate) fn is_deleted_draft_voucher_id(
    service: &mut human_money_core::app_service::AppService,
    voucher_id: &str,
    pw: Option<&str>,
) -> bool {
    let vid = voucher_id.trim();
    if vid.is_empty() || vid.len() > MAX_SENT_SIGN_REQUEST_VOUCHER_ID_LEN {
        return false;
    }
    let cutoff = sync_client::current_unix_timestamp().saturating_sub(DELETED_DRAFT_TTL_SECS);
    let Ok(map) = crate::state::load_store_or_default(
        service,
        crate::state::STORE_DELETED_DRAFT_VOUCHER_IDS,
        pw,
    ) else {
        return false;
    };
    map.get(vid).is_some_and(|ts| *ts >= cutoff)
}

pub async fn send_signing_request_via_post_with_tracking_impl(
    recipient_did: String,
    container_bytes: Vec<u8>,
    voucher_id: Option<String>,
    password: Option<String>,
    state: &AppState,
) -> Result<FrontendPostDepositResult, FrontendError> {
    let (session, resolved_pw) = state.authorize_and_begin_session_secret(
        crate::state::RequiredAccess::DailyPay,
        password.as_deref(),
    )?;
    let pw = resolved_pw.as_deref().map(String::as_str);
    let validated_recipient =
        ValidatedUserId::parse(&recipient_did).map_err(FrontendError::from)?;
    let recipient_did = validated_recipient.as_str().to_string();
    let recipient_ed_pk = validated_recipient.public_key();
    let signing_ctx = load_post_signing_context_for_session(state, &session, pw)?;
    verify_outgoing_post_container(
        &container_bytes,
        PayloadType::VoucherForSigning,
        &signing_ctx.identity.user_id,
        "Signing request",
    )?;
    let now_secs = sync_client::current_unix_timestamp();

    let _post_guard = state.post_op_lock.lock().await;
    let msg_id = uuid::Uuid::new_v4().to_string();
    let mut post_state = load_post_state_for_session(state, &session, pw)?;
    let baseline = post_state.clone();
    enqueue_post_envelope(
        &mut post_state,
        &signing_ctx.identity.user_id,
        &signing_ctx.sync_ctx.my_ed_sk,
        &recipient_did,
        recipient_ed_pk,
        msg_id.clone(),
        None,
        crate::state::OutboxMessageClass::Control,
        &signing_ctx.own_reply_syncs,
        container_bytes,
        now_secs,
    )?;

    let res =
        persist_and_flush_post_box(state, &session, &baseline, &mut post_state, msg_id, pw).await?;
    if res.recipient_deposited_to > 0 {
        if let Some(ref vid) = voucher_id {
            if let Err(err) =
                record_sent_sign_request_for_session(vid, &recipient_did, "postbox", &session, pw, state)
            {
                log::warn!("Failed to record sent signing request: {}", err.message);
            }
        }
    }
    Ok(res)
}

pub async fn send_signing_request_via_post_impl(
    recipient_did: String,
    container_bytes: Vec<u8>,
    password: Option<String>,
    state: &AppState,
) -> Result<FrontendPostDepositResult, FrontendError> {
    send_signing_request_via_post_with_tracking_impl(
        recipient_did,
        container_bytes,
        None,
        password,
        state,
    )
    .await
}

/// Replies with a detached voucher signature container via Post and clears any matching request.
pub async fn reply_detached_signature_via_post_impl(
    request_msg_id: Option<String>,
    recipient_did: String,
    container_bytes: Vec<u8>,
    password: Option<String>,
    state: &AppState,
) -> Result<FrontendPostDepositResult, FrontendError> {
    let (session, resolved_pw) = state.authorize_and_begin_session_secret(
        crate::state::RequiredAccess::Full,
        password.as_deref(),
    )?;
    let pw = resolved_pw.as_deref().map(String::as_str);
    let validated_recipient =
        ValidatedUserId::parse(&recipient_did).map_err(FrontendError::from)?;
    let recipient_did = validated_recipient.as_str().to_string();
    let recipient_ed_pk = validated_recipient.public_key();
    let signing_ctx = state.with_session_required(
        &session,
        "Active wallet session changed before detached signature reply could be prepared",
        |service| {
            if let Some(reason) = service
                .get_seal_lock_reason(pw)
                .map_err(FrontendError::from)?
            {
                return Err(map_seal_lock_error(reason));
            }
            let signing_ctx = load_post_signing_context_for_service(state, service, pw)?;
            let offender_dids = [
                recipient_did.as_str(),
                signing_ctx.identity.user_id.as_str(),
            ];
            let preflight = crate::services::preflight::ValueOutflowPreflight {
                require_restore_reconciled: true,
                check_known_offender_dids: &offender_dids,
                check_blocking_intent_local_ids: &[],
                check_anchor_id_quorum_health: None,
                preverified_anchor_manifest: None,
            };
            crate::services::preflight::run_value_outflow_preflight(
                state, service, pw, &preflight,
            )?;
            Ok(signing_ctx)
        },
    )?;
    verify_outgoing_post_container(
        &container_bytes,
        PayloadType::DetachedSignature,
        &signing_ctx.identity.user_id,
        "Detached signature reply",
    )?;
    let now_secs = sync_client::current_unix_timestamp();

    let _post_guard = state.post_op_lock.lock().await;
    let msg_id = uuid::Uuid::new_v4().to_string();
    let mut post_state = load_post_state_for_session(state, &session, pw)?;
    if let Some(ref req_id) = request_msg_id {
        let scoped_req_id = scoped_processed_msg_key(&recipient_did, req_id);
        if post_state.replied_sign_request_ids.contains(&scoped_req_id)
            || post_state.replied_sign_request_ids.contains(req_id)
        {
            return Err(FrontendError::with_code(
                "error.post.duplicateReply",
                "This signature request has already been answered.".to_string(),
            ));
        }
    }
    let baseline = post_state.clone();
    enqueue_post_envelope(
        &mut post_state,
        &signing_ctx.identity.user_id,
        &signing_ctx.sync_ctx.my_ed_sk,
        &recipient_did,
        recipient_ed_pk,
        msg_id.clone(),
        None,
        crate::state::OutboxMessageClass::ClaimBearing,
        &signing_ctx.own_reply_syncs,
        container_bytes,
        now_secs,
    )?;
    let target_tag16 = post_state
        .outbox_entries
        .iter()
        .find(|e| e.msg_id == msg_id)
        .map(|e| e.entry.tag16);

    merge_and_save_post_state(state, &session, &baseline, &mut post_state, pw)?;
    let mid_baseline = post_state.clone();

    let outcome = flush_post_slots_impl(state, &session, &mut post_state, None, &[], pw).await;
    let target_deposited_to = target_tag16
        .and_then(|t| outcome.uploaded_counts_by_tag.get(&t).copied())
        .unwrap_or(0);
    let target_recipient_deposited_to = target_tag16
        .and_then(|t| outcome.recipient_uploaded_counts_by_tag.get(&t).copied())
        .unwrap_or(0);
    let queued_for_next_flush = target_deposited_to == 0
        && target_tag16.is_some_and(|t| outcome.deferred_tags.contains(&t));
    let mut errors = outcome.errors_for_tag(target_tag16);
    if outcome.deposited_to > 0 && target_deposited_to == 0 && !queued_for_next_flush {
        errors.push(format!(
            "Detached signature box {} was excluded or omitted during PoST flush and not deposited",
            msg_id
        ));
    }
    let delivered_any = target_deposited_to > 0;

    if delivered_any {
        if let Some(ref req_id) = request_msg_id {
            let scoped_req_id = scoped_processed_msg_key(&recipient_did, req_id);
            if post_state.replied_sign_request_ids.len() >= 512 {
                if let Some(first) = post_state.replied_sign_request_ids.iter().next().cloned() {
                    post_state.replied_sign_request_ids.remove(&first);
                }
            }
            post_state.replied_sign_request_ids.insert(scoped_req_id);
            if let Some(idx) = post_state
                .pending_sign_requests
                .iter()
                .position(|r| &r.msg_id == req_id && are_dids_equal(&r.sender_did, &recipient_did))
                .or_else(|| {
                    post_state
                        .pending_sign_requests
                        .iter()
                        .position(|r| &r.msg_id == req_id)
                })
            {
                let req = post_state.pending_sign_requests.remove(idx);
                let sanitized_replies = sanitize_untrusted_frontend_sync_descriptors(
                    &req.reply_syncs,
                    humoco_market::MAX_CARD_DROPS,
                );
                if !sanitized_replies.is_empty() {
                    state.with_session_required(
                        &session,
                        "Active wallet session changed before reply syncs could be updated",
                        |service| {
                            if let Err(e) = state.update_contact_from_card(
                                service,
                                &recipient_did,
                                &sanitized_replies,
                                None,
                                pw,
                            ) {
                                warn!(
                                    "Failed to update contact from signing request reply syncs: {}",
                                    e.message
                                );
                            }
                            Ok(())
                        },
                    )?;
                }
            }
        }
    }

    merge_and_save_post_state(state, &session, &mid_baseline, &mut post_state, pw)?;
    let _ = state.with_session(&session, |service| {
        if let Err(e) = state.reconcile_app_notices_with_post_state(service, &post_state, pw) {
            warn!(
                "Failed to reconcile app notices after signature reply: {}",
                e.message
            );
        }
        Ok(())
    });

    let is_direct_contact = target_tag16.is_some_and(|t| outcome.direct_contact_tags.contains(&t));
    let delivery_status = resolve_delivery_status(is_direct_contact, target_recipient_deposited_to);

    Ok(FrontendPostDepositResult {
        deposited_to: target_deposited_to,
        recipient_deposited_to: target_recipient_deposited_to,
        msg_id,
        deferred_count: outcome.deferred_count,
        queued_for_next_flush,
        delivery_status,
        errors,
    })
}

/// Sends a WoT trust handshake assertion with an embedded `WotSyncPackage` via Post.
#[cfg(test)]
pub async fn send_wot_handshake_via_post_impl(
    recipient_did: String,
    proposed_level: u8,
    reply_requested: bool,
    password: Option<String>,
    state: &AppState,
) -> Result<FrontendPostDepositResult, FrontendError> {
    let (session, resolved_pw) = state.authorize_and_begin_session_secret(
        crate::state::RequiredAccess::DailyPay,
        password.as_deref(),
    )?;
    let pw = resolved_pw.as_deref().map(String::as_str);
    send_wot_handshake_via_post_with_session(
        &session,
        recipient_did,
        proposed_level,
        reply_requested,
        pw,
        state,
    )
    .await
}

pub(crate) async fn send_wot_handshake_via_post_with_session(
    session: &SessionToken,
    recipient_did: String,
    proposed_level: u8,
    reply_requested: bool,
    pw: Option<&str>,
    state: &AppState,
) -> Result<FrontendPostDepositResult, FrontendError> {
    if proposed_level != 1 {
        return Err(FrontendError::from(format!(
            "proposed_level must be 1, got {}",
            proposed_level
        )));
    }

    let validated_recipient =
        ValidatedUserId::parse(&recipient_did).map_err(FrontendError::from)?;
    let recipient_did = validated_recipient.as_str().to_string();
    let recipient_ed_pk = validated_recipient.public_key();

    let (my_identity, my_ed_sk, own_reply_syncs, assertion, now_secs) = state
        .with_session_required(
            session,
            "Wallet session changed before preparing WoT handshake",
            |service| {
                let my_identity = service
                    .with_wallet_and_identity(|_w, id| id.clone())
                    .map_err(FrontendError::from)?;
                let my_ed_sk = my_identity.signing_key.clone();
                let my_did = my_identity.user_id.clone();
                let my_name = service
                    .with_wallet(|w| w.profile.first_name.clone())
                    .ok()
                    .flatten();

                let mut reg = state
                    .get_or_load_wot_register(service, pw)
                    .map_err(FrontendError::from)?;

                if reg.own_list_dirty {
                    state
                        .ensure_wot_list_signed(service, &mut reg)
                        .map_err(FrontendError::from)?;
                    state
                        .save_wot_register(service, &reg, pw)
                        .map_err(FrontendError::from)?;
                }

                let can_recipient = crate::state::canonicalize_did(&recipient_did)
                    .unwrap_or_else(|_| recipient_did.clone());

                let (mut pkg, _receipt) = reg
                    .prepare_sync_package(
                        Some(&can_recipient),
                        None,
                        true,
                        humoco_wot::SyncScope::WithThirdParty,
                    )
                    .map_err(FrontendError::from)?;
                if let Ok(offenders) = state.get_or_load_server_offender_list(service, pw) {
                    crate::l2_lifecycle::attach_server_equivocations_to_pkg(
                        &mut pkg, &offenders, 8,
                    );
                }
                let wot_sync_json = serde_json::to_string(&pkg).map_err(|e| {
                    FrontendError::from(format!("Failed to serialize sync package: {}", e))
                })?;

                let security_policy = state
                    .get_or_load_security_policy(service, pw)
                    .map_err(FrontendError::from)?;
                let own_sync_fe =
                    crate::services::common::load_active_own_sync_descriptor(state, service, pw);
                let sync_ctx = SyncIdentityContext::from_service(service, pw)?;
                let reply_syncs = super::collect_own_reply_syncs(
                    &sync_ctx,
                    &security_policy,
                    own_sync_fe.as_ref(),
                );
                let now_secs = sync_client::current_unix_timestamp();

                let assertion = WotHandshakeAssertion {
                    sender_did: my_did,
                    sender_name: my_name,
                    proposed_level,
                    wot_sync_json,
                    reply_requested,
                    created_at: now_secs,
                };
                validate_wot_handshake_assertion(&assertion).map_err(FrontendError::from)?;

                Ok((my_identity, my_ed_sk, reply_syncs, assertion, now_secs))
            },
        )?;

    let container_bytes = seal_post_container_bytes(
        &my_identity,
        &recipient_did,
        PayloadType::TrustAssertion,
        &assertion,
        "assertion",
    )?;

    let _post_guard = state.post_op_lock.lock().await;
    let msg_id = format!("{}{}", POST_WOT_HANDSHAKE_PREFIX, uuid::Uuid::new_v4());
    let mut post_state = load_post_state_for_session(state, session, pw)?;
    let baseline = post_state.clone();
    enqueue_post_envelope(
        &mut post_state,
        &my_identity.user_id,
        &my_ed_sk,
        &recipient_did,
        recipient_ed_pk,
        msg_id.clone(),
        None,
        crate::state::OutboxMessageClass::Control,
        &own_reply_syncs,
        container_bytes,
        now_secs,
    )?;

    persist_and_flush_post_box(state, session, &baseline, &mut post_state, msg_id, pw).await
}

/// Accepts a pending incoming WoT handshake, updates contact trust, imports the peer's
/// WoT package, and optionally sends a mutual return handshake.
pub async fn accept_wot_handshake_impl(
    msg_id: String,
    trust_level: u8,
    send_return_handshake: bool,
    password: Option<String>,
    state: &AppState,
) -> Result<FrontendPostDepositResult, FrontendError> {
    let (session, resolved_pw) = state.authorize_and_begin_session_secret(
        crate::state::RequiredAccess::DailyPay,
        password.as_deref(),
    )?;
    let pw = resolved_pw.as_deref().map(String::as_str);
    if trust_level > 3 {
        return Err(FrontendError::from(format!(
            "trust_level must be 0..=3, got {}",
            trust_level
        )));
    }

    let sender_did = {
        let _post_guard = state.post_op_lock.lock().await;
        let now_secs = sync_client::current_unix_timestamp();

        state.with_session_required(
            &session,
            "Active wallet session changed before WoT handshake could be saved",
            |service| {
                let mut post_state = load_post_state_with_service(service, pw)?;
                let baseline = post_state.clone();
                let idx = post_state
                    .pending_wot_handshakes
                    .iter()
                    .position(|h| {
                        h.msg_id == msg_id
                            || scoped_processed_msg_key(&h.sender_did, &h.msg_id) == msg_id
                    })
                    .ok_or_else(|| {
                        FrontendError::from(format!(
                            "Pending WoT handshake msg_id {} not found",
                            msg_id
                        ))
                    })?;
                let handshake = post_state.pending_wot_handshakes.remove(idx);
                let sender_did = handshake.sender_did.clone();
                let raw_msg_id = handshake.msg_id;
                let scoped_pkg_key = scoped_processed_msg_key(&sender_did, &raw_msg_id);
                let pkg_opt = post_state
                    .pending_wot_packages_by_msg_id
                    .remove(&scoped_pkg_key)
                    .or_else(|| post_state.pending_wot_packages_by_msg_id.remove(&raw_msg_id))
                    .and_then(|json_str| {
                        serde_json::from_str::<humoco_wot::WotSyncPackage>(&json_str).ok()
                    });

                let contacts = state.load_contacts(service, pw).map_err(FrontendError::from)?;
                let mut contact = contacts
                    .iter()
                    .find(|c| c.did.trim() == sender_did.trim())
                    .or_else(|| contacts.iter().find(|c| are_dids_equal(&c.did, &sender_did)))
                    .cloned()
                    .unwrap_or_else(|| FrontendContact {
                        did: sender_did.clone(),
                        profile: FrontendUserProfile {
                            first_name: handshake.sender_name.clone(),
                            ..Default::default()
                        },
                        tags: vec![],
                        added_at: Utc::now().to_rfc3339(),
                        notes: None,
                        trust_level: Some(trust_level),
                        desired_hops: Some(3),
                        has_peer_list: false,
                        peer_list_updated_at: None,
                        is_mutual_contact: false,
                        syncs: vec![],
                        group_id: None,
                        account_label: None,
                        group_name: None,
                    });
                contact.trust_level = Some(trust_level);

                state
                    .save_contact_with_companions(
                        service,
                        contact,
                        pw,
                        false,
                        |svc, updated_wot_reg, batch| {
                            if let Some(ref pkg) = pkg_opt {
                                let reg = match updated_wot_reg {
                                    Some(r) => r,
                                    None => {
                                        let loaded = state.get_or_load_wot_register(svc, pw)?;
                                        *updated_wot_reg = Some(loaded);
                                        updated_wot_reg.as_mut().unwrap()
                                    }
                                };
                                let can_sender_did = crate::state::canonicalize_did(&sender_did)
                                    .unwrap_or_else(|_| sender_did.clone());
                                if let Err(e) =
                                    reg.import_sync_package(pkg, Some(&can_sender_did), now_secs)
                                {
                                    warn!(
                                        "Rejected invalid WoT sync package while accepting handshake from {}: {}",
                                        sender_did, e
                                    );
                                }
                            }
                            merge_post_state_with_service(svc, &baseline, &mut post_state, pw)
                                .map_err(|e| {
                                    human_money_core::app_service::AppFacadeError::App(
                                        human_money_core::error::AppError::StateConflict {
                                            message: e.message,
                                        },
                                    )
                                })?;
                            batch.post_state(post_state);
                            Ok(())
                        },
                    )
                    .map_err(FrontendError::from)?;

                if let Ok(latest_post) = load_post_state_with_service(service, pw) {
                    let _ = state.reconcile_app_notices_with_post_state(service, &latest_post, pw);
                }
                Ok(sender_did)
            },
        )?
    };

    if send_return_handshake && trust_level >= 1 {
        send_wot_handshake_via_post_with_session(&session, sender_did, 1, false, pw, state).await
    } else {
        Ok(FrontendPostDepositResult {
            deposited_to: 0,
            recipient_deposited_to: 0,
            msg_id,
            deferred_count: 0,
            queued_for_next_flush: false,
            delivery_status: resolve_delivery_status(false, 0),
            errors: Vec::new(),
        })
    }
}

/// Starts a new asynchronous message thread (`Direct`, `Ad`, or `Skill`) via Post,
/// automatically appending as a reply if an identical `(counterparty, Direct | Ad)` thread exists.
pub async fn start_message_thread_via_post_impl(
    recipient_did: String,
    context: FrontendThreadContext,
    text: String,
    recipient_syncs: Vec<FrontendSyncDescriptor>,
    password: Option<String>,
    state: &AppState,
) -> Result<FrontendMessageThread, FrontendError> {
    let (session, resolved_pw) = state.authorize_and_begin_session_secret(
        crate::state::RequiredAccess::DailyPay,
        password.as_deref(),
    )?;
    let pw = resolved_pw.as_deref().map(String::as_str);
    let validated_recipient =
        ValidatedUserId::parse(&recipient_did).map_err(FrontendError::from)?;
    let recipient_did = validated_recipient.as_str().to_string();
    let recipient_ed_pk = validated_recipient.public_key();
    let now_secs = sync_client::current_unix_timestamp();
    let clean_text = text.trim().to_string();
    let resolved_hint_syncs =
        sanitize_hint_descriptors_for_outbox(&recipient_syncs, humoco_market::MAX_CARD_DROPS);
    let resolved_hint_syncs = if resolved_hint_syncs
        .iter()
        .any(|d| d.read_url.trim().is_empty() || d.drop_pub.trim().is_empty())
    {
        resolve_partial_sync_hints_session(resolved_hint_syncs).await
    } else {
        resolved_hint_syncs
    };
    let recipient_syncs = sanitize_untrusted_frontend_sync_descriptors(
        &resolved_hint_syncs,
        humoco_market::MAX_CARD_DROPS,
    );

    let thread_id = uuid::Uuid::new_v4().to_string();
    let start = MessageThreadStart {
        thread_id: thread_id.clone(),
        context: context.clone().into(),
        text: clean_text.clone(),
        created_at: now_secs,
    };
    validate_message_thread_start(&start).map_err(FrontendError::from)?;

    let _post_guard = state.post_op_lock.lock().await;
    let dedup_key = thread_dedup_key(&context);
    let existing_thread_id = {
        let mut post_state = load_post_state_for_session(state, &session, pw)?;
        let baseline = post_state.clone();
        let matched = dedup_key.as_ref().and_then(|key| {
            post_state.message_threads.iter_mut().find(|t| {
                are_dids_equal(&t.counterparty_did, &recipient_did)
                    && thread_dedup_key(&t.context).as_deref() == Some(key.as_str())
            })
        });
        if let Some(existing) = matched {
            let tid = existing.thread_id.clone();
            if existing.reply_syncs.is_empty() && !recipient_syncs.is_empty() {
                existing.reply_syncs = recipient_syncs.clone();
                merge_and_save_post_state(state, &session, &baseline, &mut post_state, pw)?;
            }
            Some(tid)
        } else {
            None
        }
    };

    if let Some(existing_id) = existing_thread_id {
        return send_thread_reply_locked(state, &session, pw, existing_id, clean_text).await;
    }

    let msg_id = uuid::Uuid::new_v4().to_string();
    let mut post_state = load_post_state_for_session(state, &session, pw)?;
    if post_state.message_threads.len() >= MAX_STORED_THREADS {
        return Err(FrontendError::from(format!(
            "Maximum stored message threads ({}) reached",
            MAX_STORED_THREADS
        )));
    }
    let baseline = post_state.clone();
    let signing_ctx = load_post_signing_context_for_session(state, &session, pw)?;

    let container_bytes = seal_post_container_bytes(
        &signing_ctx.identity,
        &recipient_did,
        PayloadType::Generic(PAYLOAD_MESSAGE_THREAD_START_V1.to_string()),
        &start,
        "message thread start",
    )?;

    super::enqueue_post_envelope_with_target(
        &mut post_state,
        &signing_ctx.identity.user_id,
        &signing_ctx.sync_ctx.my_ed_sk,
        &recipient_did,
        recipient_ed_pk,
        msg_id.clone(),
        None,
        crate::state::OutboxMessageClass::Control,
        &signing_ctx.own_reply_syncs,
        container_bytes,
        now_secs,
        None,
        resolved_hint_syncs.clone(),
    )?;
    let target_tag16 = post_state
        .outbox_entries
        .iter()
        .find(|e| e.msg_id == msg_id)
        .map(|e| e.entry.tag16);

    let flush_outcome = flush_post_slots_impl(
        state,
        &session,
        &mut post_state,
        Some(&recipient_did),
        &recipient_syncs,
        pw,
    )
    .await;
    if !target_tag16.is_some_and(|t| flush_outcome.recipient_uploaded_tags.contains(&t)) {
        return Err(FrontendError::with_code(
            "error.post.recipientUnreachable",
            format!(
                "Recipient sync inbox unreachable for message thread. Errors: {:?}",
                flush_outcome.errors
            ),
        ));
    }

    if !recipient_syncs.is_empty() {
        state.with_session_required(
            &session,
            "Wallet session changed before saving thread recipient syncs",
            |service| {
                if let Err(e) = state.update_contact_from_card(
                    service,
                    &recipient_did,
                    &recipient_syncs,
                    None,
                    pw,
                ) {
                    warn!(
                        "Failed to save message thread recipient syncs on contact: {}",
                        e.message
                    );
                }
                Ok(())
            },
        )?;
    }

    let (counterparty_name, counterparty_picture_url, is_contact) =
        resolve_counterparty_info_for_session(state, &session, &recipient_did, pw);

    let thread = FrontendMessageThread {
        thread_id,
        context,
        counterparty_did: recipient_did.clone(),
        counterparty_name,
        counterparty_picture_url,
        is_contact,
        created_at: now_secs,
        updated_at: now_secs,
        unread: false,
        reply_syncs: recipient_syncs.clone(),
        messages: vec![FrontendThreadMessage {
            msg_id,
            sender: "me".to_string(),
            text: clean_text,
            created_at: now_secs,
        }],
    };
    post_state.message_threads.push(thread.clone());
    merge_and_save_post_state(state, &session, &baseline, &mut post_state, pw)?;

    Ok(thread)
}

/// Appends a reply message to an existing asynchronous message thread.
pub async fn send_thread_reply_via_post_impl(
    thread_id: String,
    text: String,
    password: Option<String>,
    state: &AppState,
) -> Result<FrontendMessageThread, FrontendError> {
    let (session, resolved_pw) = state.authorize_and_begin_session_secret(
        crate::state::RequiredAccess::DailyPay,
        password.as_deref(),
    )?;
    let pw = resolved_pw.as_deref().map(String::as_str);
    let _post_guard = state.post_op_lock.lock().await;
    send_thread_reply_locked(state, &session, pw, thread_id, text).await
}

async fn send_thread_reply_locked(
    state: &AppState,
    session: &SessionToken,
    pw: Option<&str>,
    thread_id: String,
    text: String,
) -> Result<FrontendMessageThread, FrontendError> {
    let clean_text = text.trim().to_string();
    let now_secs = sync_client::current_unix_timestamp();
    let mut post_state = load_post_state_for_session(state, session, pw)?;
    let baseline = post_state.clone();

    let (thread_idx, counterparty_did, has_reply_syncs) = {
        let (idx, thread) = post_state
            .message_threads
            .iter()
            .enumerate()
            .find(|(_, t)| t.thread_id == thread_id)
            .ok_or_else(|| {
                FrontendError::from(format!("Message thread {} not found", thread_id))
            })?;

        if thread.messages.len() >= MAX_MESSAGES_PER_THREAD {
            return Err(FrontendError::from(format!(
                "Message thread reached maximum message limit ({})",
                MAX_MESSAGES_PER_THREAD
            )));
        }
        (
            idx,
            thread.counterparty_did.clone(),
            !thread.reply_syncs.is_empty(),
        )
    };

    if !has_reply_syncs {
        let discovered_syncs = lookup_counterparty_syncs(state, session, &counterparty_did, pw);
        if discovered_syncs.is_empty() {
            return Err(FrontendError::from(
                "Counterparty has no sync service configured for replies".to_string(),
            ));
        }
        post_state.message_threads[thread_idx].reply_syncs = discovered_syncs;
    }

    let msg_id = uuid::Uuid::new_v4().to_string();
    let reply_payload = MessageThreadReply {
        thread_id: thread_id.clone(),
        msg_id: msg_id.clone(),
        text: clean_text.clone(),
        created_at: now_secs,
    };
    validate_message_thread_reply(&reply_payload).map_err(FrontendError::from)?;

    let validated_counterparty =
        ValidatedUserId::parse(&counterparty_did).map_err(FrontendError::from)?;
    let counterparty_did = validated_counterparty.as_str().to_string();
    let recipient_ed_pk = validated_counterparty.public_key();

    let signing_ctx = load_post_signing_context_for_session(state, session, pw)?;

    let container_bytes = seal_post_container_bytes(
        &signing_ctx.identity,
        &counterparty_did,
        PayloadType::Generic(PAYLOAD_MESSAGE_THREAD_REPLY_V1.to_string()),
        &reply_payload,
        "message thread reply",
    )?;

    enqueue_post_envelope(
        &mut post_state,
        &signing_ctx.identity.user_id,
        &signing_ctx.sync_ctx.my_ed_sk,
        &counterparty_did,
        recipient_ed_pk,
        msg_id.clone(),
        None,
        crate::state::OutboxMessageClass::Control,
        &signing_ctx.own_reply_syncs,
        container_bytes,
        now_secs,
    )?;
    let target_tag16 = post_state
        .outbox_entries
        .iter()
        .find(|e| e.msg_id == msg_id)
        .map(|e| e.entry.tag16);

    let flush_outcome = flush_post_slots_impl(state, session, &mut post_state, None, &[], pw).await;
    if !target_tag16.is_some_and(|t| flush_outcome.recipient_uploaded_tags.contains(&t)) {
        return Err(FrontendError::with_code(
            "error.post.recipientUnreachable",
            format!(
                "Recipient sync inbox unreachable for thread reply. Errors: {:?}",
                flush_outcome.errors
            ),
        ));
    }

    let thread = &mut post_state.message_threads[thread_idx];
    thread.messages.push(FrontendThreadMessage {
        msg_id,
        sender: "me".to_string(),
        text: clean_text,
        created_at: now_secs,
    });
    thread.updated_at = now_secs;
    thread.unread = false;

    let mut updated_thread = thread.clone();
    merge_and_save_post_state(state, session, &baseline, &mut post_state, pw)?;
    let _ = state.with_session(session, |service| {
        let _ = state.reconcile_app_notices_with_post_state(service, &post_state, pw);
        Ok(())
    });

    let (name, pic, is_contact) =
        resolve_counterparty_info_for_session(state, session, &updated_thread.counterparty_did, pw);
    updated_thread.counterparty_name = name;
    updated_thread.counterparty_picture_url = pic;
    updated_thread.is_contact = is_contact;

    Ok(updated_thread)
}

/// Sends a 1:1 PoST payment request (`PAYLOAD_PAYMENT_REQUEST_V1`) carrying optional ManualGeo
/// regions (`[]` when `include_geo == false` or own `geo` is empty) and an optional ephemeral
/// `SyncScope::OwnListOnly` WoT list (strictly 0 third-party lists).
#[allow(clippy::too_many_arguments)]
pub async fn send_payment_request_via_post_impl(
    recipient_did: String,
    standard_uuid: Option<String>,
    standard_name: Option<String>,
    unit: Option<String>,
    amount: Option<String>,
    note: Option<String>,
    is_test: Option<bool>,
    include_geo: bool,
    include_own_wot_list: bool,
    recipient_syncs: Vec<FrontendSyncDescriptor>,
    password: Option<String>,
    state: &AppState,
) -> Result<FrontendPostDepositResult, FrontendError> {
    let (session, resolved_pw) = state.authorize_and_begin_session_secret(
        crate::state::RequiredAccess::DailyPay,
        password.as_deref(),
    )?;
    let pw = resolved_pw.as_deref().map(String::as_str);
    let validated_recipient =
        ValidatedUserId::parse(&recipient_did).map_err(FrontendError::from)?;
    let recipient_did = validated_recipient.as_str().to_string();
    let recipient_ed_pk = validated_recipient.public_key();
    let now_secs = sync_client::current_unix_timestamp();

    let raw_hint_syncs =
        sanitize_hint_descriptors_for_outbox(&recipient_syncs, humoco_market::MAX_CARD_DROPS);
    let resolved_hint_syncs = if raw_hint_syncs
        .iter()
        .any(|d| d.read_url.trim().is_empty() || d.drop_pub.trim().is_empty())
    {
        resolve_partial_sync_hints_session(raw_hint_syncs).await
    } else {
        raw_hint_syncs
    };
    let mut clean_syncs = sanitize_untrusted_frontend_sync_descriptors(
        &resolved_hint_syncs,
        humoco_market::MAX_CARD_DROPS,
    );
    if clean_syncs.is_empty() {
        clean_syncs = lookup_counterparty_syncs(state, &session, &recipient_did, pw);
    }

    let _post_guard = state.post_op_lock.lock().await;
    let mut post_state = load_post_state_for_session(state, &session, pw)?;
    let baseline = post_state.clone();
    let signing_ctx = load_post_signing_context_for_session(state, &session, pw)?;

    let (sender_name, sender_geo, own_wot_list_sd_jwt) = state.with_session_required(
        &session,
        "Wallet session changed while preparing payment request",
        |service| {
            let (name_opt, wallet_geo) = service
                .with_wallet(|w| {
                    let first = w.profile.first_name.as_deref().unwrap_or("").trim();
                    let last = w.profile.last_name.as_deref().unwrap_or("").trim();
                    let full = format!("{} {}", first, last).trim().to_string();
                    let resolved_name = if !full.is_empty() {
                        Some(full)
                    } else {
                        w.profile
                            .organization
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string)
                    };
                    (resolved_name, w.profile.geo.clone())
                })
                .map_err(FrontendError::from)?;

            let geo_to_send = if include_geo {
                let mut valid = Vec::new();
                for raw in wallet_geo {
                    let g = raw.trim().to_string();
                    if human_money_core::services::geo::is_valid_geo_entry(&g)
                        && !valid.contains(&g)
                        && valid.len() < human_money_core::services::geo::MAX_GEO_ENTRIES
                    {
                        valid.push(g);
                    }
                }
                valid
            } else {
                Vec::new()
            };

            let wot_jwt = if include_own_wot_list {
                let mut reg = state
                    .get_or_load_wot_register(service, pw)
                    .map_err(FrontendError::from)?;
                if reg.own_list_dirty || reg.own_signed_list.is_none() {
                    state
                        .ensure_wot_list_signed(service, &mut reg)
                        .map_err(FrontendError::from)?;
                    state
                        .save_wot_register(service, &reg, pw)
                        .map_err(FrontendError::from)?;
                }
                let (pkg, _rcpt) = reg
                    .prepare_sync_package(
                        None,
                        Some(humoco_market::MAX_PAYMENT_REQUEST_WOT_JWT_BYTES),
                        true,
                        humoco_wot::SyncScope::OwnListOnly,
                    )
                    .map_err(FrontendError::from)?;
                debug_assert!(
                    pkg.lists.len() <= 1,
                    "OwnListOnly must never export third-party lists"
                );
                pkg.lists.into_iter().next()
            } else {
                None
            };

            Ok((name_opt, geo_to_send, wot_jwt))
        },
    )?;

    let request_id = uuid::Uuid::new_v4().to_string();
    let msg_id = uuid::Uuid::new_v4().to_string();
    let trim_opt = |o: Option<String>| o.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let payload = humoco_market::PaymentRequestPostPayload {
        request_id,
        to: signing_ctx.identity.user_id.clone(),
        name: sender_name,
        standard_uuid: trim_opt(standard_uuid),
        standard_name: trim_opt(standard_name),
        unit: trim_opt(unit),
        amount: trim_opt(amount).map(|a| a.replace(',', ".")),
        note: trim_opt(note),
        is_test,
        geo: sender_geo,
        own_wot_list_sd_jwt,
    };
    humoco_market::validate_payment_request_post_payload(&payload).map_err(FrontendError::from)?;

    let container_bytes = seal_post_container_bytes(
        &signing_ctx.identity,
        &recipient_did,
        PayloadType::Generic(humoco_market::PAYLOAD_PAYMENT_REQUEST_V1.to_string()),
        &payload,
        "payment request",
    )?;

    let queued_target_syncs = if !resolved_hint_syncs.is_empty() {
        resolved_hint_syncs.clone()
    } else {
        clean_syncs.clone()
    };
    super::enqueue_post_envelope_with_target(
        &mut post_state,
        &signing_ctx.identity.user_id,
        &signing_ctx.sync_ctx.my_ed_sk,
        &recipient_did,
        recipient_ed_pk,
        msg_id.clone(),
        None,
        crate::state::OutboxMessageClass::Control,
        &signing_ctx.own_reply_syncs,
        container_bytes,
        now_secs,
        None,
        queued_target_syncs,
    )?;

    let target_tag16 = post_state
        .outbox_entries
        .iter()
        .find(|e| e.msg_id == msg_id)
        .map(|e| e.entry.tag16);

    merge_and_save_post_state(state, &session, &baseline, &mut post_state, pw)?;

    let post_flush_baseline = post_state.clone();
    let flush_outcome = flush_post_slots_impl(
        state,
        &session,
        &mut post_state,
        Some(&recipient_did),
        &clean_syncs,
        pw,
    )
    .await;

    if post_state != post_flush_baseline {
        let _ =
            merge_and_save_post_state(state, &session, &post_flush_baseline, &mut post_state, pw);
    }

    let target_deposited = target_tag16
        .and_then(|t| flush_outcome.uploaded_counts_by_tag.get(&t).copied())
        .unwrap_or(0);
    let recipient_deposited = usize::from(
        target_tag16.is_some_and(|t| flush_outcome.recipient_uploaded_tags.contains(&t)),
    );
    let is_direct_contact =
        target_tag16.is_some_and(|t| flush_outcome.direct_contact_tags.contains(&t));
    Ok(FrontendPostDepositResult {
        deposited_to: target_deposited,
        recipient_deposited_to: recipient_deposited,
        msg_id,
        deferred_count: flush_outcome.deferred_count,
        queued_for_next_flush: recipient_deposited == 0,
        delivery_status: resolve_delivery_status(is_direct_contact, recipient_deposited),
        errors: flush_outcome.errors_for_tag(target_tag16),
    })
}

/// Sends the caller's own signed `ResolutionEndorsement` for `proof_id` to `recipient_did`
/// via the non-outflow-guarded PoST `Control` lane (`B2` reconciliation shortcut).
pub async fn send_resolution_endorsement_via_post_impl(
    proof_id: String,
    recipient_did: String,
    password: Option<String>,
    state: &AppState,
) -> Result<FrontendPostDepositResult, FrontendError> {
    let (session, resolved_pw) = state.authorize_and_begin_session_secret(
        crate::state::RequiredAccess::DailyPay,
        password.as_deref(),
    )?;
    let pw = resolved_pw.as_deref().map(String::as_str);
    let validated_recipient =
        ValidatedUserId::parse(&recipient_did).map_err(FrontendError::from)?;
    let recipient_did = validated_recipient.as_str().to_string();
    let recipient_ed_pk = validated_recipient.public_key();
    let now_secs = sync_client::current_unix_timestamp();

    let clean_syncs = lookup_counterparty_syncs(state, &session, &recipient_did, pw);
    let _post_guard = state.post_op_lock.lock().await;
    let mut post_state = load_post_state_for_session(state, &session, pw)?;
    let baseline = post_state.clone();
    let signing_ctx = load_post_signing_context_for_session(state, &session, pw)?;

    let endorsement = state.with_session_required(
        &session,
        "Wallet session changed while preparing resolution endorsement",
        |service| {
            let proof = service
                .get_proof_of_double_spend(&proof_id)
                .map_err(FrontendError::from)?;
            proof
                .resolutions
                .as_ref()
                .and_then(|list| {
                    list.iter().find(|r| {
                        crate::services::common::are_dids_equal(
                            &r.endorser_id,
                            &signing_ctx.identity.user_id,
                        )
                    })
                })
                .cloned()
                .ok_or_else(|| {
                    FrontendError::from(
                        "No signed resolution endorsement by current user found for this conflict"
                            .to_string(),
                    )
                })
        },
    )?;

    let json_len = serde_json::to_vec(&endorsement)
        .map_err(|e| FrontendError::from(e.to_string()))?
        .len();
    if json_len > humoco_market::MAX_RESOLUTION_ENDORSEMENT_JSON_BYTES {
        return Err(FrontendError::from(
            "Resolution endorsement exceeds maximum PoST payload size".to_string(),
        ));
    }

    let container_bytes = seal_post_container_bytes(
        &signing_ctx.identity,
        &recipient_did,
        PayloadType::Generic(humoco_market::PAYLOAD_RESOLUTION_ENDORSEMENT_V1.to_string()),
        &endorsement,
        "resolution endorsement",
    )?;

    let msg_id = format!("{}{}", POST_RESOLUTION_PREFIX, uuid::Uuid::new_v4());
    super::enqueue_post_envelope_with_target(
        &mut post_state,
        &signing_ctx.identity.user_id,
        &signing_ctx.sync_ctx.my_ed_sk,
        &recipient_did,
        recipient_ed_pk,
        msg_id.clone(),
        None,
        crate::state::OutboxMessageClass::Control,
        &signing_ctx.own_reply_syncs,
        container_bytes,
        now_secs,
        None,
        clean_syncs.clone(),
    )?;

    let target_tag16 = post_state
        .outbox_entries
        .iter()
        .find(|e| e.msg_id == msg_id)
        .map(|e| e.entry.tag16);

    merge_and_save_post_state(state, &session, &baseline, &mut post_state, pw)?;

    let post_flush_baseline = post_state.clone();
    let flush_outcome = flush_post_slots_impl(
        state,
        &session,
        &mut post_state,
        Some(&recipient_did),
        &clean_syncs,
        pw,
    )
    .await;

    if post_state != post_flush_baseline {
        let _ =
            merge_and_save_post_state(state, &session, &post_flush_baseline, &mut post_state, pw);
    }

    let target_deposited = target_tag16
        .and_then(|t| flush_outcome.uploaded_counts_by_tag.get(&t).copied())
        .unwrap_or(0);
    let recipient_deposited = usize::from(
        target_tag16.is_some_and(|t| flush_outcome.recipient_uploaded_tags.contains(&t)),
    );
    let is_direct_contact =
        target_tag16.is_some_and(|t| flush_outcome.direct_contact_tags.contains(&t));
    Ok(FrontendPostDepositResult {
        deposited_to: target_deposited,
        recipient_deposited_to: recipient_deposited,
        msg_id,
        deferred_count: flush_outcome.deferred_count,
        queued_for_next_flush: recipient_deposited == 0,
        delivery_status: resolve_delivery_status(is_direct_contact, recipient_deposited),
        errors: flush_outcome.errors_for_tag(target_tag16),
    })
}

#[cfg(test)]
mod unit_tests {
    use super::verify_outgoing_post_container;
    use human_money_core::models::secure_container::PayloadType;

    #[test]
    fn verify_outgoing_post_container_preserves_unsupported_future_format() {
        let future_json = br#"{"schema_version":2,"protected":"e30","recipients":[],"iv":"AA","ciphertext":"AA","tag":"AA","signature":"AA","et":"asymmetric","i":"id","c":{"Generic":"post"}}"#;
        let err = verify_outgoing_post_container(
            future_json,
            PayloadType::Generic("post".to_string()),
            "did:key:z6MkhaXgBZDvotDkL5257faiztiGiC2QtKLGpbnnEGta2doK",
            "test-post",
        )
        .unwrap_err();
        assert_eq!(err.code, "error.storage.unsupportedFutureFormat");
        assert_eq!(
            err.details.get("component").map(String::as_str),
            Some("secure_container")
        );
        assert_eq!(err.details.get("found").map(String::as_str), Some("2"));
        assert_eq!(
            err.details.get("maxSupported").map(String::as_str),
            Some("1")
        );

        let corrupt_err = verify_outgoing_post_container(
            b"{not-valid-json",
            PayloadType::Generic("post".to_string()),
            "did:key:z6MkhaXgBZDvotDkL5257faiztiGiC2QtKLGpbnnEGta2doK",
            "test-post",
        )
        .unwrap_err();
        assert_ne!(corrupt_err.code, "error.storage.unsupportedFutureFormat");
    }

    #[test]
    fn p1_sync_error_to_deposit_code_maps_all_variants_without_raw_english_text() {
        use super::sync_error_to_deposit_code;
        use crate::sync_client::SyncClientError;

        assert_eq!(
            sync_error_to_deposit_code(&SyncClientError::Transport("dns fail".into())),
            "error.sync.unreachable"
        );
        assert_eq!(
            sync_error_to_deposit_code(&SyncClientError::HttpStatus {
                status: 403,
                retry_after_secs: None,
                context: String::new(),
                snippet: String::new(),
            }),
            "error.sync.unauthorized"
        );
        assert_eq!(
            sync_error_to_deposit_code(&SyncClientError::HttpStatus {
                status: 412,
                retry_after_secs: None,
                context: String::new(),
                snippet: String::new(),
            }),
            "error.sync.conflict"
        );
        assert_eq!(
            sync_error_to_deposit_code(&SyncClientError::RateLimited {
                status: 429,
                retry_after_secs: 30,
                context: String::new(),
                snippet: String::new(),
            }),
            "error.sync.rateLimitedDeposit"
        );
        assert_eq!(
            sync_error_to_deposit_code(&SyncClientError::HttpStatus {
                status: 503,
                retry_after_secs: None,
                context: String::new(),
                snippet: String::new(),
            }),
            "error.sync.unreachable"
        );
    }

    #[test]
    fn errors_for_tag_preserves_global_errors_while_isolating_peer_tag_errors() {
        let mut outcome = super::FlushPostSlotsOutcome::default();
        let tag_a = [0xAA; 16];
        let tag_b = [0xBB; 16];
        outcome.errors.push("error.sync.noRecipientAddress".into());
        outcome
            .errors_by_tag
            .insert(tag_b, vec!["error.sync.noRecipientAddress".into()]);
        outcome
            .global_errors
            .push("Failed to load CardStore".into());

        // Tag A had no entry-level error, yet receives the fatal global setup error without B's error.
        assert_eq!(
            outcome.errors_for_tag(Some(tag_a)),
            vec!["Failed to load CardStore".to_string()]
        );
        // Tag B receives its own entry error plus the global error without duplicating shared entries.
        assert_eq!(
            outcome.errors_for_tag(Some(tag_b)),
            vec![
                "error.sync.noRecipientAddress".to_string(),
                "Failed to load CardStore".to_string()
            ]
        );
    }

    async fn run_l6_post_deposit_salt_status_case(status_code: u16) -> (bool, usize) {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let write_url = format!("http://127.0.0.1:{port}/sync.php");
        let (shutdown_tx, mut shutdown_rx) = tokio::sync::oneshot::channel::<()>();
        let deposit_hits = Arc::new(AtomicUsize::new(0));
        let hits_srv = Arc::clone(&deposit_hits);
        let srv = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = &mut shutdown_rx => break,
                    accepted = listener.accept() => {
                        let Ok((mut stream, _)) = accepted else { break; };
                        let hits_conn = Arc::clone(&hits_srv);
                        tokio::spawn(async move {
                            let mut buf = [0u8; 4096];
                            let n = stream.read(&mut buf).await.expect("read mock post request");
                            assert!(n > 0, "expected non-empty HTTP request");
                            let head = String::from_utf8_lossy(&buf[..n]);
                            let first_line = head.lines().next().unwrap_or("");
                            if first_line.starts_with("POST ") && first_line.contains("post_deposit") {
                                hits_conn.fetch_add(1, Ordering::SeqCst);
                            }
                            let (reason, body) = if status_code == 410 {
                                ("410 Gone", r#"{"error":"sync endpoint revoked"}"#)
                            } else {
                                ("500 Internal Server Error", r#"{"error":"transient"}"#)
                            };
                            let resp = format!(
                                "HTTP/1.1 {reason}\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",
                                body.len(),
                                body
                            );
                            stream.write_all(resp.as_bytes()).await.expect("write mock response");
                        });
                    }
                }
            }
        });
        let dir_guard = crate::services::fs_helpers::TempDirGuard(
            crate::test_support::temp_test_dir("l6_salt_status"),
        );
        let pw = "StrongPassword123!";
        let svc = crate::test_support::setup_test_app(
            &dir_guard.0,
            "Alice",
            crate::test_support::ALICE_PHRASE,
            pw,
        );
        let bob_sk = ed25519_dalek::SigningKey::from_bytes(&[0xB2u8; 32]);
        let bob_did = human_money_core::crypto::create_user_id(&bob_sk.verifying_key()).unwrap();
        let slot_lower = hex::encode(bob_sk.verifying_key().as_bytes());
        let cache_key = super::salt_cache_key(&write_url, &slot_lower);
        let now_secs = crate::sync_client::current_unix_timestamp();
        let state = crate::test_support::create_test_state(svc);
        let session = state
            .authorize_session(crate::state::RequiredAccess::Full, Some(pw))
            .unwrap()
            .token;
        {
            let mut s = state.lock_service().unwrap();
            let mut poll_cache = crate::state::StoredPostPollCache::default();
            poll_cache.peer_post_salt_cache.insert(
                cache_key.clone(),
                crate::state::CachedPeerPostSalt {
                    salt: [0x99u8; 16],
                    fetched_at: now_secs,
                },
            );
            crate::state::save_store(
                &mut s,
                crate::state::STORE_POST_POLL_CACHE,
                &poll_cache,
                Some(pw),
            )
            .unwrap();
            let mut outbox_state = crate::state::StoredPostState::default();
            outbox_state
                .outbox_entries
                .push(crate::state::PostOutboxEntry {
                    msg_id: format!("msg-{status_code}-salt"),
                    recipient_did: bob_did,
                    tag16_hex: hex::encode([0x33u8; 16]),
                    bundle_id: None,
                    message_class: crate::state::OutboxMessageClass::Control,
                    entry: humoco_market::PostBoxEntry {
                        ephemeral_pk: [0x11; 32],
                        msg_nonce: [0x22; 24],
                        tag16: [0x33; 16],
                        ciphertext: vec![0xAAu8; 4_096],
                    },
                    created_at: now_secs,
                    deposited_server_count: 0,
                    target_open_token_b64: None,
                    target_syncs: vec![humoco_market::DropDescriptor {
                        write_url,
                        read_url: format!("http://127.0.0.1:{port}/d"),
                        slot_id: Some(slot_lower),
                        drop_pub: hex::encode([0xD4u8; 32]),
                    }],
                    last_attempt_at: None,
                    voucher_deadline_at: None,
                    manual_received_confirmed_at: None,
                    reminded_7d_at: None,
                    reminded_335d_at: None,
                });
            crate::state::save_store(
                &mut s,
                crate::state::STORE_POST_STATE,
                &outbox_state,
                Some(pw),
            )
            .unwrap();
        }
        let mut post_state = state
            .with_session_required(&session, "sess", |s| {
                crate::services::post_service::load_post_state_with_service(s, Some(pw))
            })
            .unwrap();
        let outcome =
            super::flush_post_slots_impl(&state, &session, &mut post_state, None, &[], Some(pw))
                .await;
        assert_eq!(outcome.deposited_to, 0);
        let after_cache: crate::state::StoredPostPollCache = state
            .with_session_required(&session, "sess", |s| {
                crate::services::post_service::load_post_poll_cache_with_service(s, Some(pw))
            })
            .unwrap();
        let retained = after_cache.peer_post_salt_cache.contains_key(&cache_key);
        let hits = deposit_hits.load(Ordering::SeqCst);
        shutdown_tx.send(()).expect("l6 salt shutdown signal");
        srv.await.expect("l6 salt server join");
        (retained, hits)
    }

    #[tokio::test]
    async fn l6_post_deposit_410_evicts_cached_peer_post_salt() {
        let (retained, hits) = run_l6_post_deposit_salt_status_case(410).await;
        assert_eq!(hits, 1, "expected exactly one POST ?post_deposit attempt");
        assert!(
            !retained,
            "L6: HTTP 410 on post_deposit must evict stale cached peer_post_salt"
        );
    }

    #[tokio::test]
    async fn l6_post_deposit_500_preserves_cached_peer_post_salt() {
        let (retained, hits) = run_l6_post_deposit_salt_status_case(500).await;
        assert_eq!(hits, 1, "expected exactly one POST ?post_deposit attempt");
        assert!(
            retained,
            "HTTP 500 transient failure must preserve cached peer_post_salt"
        );
    }

    #[test]
    fn is_valid_slot_hex64_rejects_all_zero_and_malformed_slots() {
        assert!(super::is_valid_slot_hex64(&"a1".repeat(32)));
        assert!(!super::is_valid_slot_hex64(&"0".repeat(64)));
        assert!(!super::is_valid_slot_hex64(&"a1".repeat(31)));
        assert!(!super::is_valid_slot_hex64(&"g1".repeat(32)));
    }

    #[test]
    fn sanitize_hint_descriptors_for_outbox_keeps_partial_https_hint_and_rejects_zero_slot() {
        let valid_slot = crate::test_support::test_ed25519_pub_hex(0xab);
        let valid_partial = crate::models::FrontendSyncDescriptor {
            write_url: "https://hint.example/sync.php".to_string(),
            read_url: String::new(),
            drop_pub: String::new(),
            slot_id: Some(valid_slot.clone()),
            status: "active".to_string(),
            ..Default::default()
        };
        let zero_slot = crate::models::FrontendSyncDescriptor {
            write_url: "https://zero.example/sync.php".to_string(),
            read_url: String::new(),
            drop_pub: String::new(),
            slot_id: Some("0".repeat(64)),
            status: "active".to_string(),
            ..Default::default()
        };
        let complete_entry = crate::models::FrontendSyncDescriptor {
            write_url: "https://full.example/sync.php".to_string(),
            read_url: "https://full.example/d".to_string(),
            drop_pub: crate::test_support::test_ed25519_pub_hex(0xcd),
            slot_id: Some(valid_slot.clone()),
            status: "active".to_string(),
            ..Default::default()
        };
        let read_only_partial = crate::models::FrontendSyncDescriptor {
            write_url: "https://read-only.example/sync.php".to_string(),
            read_url: "https://read-only.example/d".to_string(),
            drop_pub: String::new(),
            slot_id: Some(valid_slot.clone()),
            status: "active".to_string(),
            ..Default::default()
        };
        let drop_only_partial = crate::models::FrontendSyncDescriptor {
            write_url: "https://drop-only.example/sync.php".to_string(),
            read_url: String::new(),
            drop_pub: crate::test_support::test_ed25519_pub_hex(0xce),
            slot_id: Some(valid_slot.clone()),
            status: "active".to_string(),
            ..Default::default()
        };
        let sanitized = super::sanitize_hint_descriptors_for_outbox(
            &[
                valid_partial,
                zero_slot,
                complete_entry,
                read_only_partial,
                drop_only_partial,
            ],
            4,
        );
        let urls: Vec<&str> = sanitized.iter().map(|d| d.write_url.as_str()).collect();
        // Pass 1 keeps valid complete entries first (`full.example`); pass 2 keeps only
        // valid partial HTTPS hints (`hint.example`, `read-only.example`, `drop-only.example`).
        assert_eq!(
            urls,
            vec![
                "https://full.example/sync.php",
                "https://hint.example/sync.php",
                "https://read-only.example/sync.php",
                "https://drop-only.example/sync.php",
            ]
        );
        assert_eq!(sanitized[1].slot_id.as_deref(), Some(valid_slot.as_str()));
    }

    #[test]
    fn sync_error_to_deposit_code_distinguishes_ticket_quota_from_inbox_full() {
        use super::sync_error_to_deposit_code;
        use crate::sync_client::SyncClientError;

        assert_eq!(
            sync_error_to_deposit_code(&SyncClientError::HttpStatus {
                status: 507,
                retry_after_secs: None,
                context: String::new(),
                snippet: r#"{"error":"ticket_quota_exceeded"}"#.into(),
            }),
            "error.sync.ticketQuotaExceeded"
        );
        assert_eq!(
            sync_error_to_deposit_code(&SyncClientError::HttpStatus {
                status: 507,
                retry_after_secs: None,
                context: String::new(),
                snippet: r#"{"error":"inbox_full"}"#.into(),
            }),
            "error.sync.inboxFull"
        );
    }

    #[test]
    fn outbox_entry_priority_orders_value_before_claim_control_direct_and_relay() {
        let make = |msg_id: &str, message_class| crate::state::PostOutboxEntry {
            msg_id: msg_id.to_string(),
            recipient_did: "did:test".to_string(),
            tag16_hex: "00".repeat(16),
            bundle_id: None,
            message_class,
            entry: humoco_market::PostBoxEntry {
                ephemeral_pk: [0; 32],
                msg_nonce: [0; 24],
                tag16: [0; 16],
                ciphertext: Vec::new(),
            },
            created_at: 0,
            deposited_server_count: 0,
            target_open_token_b64: None,
            target_syncs: Vec::new(),
            last_attempt_at: None,
            voucher_deadline_at: None,
            manual_received_confirmed_at: None,
            reminded_7d_at: None,
            reminded_335d_at: None,
        };
        let p_value = super::outbox_entry_priority(&make(
            "pay-1",
            crate::state::OutboxMessageClass::ValueTransfer,
        ));
        let p_claim = super::outbox_entry_priority(&make(
            "sig-1",
            crate::state::OutboxMessageClass::ClaimBearing,
        ));
        let p_guardian = super::outbox_entry_priority(&make(
            "grd-1",
            crate::state::OutboxMessageClass::Control,
        ));
        let p_resolution = super::outbox_entry_priority(&make(
            "res-1",
            crate::state::OutboxMessageClass::Control,
        ));
        let p_receipt = super::outbox_entry_priority(&make(
            "ack-1",
            crate::state::OutboxMessageClass::Control,
        ));
        let p_normal = super::outbox_entry_priority(&make(
            "msg-1",
            crate::state::OutboxMessageClass::Control,
        ));
        let p_direct = super::outbox_entry_priority(&make(
            "pbupd-1",
            crate::state::OutboxMessageClass::Control,
        ));
        let p_relay = super::outbox_entry_priority(&make(
            "pbrel-owner-1",
            crate::state::OutboxMessageClass::Control,
        ));
        let p_wot = super::outbox_entry_priority(&make(
            "wot-1",
            crate::state::OutboxMessageClass::Control,
        ));
        assert_eq!(p_value, 0);
        assert_eq!(p_claim, 1);
        assert_eq!(p_guardian, 1);
        assert_eq!(p_resolution, 1);
        assert_eq!(p_receipt, 1);
        assert_eq!(p_normal, 2);
        assert_eq!(p_direct, 3);
        assert_eq!(p_wot, 3);
        assert_eq!(p_relay, 4);
        assert!(
            p_value < p_guardian && p_guardian < p_normal && p_normal < p_direct && p_direct < p_relay
        );
        assert_eq!(
            super::sync_error_to_deposit_code(&crate::sync_client::SyncClientError::HttpStatus {
                status: 507,
                retry_after_secs: None,
                context: String::new(),
                snippet: r#"{"error":"open_token_quota_exceeded","reason":"count"}"#.into(),
            }),
            "error.sync.openTokenQuotaExceeded"
        );
    }

    #[test]
    fn has_undeposited_urgent_outbox_ignores_deposited_gossip_and_507_paused_entries() {
        let tmp = crate::services::fs_helpers::TempDirGuard(crate::test_support::temp_test_dir(
            "urgent_outbox_test",
        ));
        let svc = crate::test_support::setup_test_app(
            &tmp.0,
            "Test Alice",
            crate::test_support::ALICE_PHRASE,
            "test-password-123",
        );
        let state = crate::state::AppState::new(svc);
        let now = std::time::Instant::now();
        let rcpt = "did:key:z6MkvTestRcpt1";
        let make = |msg_id: &str, message_class, deposited_server_count| {
            crate::state::PostOutboxEntry {
                msg_id: msg_id.to_string(),
                recipient_did: rcpt.to_string(),
                tag16_hex: "00".repeat(16),
                bundle_id: None,
                message_class,
                entry: humoco_market::PostBoxEntry {
                    ephemeral_pk: [0; 32],
                    msg_nonce: [0; 24],
                    tag16: [0; 16],
                    ciphertext: Vec::new(),
                },
                created_at: 0,
                deposited_server_count,
                target_open_token_b64: None,
                target_syncs: Vec::new(),
                last_attempt_at: None,
                voucher_deadline_at: None,
                manual_received_confirmed_at: None,
                reminded_7d_at: None,
                reminded_335d_at: None,
            }
        };

        let mut ps = crate::state::StoredPostState::default();
        // Already deposited payment waiting for receipt must NOT keep 90s background polling alive.
        ps.outbox_entries.push(make(
            "pay-deposited",
            crate::state::OutboxMessageClass::ValueTransfer,
            1,
        ));
        assert!(!super::has_undeposited_urgent_outbox(&ps, &state, now));

        // Low-priority gossip (pbupd-/pbrel-/wot-) alone must NOT keep 90s background polling alive.
        ps.outbox_entries.push(make(
            "pbupd-1",
            crate::state::OutboxMessageClass::Control,
            0,
        ));
        ps.outbox_entries.push(make(
            "wot-1",
            crate::state::OutboxMessageClass::Control,
            0,
        ));
        assert!(!super::has_undeposited_urgent_outbox(&ps, &state, now));

        // Undeposited guardian message IS urgent.
        ps.outbox_entries.push(make(
            "grd-1",
            crate::state::OutboxMessageClass::Control,
            0,
        ));
        assert!(super::has_undeposited_urgent_outbox(&ps, &state, now));

        // While recipient is in 507 auto-cooldown, urgent background flag pauses and preserves exact code.
        state.record_post_507_cooldown(
            rcpt,
            "https://sync.example/sync.php",
            30,
            "error.sync.inboxFull",
        );
        assert_eq!(
            state.post_507_cooldown_code(rcpt, "https://sync.example/sync.php", now),
            Some("error.sync.inboxFull")
        );
        assert!(!super::has_undeposited_urgent_outbox(&ps, &state, now));
        assert!(super::has_undeposited_urgent_outbox(
            &ps,
            &state,
            now + std::time::Duration::from_secs(31)
        ));
    }

    async fn spawn_mock_deposit_server(
        status_line: &'static str,
        resp_body: &'static str,
    ) -> (
        u16,
        std::sync::Arc<std::sync::Mutex<Vec<u8>>>,
        tokio::sync::oneshot::Sender<()>,
        tokio::task::JoinHandle<()>,
    ) {
        use std::sync::{Arc, Mutex};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let received_tags = Arc::new(Mutex::new(Vec::<u8>::new()));
        let (shutdown_tx, mut shutdown_rx) = tokio::sync::oneshot::channel::<()>();
        let tags_srv = Arc::clone(&received_tags);
        let srv = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = &mut shutdown_rx => break,
                    accepted = listener.accept() => {
                        let Ok((mut stream, _)) = accepted else { break; };
                        let tags_conn = Arc::clone(&tags_srv);
                        tokio::spawn(async move {
                            let mut buf = Vec::new();
                            let mut chunk = [0u8; 4096];
                            let mut header_end = None;
                            let mut content_len = 0usize;
                            loop {
                                let n = stream.read(&mut chunk).await.unwrap();
                                if n == 0 {
                                    break;
                                }
                                buf.extend_from_slice(&chunk[..n]);
                                if header_end.is_none() {
                                    if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                                        header_end = Some(pos + 4);
                                        let hdr = String::from_utf8_lossy(&buf[..pos]);
                                        for line in hdr.lines() {
                                            if let Some(val) = line
                                                .strip_prefix("content-length:")
                                                .or_else(|| line.strip_prefix("Content-Length:"))
                                            {
                                                content_len = val.trim().parse().unwrap_or(0);
                                            }
                                        }
                                    }
                                }
                                if let Some(he) = header_end {
                                    if buf.len() >= he + content_len {
                                        let body = &buf[he..];
                                        if body.len() >= 72 {
                                            tags_conn.lock().unwrap().push(body[56]);
                                        }
                                        break;
                                    }
                                }
                            }
                            let resp = format!(
                                "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{resp_body}",
                                resp_body.len()
                            );
                            stream.write_all(resp.as_bytes()).await.unwrap();
                        });
                    }
                }
            }
        });
        (port, received_tags, shutdown_tx, srv)
    }

    fn setup_flush_fixture(
        label: &str,
        port: u16,
        bob_seed: u8,
        entries: Vec<(u8, &str, crate::state::OutboxMessageClass)>,
    ) -> (
        crate::services::fs_helpers::TempDirGuard,
        crate::state::AppState,
        crate::session::SessionToken,
        String,
        crate::state::StoredPostState,
    ) {
        let dir_guard = crate::services::fs_helpers::TempDirGuard(
            crate::test_support::temp_test_dir(label),
        );
        let pw = "StrongPassword123!".to_string();
        let svc = crate::test_support::setup_test_app(
            &dir_guard.0,
            "Alice",
            crate::test_support::ALICE_PHRASE,
            &pw,
        );
        let bob_sk = ed25519_dalek::SigningKey::from_bytes(&[bob_seed; 32]);
        let bob_did = human_money_core::crypto::create_user_id(&bob_sk.verifying_key()).unwrap();
        let slot_lower = hex::encode(bob_sk.verifying_key().as_bytes());
        let write_url = format!("http://127.0.0.1:{port}/sync.php");
        let cache_key = super::salt_cache_key(&write_url, &slot_lower);
        let now_secs = crate::sync_client::current_unix_timestamp();
        let state = crate::test_support::create_test_state(svc);
        let session = state
            .authorize_session(crate::state::RequiredAccess::Full, Some(&pw))
            .unwrap()
            .token;
        let mut s = state.lock_service().unwrap();
        let mut poll_cache = crate::state::StoredPostPollCache::default();
        poll_cache.peer_post_salt_cache.insert(
            cache_key,
            crate::state::CachedPeerPostSalt {
                salt: [0x99u8; 16],
                fetched_at: now_secs,
            },
        );
        crate::state::save_store(
            &mut s,
            crate::state::STORE_POST_POLL_CACHE,
            &poll_cache,
            Some(&pw),
        )
        .unwrap();
        let mut ps = crate::state::StoredPostState::default();
        for (tag_byte, msg_id, message_class) in entries {
            ps.outbox_entries.push(crate::state::PostOutboxEntry {
                msg_id: msg_id.to_string(),
                recipient_did: bob_did.clone(),
                tag16_hex: hex::encode([tag_byte; 16]),
                bundle_id: None,
                message_class,
                entry: humoco_market::PostBoxEntry {
                    ephemeral_pk: [0x11; 32],
                    msg_nonce: [0x22; 24],
                    tag16: [tag_byte; 16],
                    ciphertext: vec![0xAAu8; 4_096],
                },
                created_at: now_secs,
                deposited_server_count: 0,
                target_open_token_b64: None,
                target_syncs: vec![humoco_market::DropDescriptor {
                    write_url: write_url.clone(),
                    read_url: format!("http://127.0.0.1:{port}/d"),
                    slot_id: Some(slot_lower.clone()),
                    drop_pub: hex::encode([0xD4u8; 32]),
                }],
                last_attempt_at: None,
                voucher_deadline_at: None,
                manual_received_confirmed_at: None,
                reminded_7d_at: None,
                reminded_335d_at: None,
            });
        }
        crate::state::save_store(&mut s, crate::state::STORE_POST_STATE, &ps, Some(&pw)).unwrap();
        drop(s);
        (dir_guard, state, session, pw, ps)
    }

    #[tokio::test]
    async fn flush_stops_after_first_507_without_poisoning_global_quota_flag() {
        let (port, received_tags, shutdown_tx, srv) = spawn_mock_deposit_server(
            "507 Insufficient Storage",
            r#"{"error":"ticket_quota_exceeded"}"#,
        )
        .await;
        let (_dir, state, session, pw, mut post_state) = setup_flush_fixture(
            "flush_507_early_stop",
            port,
            0xB3,
            vec![
                (0x41, "pay-1", crate::state::OutboxMessageClass::ValueTransfer),
                (0x42, "pay-2", crate::state::OutboxMessageClass::ValueTransfer),
            ],
        );
        let outcome =
            super::flush_post_slots_impl(&state, &session, &mut post_state, None, &[], Some(&pw))
                .await;
        shutdown_tx.send(()).unwrap();
        srv.await.unwrap();

        assert_eq!(outcome.deposited_to, 0);
        assert_eq!(
            *received_tags.lock().unwrap(),
            vec![0x41],
            "507 must stop sending further boxes to the same (recipient, server) in one pass"
        );
        assert_eq!(
            outcome.errors_by_tag.get(&[0x41; 16]).map(Vec::as_slice),
            Some(&["error.sync.ticketQuotaExceeded".to_string()][..])
        );
        assert_eq!(
            outcome.errors_by_tag.get(&[0x42; 16]).map(Vec::as_slice),
            Some(&["error.sync.ticketQuotaExceeded".to_string()][..])
        );
        assert!(
            state.quota_exceeded_sync_urls().is_empty(),
            "recipient post_deposit 507 must not poison global server quota_exceeded_sync_urls"
        );
    }

    #[tokio::test]
    async fn flush_prioritizes_value_transfer_and_limits_relays_to_one_per_recipient() {
        let (port, received_tags, shutdown_tx, srv) = spawn_mock_deposit_server(
            "200 OK",
            r#"{"status":"ok","tag":"00000000000000000000000000000000","idempotent":false}"#,
        )
        .await;
        let (_dir, state, session, pw, mut post_state) = setup_flush_fixture(
            "flush_priority_relay",
            port,
            0xB4,
            vec![
                (0xA1, "pbrel-owner1-1", crate::state::OutboxMessageClass::Control),
                (0xA2, "pbrel-owner2-1", crate::state::OutboxMessageClass::Control),
                (0xB1, "pbupd-1", crate::state::OutboxMessageClass::Control),
                (0xC1, "pay-1", crate::state::OutboxMessageClass::ValueTransfer),
            ],
        );
        // Pass 1: while an undeposited ValueTransfer is queued for this recipient,
        // low-priority gossip (pbupd-/pbrel-) must be deferred to protect the payment slot.
        let outcome =
            super::flush_post_slots_impl(&state, &session, &mut post_state, None, &[], Some(&pw))
                .await;
        assert_eq!(outcome.deposited_to, 1);
        assert_eq!(
            *received_tags.lock().unwrap(),
            vec![0xC1],
            "ValueTransfer must flush alone while low-priority gossip waits"
        );
        assert!(outcome.deferred_tags.contains(&[0xB1; 16]));
        assert!(outcome.deferred_tags.contains(&[0xA1; 16]));
        assert!(outcome.deferred_tags.contains(&[0xA2; 16]));

        // Pass 2: once pay-1 is deposited, pbupd- flushes before at most 1 relay per recipient.
        received_tags.lock().unwrap().clear();
        let outcome2 =
            super::flush_post_slots_impl(&state, &session, &mut post_state, None, &[], Some(&pw))
                .await;
        shutdown_tx.send(()).unwrap();
        srv.await.unwrap();

        assert_eq!(outcome2.deposited_to, 2);
        assert_eq!(
            *received_tags.lock().unwrap(),
            vec![0xB1, 0xA1],
            "direct update must flush before at most 1 relay per recipient"
        );
        assert_eq!(
            post_state
                .outbox_entries
                .iter()
                .map(|e| e.msg_id.as_str())
                .collect::<Vec<_>>(),
            vec!["pbrel-owner2-1", "pay-1"]
        );
        assert_eq!(post_state.outbox_entries[0].deposited_server_count, 0);
        assert!(outcome2.deferred_tags.contains(&[0xA2; 16]));
    }

    #[tokio::test]
    async fn deposit_transfer_to_post_returns_acknowledged_without_bundle_bytes() {
        let dir_guard = crate::services::fs_helpers::TempDirGuard(
            crate::test_support::temp_test_dir("deposit_acked_no_bytes"),
        );
        let pw = "StrongPassword123!";
        let svc = crate::test_support::setup_test_app(
            &dir_guard.0,
            "Alice",
            crate::test_support::ALICE_PHRASE,
            pw,
        );
        let bob_sk = ed25519_dalek::SigningKey::from_bytes(&[0xB5u8; 32]);
        let bob_did = human_money_core::crypto::create_user_id(&bob_sk.verifying_key()).unwrap();
        let state = crate::test_support::create_test_state(svc);
        let session = state
            .authorize_session(crate::state::RequiredAccess::Full, Some(pw))
            .unwrap()
            .token;
        let now_secs = crate::sync_client::current_unix_timestamp();
        {
            let mut s = state.lock_service().unwrap();
            let rec = crate::models::TransactionRecord {
                id: "tx-acked-1".to_string(),
                direction: "sent".to_string(),
                sender_id: String::new(),
                recipient_id: bob_did,
                timestamp: "2026-12-24T00:00:00Z".to_string(),
                summable_amounts: Default::default(),
                countable_items: Default::default(),
                bundle_id: "bundle-acked-1".to_string(),
                involved_vouchers: Vec::new(),
                bundle_data: Vec::new(),
                involved_sources_details: None,
                notes: None,
                sender_profile_name: None,
                acknowledged_at: Some(now_secs),
                manual_received_confirmed_at: None,
            };
            state.save_history(&mut s, vec![rec], Some(pw)).unwrap();
        }
        let res = super::deposit_transfer_to_post_with_session(
            &session,
            "bundle-acked-1".to_string(),
            Some(pw),
            &state,
        )
        .await
        .expect("acknowledged payment must return Ok without outgoing bundle bytes");
        assert_eq!(res.delivery_status, "acknowledged");
        assert_eq!(res.deposited_to, 1);
        assert_eq!(res.recipient_deposited_to, 1);
        assert!(res.errors.is_empty());
    }
}
