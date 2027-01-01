use std::collections::{HashMap, HashSet};
use tauri::Emitter;

use human_money_core::crypto::get_pubkey_from_user_id;
use human_money_core::models::profile::UserIdentity;
use human_money_core::models::secure_container::{PayloadType, SecureContainer};
use humoco_market::{
    try_open_post_box, PAYLOAD_MESSAGE_THREAD_REPLY_V1, PAYLOAD_MESSAGE_THREAD_START_V1,
    PAYLOAD_POST_RECEIPT_V1, POST_SLOT_MAGIC, POST_TTL_SECS,
};
use log::warn;
use rand::RngCore;

use crate::models::{
    FrontendAppNotice, FrontendError, FrontendPendingNonContactPayment,
    FrontendPendingOutgoingPayment, FrontendPendingTolerancePayment, FrontendPostInboxSummary,
    FrontendPostSyncResult, FrontendRotatePostOpenTokenResult,
};
use crate::services::common::are_dids_equal;
use crate::session::SessionToken;
use crate::settings::SecurityPolicy;
use crate::state::{
    load_store_opt, load_store_or_default, save_store, AppState, StoredPendingNonContactPayment,
    StoredPostState, STORE_MARKET_CARDS, STORE_PENDING_NON_CONTACT_PAYMENTS, STORE_POST_STATE,
};
use crate::sync_client;

use super::handlers::{
    dispatch_post_payload_with_routing, PostDispatchOutcome, PostDispatchStats,
    PostEnvelopeContext, SenderTrustClass,
};
use super::{
    clamp_post_ts, commit_post_state_and_reconcile_notices, ensure_post_inbox_keys,
    load_post_poll_cache_with_service, load_post_state_read_only_for_session,
    merge_and_save_post_poll_cache, merge_and_save_post_state, push_pruned_outbox_tag16,
    resolve_counterparty_info_for_session, save_post_state_with_service, scoped_processed_msg_key,
    sync_post_acl_to_own_servers, sync_post_acl_to_own_servers_with_outcome,
    CounterpartyInfoResolver,
};
use crate::services::post_service::outbox::flush_post_slots_impl;
use crate::services::sync_endpoints::{is_endpoint_revoked, normalize_sync_url};

const MAX_BOXES_PER_POLL: usize = 2_048;
const RELOCATION_POST_POLL_WINDOW_SECS: u64 = 20 * 86_400;
pub const POST_POLL_COOLDOWN_SECS: u64 = 30;
pub const POST_OPEN_TOKEN_ROTATION_COOLDOWN_SECS: u64 = 600;
const MAX_POST_MSG_ID_LEN: usize = 128;

/// Records the sender's manual confirmation that the recipient already received an outgoing
/// payment offline. This is deliberately separate from cryptographic `acknowledged_at` and keeps
/// the outbox entry active for 90 days so a genuine duplicate receipt can still arrive.
pub fn confirm_outgoing_payment_offline_received_impl(
    bundle_id: &str,
    password: Option<&str>,
    state: &AppState,
) -> Result<u64, FrontendError> {
    let trimmed_bid = bundle_id.trim();
    if trimmed_bid.is_empty() {
        return Err(FrontendError::from("Invalid bundle ID".to_string()));
    }
    let (mut service, resolved_pw) = state
        .authorize_and_lock_secret(crate::state::RequiredAccess::DailyPay, password)?;
    let pw = resolved_pw.as_deref().map(String::as_str);
    let now_secs = sync_client::current_unix_timestamp();

    let mut history = state
        .load_history_from_disk(&mut service, pw)
        .map_err(FrontendError::from)?;
    let mut found_record = false;
    let mut effective_confirmed_at = now_secs;
    let mut history_changed = false;
    for record in &mut history {
        if record.direction == "sent" && record.bundle_id == trimmed_bid {
            found_record = true;
            if let Some(existing) = record.manual_received_confirmed_at {
                effective_confirmed_at = existing;
            } else {
                record.manual_received_confirmed_at = Some(now_secs);
                history_changed = true;
            }
        }
    }
    if !found_record {
        return Err(FrontendError::from(format!(
            "Outgoing transaction record with bundle_id {} not found",
            trimmed_bid
        )));
    }

    let mut post_state: StoredPostState =
        load_store_or_default(&mut service, STORE_POST_STATE, pw).map_err(FrontendError::from)?;
    let mut post_changed = false;
    for entry in &mut post_state.outbox_entries {
        if entry.message_class == crate::state::OutboxMessageClass::ValueTransfer
            && entry.bundle_id.as_deref() == Some(trimmed_bid)
            && entry.manual_received_confirmed_at.is_none()
        {
            entry.manual_received_confirmed_at = Some(effective_confirmed_at);
            post_changed = true;
        }
    }

    if history_changed || post_changed {
        let mut batch = crate::state::ProfileBatchCommit::new();
        if history_changed {
            batch.history(history);
        }
        if post_changed {
            batch.post_state(post_state.clone());
        }
        batch
            .commit(state, &mut service, pw)
            .map_err(FrontendError::from)?;
    }
    let _ = state.reconcile_app_notices_with_post_state(&mut service, &post_state, pw)?;

    Ok(effective_confirmed_at)
}

/// Marks an asynchronous message thread as read atomically under `state.service`.
pub fn mark_message_thread_read_impl(
    thread_id: String,
    password: Option<String>,
    state: &AppState,
) -> Result<(), FrontendError> {
    let (mut service, resolved_pw) = state
        .authorize_and_lock_secret(crate::state::RequiredAccess::DailyPay, password.as_deref())?;
    let pw = resolved_pw.as_deref().map(String::as_str);
    let mut post_state: StoredPostState =
        load_store_or_default(&mut service, STORE_POST_STATE, pw).map_err(FrontendError::from)?;
    let mut changed = false;
    for thread in &mut post_state.message_threads {
        if thread.thread_id == thread_id && thread.unread {
            thread.unread = false;
            changed = true;
        }
    }
    if changed {
        commit_post_state_and_reconcile_notices(state, &mut service, &post_state, pw)?;
    } else {
        let _ = state.reconcile_app_notices_with_post_state(&mut service, &post_state, pw)?;
    }
    Ok(())
}

/// Dismisses (deletes) an asynchronous message thread and frees any incoming rate-tracker slot.
pub fn dismiss_message_thread_impl(
    thread_id: String,
    password: Option<String>,
    state: &AppState,
) -> Result<(), FrontendError> {
    let (mut service, resolved_pw) = state
        .authorize_and_lock_secret(crate::state::RequiredAccess::DailyPay, password.as_deref())?;
    let pw = resolved_pw.as_deref().map(String::as_str);
    let mut post_state: StoredPostState =
        load_store_or_default(&mut service, STORE_POST_STATE, pw).map_err(FrontendError::from)?;
    let keys_to_resolve: Vec<(String, String)> = post_state
        .message_threads
        .iter()
        .filter(|t| t.thread_id == thread_id)
        .filter_map(|t| {
            get_pubkey_from_user_id(&t.counterparty_did).ok().map(|pk| {
                (
                    hex::encode(pk.as_bytes()),
                    super::message_rate_limit_key(&t.context),
                )
            })
        })
        .collect();
    for (sender_hex, context_key) in keys_to_resolve {
        post_state
            .message_rate_tracker
            .resolve_thread(&sender_hex, &context_key);
    }
    let before = post_state.message_threads.len();
    post_state
        .message_threads
        .retain(|t| t.thread_id != thread_id);
    if post_state.message_threads.len() != before {
        commit_post_state_and_reconcile_notices(state, &mut service, &post_state, pw)?;
    } else {
        let _ = state.reconcile_app_notices_with_post_state(&mut service, &post_state, pw)?;
    }
    Ok(())
}

/// Confirms and commits a parked PoST payment that was held for recovery tolerance confirmation.
pub async fn confirm_pending_post_payment_impl(
    app: Option<&tauri::AppHandle>,
    msg_id: String,
    password: Option<String>,
    state: &AppState,
) -> Result<crate::models::ReceiveSuccessPayload, FrontendError> {
    let (session, resolved_pw) = state.authorize_and_begin_session_secret(
        crate::state::RequiredAccess::Full,
        password.as_deref(),
    )?;
    let pw = resolved_pw.as_deref().map(String::as_str);
    let all_standards = crate::services::common::load_all_standard_tomls(app, None);

    let _post_guard = state.post_op_lock.lock().await;
    let now_secs = sync_client::current_unix_timestamp();

    let (probe_container_bytes, stored_green_checkouts) = state.with_session_required(
        &session,
        "Active wallet session changed before probing pending tolerance payment",
        |service| {
            let post_state = super::load_post_state_with_service(service, pw)?;
            let item = post_state
                .pending_tolerance_payments
                .iter()
                .find(|p| p.msg_id == msg_id)
                .ok_or_else(|| {
                    FrontendError::from("Pending tolerance payment not found".to_string())
                })?;
            use base64::Engine as _;
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(&item.container_b64)
                .map_err(|e| {
                    FrontendError::from(format!(
                        "Corrupt stored pending tolerance payment bytes: {}",
                        e
                    ))
                })?;
            let green = item
                .l2_evidence
                .as_ref()
                .map(|ev| ev.green_checkouts.clone())
                .unwrap_or_default();
            Ok((bytes, green))
        },
    )?;

    let resolved_green_checkouts = if stored_green_checkouts.is_empty() {
        Vec::new()
    } else {
        crate::checkout::resolve_stored_green_checkouts_live(
            state,
            &session,
            &probe_container_bytes,
            &stored_green_checkouts,
            pw,
        )
        .await?
    };

    let owned_outgoing_states =
        crate::services::l2_anchor_service::probe_incoming_bundle_outgoing_slots(
            state,
            &session,
            &probe_container_bytes,
            pw,
        )
        .await?;
    let borrowed_outgoing_states: Vec<(String, human_money_core::ObservedSlotState<'_>)> =
        owned_outgoing_states
            .iter()
            .map(|(vid, obs)| (vid.clone(), obs.as_observed()))
            .collect();

    enum ConfirmCommitOutcome {
        Committed {
            payload: Box<crate::models::ReceiveSuccessPayload>,
            is_conflict: bool,
            queued_ack: bool,
        },
        CoreError {
            err: human_money_core::Error,
            queued_ack: bool,
        },
    }

    let outcome = state.with_session_required(
        &session,
        "Active wallet session changed before pending tolerance payment could be confirmed",
        |service| {
            let mut post_state = super::load_post_state_with_service(service, pw)?;
            let baseline = post_state.clone();
            let item = post_state
                .pending_tolerance_payments
                .iter()
                .find(|p| p.msg_id == msg_id)
                .cloned()
                .ok_or_else(|| {
                    FrontendError::from("Pending tolerance payment not found".to_string())
                })?;

            use base64::Engine as _;
            let container_bytes = base64::engine::general_purpose::STANDARD
                .decode(&item.container_b64)
                .map_err(|e| {
                    FrontendError::from(format!(
                        "Corrupt stored pending tolerance payment bytes: {}",
                        e
                    ))
                })?;

            let tag16_opt: Option<[u8; 16]> = hex::decode(&item.tag16_hex)
                .ok()
                .and_then(|bytes| bytes.try_into().ok());
            let ack_ctx = tag16_opt.and_then(|tag16| {
                let my_identity = service.with_wallet_and_identity(|_, id| id.clone()).ok()?;
                let sync_ctx =
                    crate::services::common::SyncIdentityContext::from_service(service, pw).ok()?;
                let security_policy = state.get_or_load_security_policy(service, pw).ok()?;
                let own_sync_fe =
                    crate::services::common::load_active_own_sync_descriptor(state, service, pw);
                let own_reply_syncs = super::collect_own_reply_syncs(
                    &sync_ctx,
                    &security_policy,
                    own_sync_fe.as_ref(),
                );
                Some((my_identity, sync_ctx.my_ed_sk, tag16, own_reply_syncs))
            });
            let mut queued_ack = false;
            let queue_confirm_ack = |ps: &mut StoredPostState, bundle_id: Option<&str>| -> bool {
                let Some((my_identity, my_ed_sk, tag16, own_reply_syncs)) = &ack_ctx else {
                    return false;
                };
                super::queue_receipt(
                    ps,
                    my_identity,
                    my_ed_sk,
                    &item.sender_did,
                    &item.msg_id,
                    tag16,
                    bundle_id,
                    own_reply_syncs,
                    now_secs,
                );
                true
            };

            let is_conflict = item.l2_evidence.as_ref().is_some_and(|e| e.is_conflict);
            match super::handlers::commit_post_transaction_bundle(
                service,
                state,
                app,
                &container_bytes,
                &all_standards,
                item.l2_evidence.as_ref(),
                &resolved_green_checkouts,
                &borrowed_outgoing_states,
                true,
                pw,
                &baseline,
                &post_state,
                |ps, result| {
                    ps.pending_tolerance_payments.retain(|p| {
                        p.msg_id != item.msg_id || !are_dids_equal(&p.sender_did, &item.sender_did)
                    });
                    ps.processed_msg_ids.insert(
                        scoped_processed_msg_key(&item.sender_did, &item.msg_id),
                        now_secs,
                    );
                    if queue_confirm_ack(ps, Some(&result.header.bundle_id)) {
                        queued_ack = true;
                    }
                },
            )? {
                super::handlers::PostBundleCommitResult::Committed { result, .. } => {
                    let payload =
                        crate::services::transfer_service::build_receive_success_payload_from_result(
                            service,
                            state,
                            &container_bytes,
                            *result,
                            format!("post-{}", item.msg_id),
                            pw,
                        )?;
                    Ok(ConfirmCommitOutcome::Committed {
                        payload: Box::new(payload),
                        is_conflict,
                        queued_ack,
                    })
                }
                super::handlers::PostBundleCommitResult::CoreError(e) => {
                    let is_duplicate =
                        matches!(e, human_money_core::Error::BundleAlreadyProcessed { .. });
                    let is_stale = matches!(
                        e,
                        human_money_core::Error::BundlePredatesCurrentEpoch
                            | human_money_core::Error::BundleAlreadySpentOnL2 { .. }
                    ) || is_duplicate;
                    if is_stale {
                        post_state.pending_tolerance_payments.retain(|p| {
                            p.msg_id != item.msg_id
                                || !are_dids_equal(&p.sender_did, &item.sender_did)
                        });
                        post_state.processed_msg_ids.insert(
                            scoped_processed_msg_key(&item.sender_did, &item.msg_id),
                            now_secs,
                        );
                        if is_duplicate && queue_confirm_ack(&mut post_state, None) {
                            queued_ack = true;
                        }
                        super::merge_post_state_with_service(
                            service,
                            &baseline,
                            &mut post_state,
                            pw,
                        )?;
                        save_post_state_with_service(state, service, &post_state, pw)?;
                    }
                    Ok(ConfirmCommitOutcome::CoreError { err: e, queued_ack })
                }
            }
        },
    )?;

    match outcome {
        ConfirmCommitOutcome::Committed {
            payload,
            is_conflict,
            queued_ack,
        } => {
            if queued_ack {
                state.wake_sync_coordinator(crate::state::SyncWakeRequest {
                    post: true,
                    ..Default::default()
                });
            }
            if is_conflict {
                if let Some(app_handle) = app {
                    use tauri::Emitter;
                    let _ = app_handle.emit("humoco://conflicts-updated", ());
                }
            }
            Ok(*payload)
        }
        ConfirmCommitOutcome::CoreError { err, queued_ack } => {
            if queued_ack {
                state.wake_sync_coordinator(crate::state::SyncWakeRequest {
                    post: true,
                    ..Default::default()
                });
            }
            Err(FrontendError::from(err))
        }
    }
}

/// Dismisses a pending sign request, WoT handshake, inquiry, unsupported notice, or tolerance payment atomically under `state.service`.
pub fn dismiss_pending_post_item_impl(
    item_kind: String,
    id: String,
    password: Option<String>,
    state: &AppState,
) -> Result<(), FrontendError> {
    let (mut service, resolved_pw) = state
        .authorize_and_lock_secret(crate::state::RequiredAccess::DailyPay, password.as_deref())?;
    let pw = resolved_pw.as_deref().map(String::as_str);
    let mut post_state: StoredPostState =
        load_store_or_default(&mut service, STORE_POST_STATE, pw).map_err(FrontendError::from)?;
    match item_kind.as_str() {
        "sign_request" => {
            post_state.pending_sign_requests.retain(|r| r.msg_id != id);
        }
        "wot_handshake" => {
            let scoped_to_remove: Vec<String> = post_state
                .pending_wot_handshakes
                .iter()
                .filter(|h| {
                    h.msg_id == id || scoped_processed_msg_key(&h.sender_did, &h.msg_id) == id
                })
                .map(|h| scoped_processed_msg_key(&h.sender_did, &h.msg_id))
                .collect();
            for key in scoped_to_remove {
                post_state.pending_wot_packages_by_msg_id.remove(&key);
            }
            post_state.pending_wot_packages_by_msg_id.remove(&id);
            post_state.pending_wot_handshakes.retain(|h| {
                h.msg_id != id && scoped_processed_msg_key(&h.sender_did, &h.msg_id) != id
            });
        }
        "unsupported" => {
            post_state.unsupported_messages.retain(|u| u.msg_id != id);
        }
        "tolerance_payment" => {
            post_state
                .pending_tolerance_payments
                .retain(|p| p.msg_id != id);
        }
        "payment_request" => {
            post_state
                .pending_payment_requests
                .retain(|r| r.msg_id != id && r.request_id != id);
        }
        other => {
            return Err(FrontendError::from(format!(
                "Unknown pending post item kind: {}",
                other
            )));
        }
    }
    commit_post_state_and_reconcile_notices(state, &mut service, &post_state, pw)
}

/// Returns the current Post inbox summary enriched with counterparty contact metadata.
pub fn get_post_inbox_summary_impl(
    password: Option<String>,
    state: &AppState,
) -> Result<FrontendPostInboxSummary, FrontendError> {
    let (session, resolved_pw) = if password.is_some() {
        state.authorize_and_begin_session_secret(
            crate::state::RequiredAccess::Unlocked,
            password.as_deref(),
        )?
    } else {
        (state.begin_session_op()?, None)
    };
    let pw = resolved_pw.as_deref().map(String::as_str);
    let mut post_state = load_post_state_read_only_for_session(state, &session, pw)?;
    let now_secs = sync_client::current_unix_timestamp();
    let unacknowledged_payments = post_state
        .outbox_entries
        .iter()
        .filter(|e| e.deposited_server_count > 0 && e.manual_received_confirmed_at.is_none())
        .filter_map(|e| e.bundle_id.clone())
        .collect();
    let pending_outgoing_payments: Vec<FrontendPendingOutgoingPayment> = post_state
        .outbox_entries
        .iter()
        .filter(|e| e.message_class == crate::state::OutboxMessageClass::ValueTransfer)
        .filter_map(|e| {
            let bundle_id = e.bundle_id.clone()?;
            let expires_at = super::effective_outgoing_payment_deadline(e);
            let needs_offline_check = e.deposited_server_count == 0
                && e.manual_received_confirmed_at.is_none()
                && now_secs.saturating_sub(e.created_at) >= super::OUTGOING_PAYMENT_STALL_SECS;
            let is_expiring_soon = e.manual_received_confirmed_at.is_none()
                && now_secs.saturating_add(super::OUTGOING_PAYMENT_FINAL_REMINDER_LEAD_SECS)
                    >= expires_at;
            Some(FrontendPendingOutgoingPayment {
                bundle_id,
                created_at: e.created_at,
                deposited_server_count: e.deposited_server_count,
                expires_at,
                needs_offline_check,
                is_expiring_soon,
                manual_received_confirmed_at: e.manual_received_confirmed_at,
            })
        })
        .collect();
    let resolver = CounterpartyInfoResolver::load_for_session_read_only(state, &session, pw)?;

    for thread in &mut post_state.message_threads {
        let (name, pic, is_contact) = resolver.resolve(&thread.counterparty_did);
        thread.counterparty_name = name;
        thread.counterparty_picture_url = pic;
        thread.is_contact = is_contact;
    }
    post_state
        .message_threads
        .sort_by(|a, b| b.updated_at.cmp(&a.updated_at));

    for req in &mut post_state.pending_sign_requests {
        let (name, _, _) = resolver.resolve(&req.sender_did);
        if name.is_some() {
            req.sender_name = name;
        }
    }

    for hs in &mut post_state.pending_wot_handshakes {
        let (name, _, _) = resolver.resolve(&hs.sender_did);
        if name.is_some() {
            hs.sender_name = name;
        }
    }

    for item in &mut post_state.unsupported_messages {
        if item.sender_name.is_none() {
            let (name, _, _) = resolver.resolve(&item.sender_did);
            item.sender_name = name;
        }
    }

    for req in &mut post_state.pending_payment_requests {
        let (name, _, _) = resolver.resolve(&req.sender_did);
        if name.is_some() {
            req.sender_name = name;
        }
    }

    let pending_tolerance_payments = post_state
        .pending_tolerance_payments
        .clone()
        .into_iter()
        .map(|p| {
            let sender_name = p.sender_name.or_else(|| resolver.resolve(&p.sender_did).0);
            FrontendPendingTolerancePayment {
                msg_id: p.msg_id,
                sender_did: p.sender_did,
                sender_name,
                created_at: p.created_at,
                zone: p.zone,
                error_message: p.error_message,
                has_conflict: p.l2_evidence.is_some_and(|e| e.is_conflict),
            }
        })
        .collect();

    let pending_non_contact_raw: Vec<StoredPendingNonContactPayment> = state
        .with_session_required(
            &session,
            "Active wallet session changed before pending non-contact payments could be loaded",
            |service| {
                if pw.is_none() && !service.is_session_active() {
                    if let Some(cached) = state
                        .read_cache_slot_for_service(service, |c| &c.pending_non_contact_payments)
                    {
                        return Ok(cached);
                    }
                    return Ok(Vec::new());
                }
                let mut list: Vec<StoredPendingNonContactPayment> =
                    load_store_or_default(service, STORE_PENDING_NON_CONTACT_PAYMENTS, pw)
                        .map_err(FrontendError::from)?;
                if let Some(cleanup_now) = service.conservative_cleanup_now_secs() {
                    let before = list.len();
                    prune_expired_pending_non_contact(&mut list, cleanup_now);
                    if list.len() != before {
                        let _ = save_store(service, STORE_PENDING_NON_CONTACT_PAYMENTS, &list, pw);
                    }
                }
                state.write_cache_slot_for_service(
                    service,
                    |c| &mut c.pending_non_contact_payments,
                    Some(list.clone()),
                );
                Ok(list)
            },
        )?;

    let pending_non_contact_payments = pending_non_contact_raw
        .into_iter()
        .map(|p| {
            let sender_name = p.sender_name.or_else(|| resolver.resolve(&p.sender_did).0);
            let l2_status = if !p.l2_status.is_empty() {
                p.l2_status
            } else if p.is_online_green_cached {
                "online_green".to_string()
            } else {
                "offline_yellow".to_string()
            };
            let standard_name = p
                .standard_name
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| p.currency_label.clone());
            FrontendPendingNonContactPayment {
                msg_id: p.msg_id,
                sender_did: p.sender_did,
                sender_name,
                sender_class: p.sender_relation,
                created_at: p.created_at,
                amount: p.amount_display,
                unit: p.currency_label,
                standard_name,
                issuer_did: p.creator_did,
                issuer_name: p.creator_name,
                trust_score: p.trust_score_pct,
                l2_status,
                can_return: p.can_return,
                is_to_creator: p.is_to_creator,
            }
        })
        .collect();

    let post_open_token_b64 = super::current_post_open_token_b64(&post_state);

    Ok(FrontendPostInboxSummary {
        pending_sign_requests: post_state.pending_sign_requests,
        pending_wot_handshakes: post_state.pending_wot_handshakes,
        pending_payment_requests: post_state.pending_payment_requests,
        message_threads: post_state.message_threads,
        unacknowledged_payments,
        pending_outgoing_payments,
        unsupported_messages: post_state.unsupported_messages,
        pending_tolerance_payments,
        pending_non_contact_payments,
        muted_post_senders: post_state.muted_post_senders,
        post_open_token_b64,
        post_open_token_created_at: post_state.post_open_token_created_at,
        post_open_token_last_rotated_at: post_state.post_open_token_last_rotated_at,
    })
}

fn prune_expired_pending_non_contact(
    items: &mut Vec<StoredPendingNonContactPayment>,
    cleanup_now_secs: u64,
) {
    items.retain(|p| cleanup_now_secs.saturating_sub(p.received_at) <= POST_TTL_SECS);
}

struct PostSenderClassifier {
    own_did_can: String,
    full_contact_dids: HashSet<String>,
    network_peer_dids: HashSet<String>,
    muted_or_offender_dids: HashSet<String>,
}

impl PostSenderClassifier {
    fn classify(&self, did: &str) -> SenderTrustClass {
        let can = crate::state::canonicalize_did(did).unwrap_or_else(|_| did.trim().to_string());
        if self.muted_or_offender_dids.contains(&can) {
            SenderTrustClass::MutedOrOffender
        } else if can == self.own_did_can || self.full_contact_dids.contains(&can) {
            SenderTrustClass::FullContact
        } else if self.network_peer_dids.contains(&can) {
            SenderTrustClass::NetworkPeer
        } else {
            SenderTrustClass::UnknownStranger
        }
    }
}

fn build_sender_classifier(
    state: &AppState,
    service: &mut human_money_core::app_service::AppService,
    post_state: &StoredPostState,
    own_did: &str,
    password: Option<&str>,
) -> PostSenderClassifier {
    let own_did_can =
        crate::state::canonicalize_did(own_did).unwrap_or_else(|_| own_did.trim().to_string());
    let mut full_contact_dids = HashSet::new();
    let mut network_peer_dids = HashSet::new();
    let mut muted_or_offender_dids = HashSet::new();

    for muted in &post_state.muted_post_senders {
        let can =
            crate::state::canonicalize_did(muted).unwrap_or_else(|_| muted.trim().to_string());
        if !can.is_empty() {
            muted_or_offender_dids.insert(can);
        }
    }

    if let Ok(contacts) = state.load_contacts(service, password) {
        for c in contacts {
            let can =
                crate::state::canonicalize_did(&c.did).unwrap_or_else(|_| c.did.trim().to_string());
            if !can.is_empty() {
                full_contact_dids.insert(can);
            }
        }
    }
    for t in &post_state.message_threads {
        let can = crate::state::canonicalize_did(&t.counterparty_did)
            .unwrap_or_else(|_| t.counterparty_did.trim().to_string());
        if !can.is_empty() {
            full_contact_dids.insert(can);
        }
    }
    for e in &post_state.outbox_entries {
        if e.msg_id.starts_with(super::outbox::POST_RECEIPT_PREFIX) {
            continue;
        }
        let can = crate::state::canonicalize_did(&e.recipient_did)
            .unwrap_or_else(|_| e.recipient_did.trim().to_string());
        if !can.is_empty() {
            full_contact_dids.insert(can);
        }
    }

    if let Ok(reg) = state.get_or_load_wot_register(service, password) {
        let graph = reg.get_or_build_graph_cache();
        let mut hop_visited = vec![false; graph.id_to_did.len()];
        let mut queue = std::collections::VecDeque::new();
        if !hop_visited.is_empty() {
            hop_visited[0] = true;
            queue.push_back((0u32, 0u8));
        }
        while let Some((idx, dist)) = queue.pop_front() {
            if dist >= 3 {
                continue;
            }
            if let Some(edges) = graph.outgoing.get(idx as usize) {
                for edge in edges {
                    if edge.level == 0 {
                        continue;
                    }
                    let next_idx = edge.to as usize;
                    if next_idx < hop_visited.len() && !hop_visited[next_idx] {
                        hop_visited[next_idx] = true;
                        let target = &graph.id_to_did[next_idx];
                        let can = crate::state::canonicalize_did(target)
                            .unwrap_or_else(|_| target.trim().to_string());
                        if !can.is_empty() {
                            network_peer_dids.insert(can);
                        }
                        queue.push_back((edge.to, dist + 1));
                    }
                }
            }
        }
        // Check KnownOffender status for known DIDs via WoT/Core later per sender too;
        // also check registered offenders in Core wallet:
        let _ = service.with_wallet(|w| {
            for can in full_contact_dids
                .iter()
                .chain(network_peer_dids.iter())
                .cloned()
                .collect::<Vec<_>>()
            {
                if w.assert_not_known_offender(&can).is_err() {
                    muted_or_offender_dids.insert(can);
                }
            }
        });
    }

    if let Ok(Some(cards)) =
        load_store_opt::<humoco_market::CardStore>(service, STORE_MARKET_CARDS, password)
    {
        for sc in cards.cards.values() {
            if sc.hops <= 3 {
                let can = crate::state::canonicalize_did(&sc.card.payload.did)
                    .unwrap_or_else(|_| sc.card.payload.did.trim().to_string());
                if !can.is_empty() {
                    network_peer_dids.insert(can);
                }
            }
        }
    }

    let _ = service.with_wallet(|w| {
        for instance in w.voucher_store.vouchers.values() {
            if let Some(ref cid) = instance.voucher.creator_profile.id {
                let can =
                    crate::state::canonicalize_did(cid).unwrap_or_else(|_| cid.trim().to_string());
                if !can.is_empty() {
                    network_peer_dids.insert(can);
                }
            }
            for tx in &instance.voucher.transactions {
                if let Some(ref sid) = tx.sender_id {
                    let can_s = crate::state::canonicalize_did(sid)
                        .unwrap_or_else(|_| sid.trim().to_string());
                    if !can_s.is_empty() {
                        network_peer_dids.insert(can_s);
                    }
                }
                if !tx.recipient_id.is_empty() {
                    let can_r = crate::state::canonicalize_did(&tx.recipient_id)
                        .unwrap_or_else(|_| tx.recipient_id.trim().to_string());
                    if !can_r.is_empty() {
                        network_peer_dids.insert(can_r);
                    }
                }
            }
        }
    });

    PostSenderClassifier {
        own_did_can,
        full_contact_dids,
        network_peer_dids,
        muted_or_offender_dids,
    }
}

fn is_within_post_grace_window(sunset_at: Option<u64>, now_secs: u64) -> bool {
    sunset_at
        .is_none_or(|sunset| now_secs <= sunset.saturating_add(RELOCATION_POST_POLL_WINDOW_SECS))
}

fn collect_own_inbox_poll_targets(
    security_policy: &SecurityPolicy,
    own_sync: Option<&crate::models::FrontendSyncDescriptor>,
    now_secs: u64,
) -> Vec<humoco_market::DropDescriptor> {
    let mut targets: Vec<humoco_market::DropDescriptor> =
        super::collect_own_post_server_targets(security_policy, own_sync)
            .into_iter()
            .map(Into::into)
            .collect();
    let mut seen: HashSet<String> = targets
        .iter()
        .map(|d| normalize_sync_url(&d.write_url))
        .filter(|u| !u.is_empty())
        .collect();

    // Include own relocated / revoked endpoints (own Postbox, market-selected, and public) still inside the 20-day grace window.
    if let Some(own) = own_sync {
        if is_endpoint_revoked(&own.status) && is_within_post_grace_window(own.sunset_at, now_secs)
        {
            let norm = normalize_sync_url(&own.write_url);
            if !norm.is_empty() && seen.insert(norm) {
                targets.push(own.clone().into());
            }
        }
    }
    for fe in &security_policy.market_selected_syncs {
        if !is_endpoint_revoked(&fe.status) || !is_within_post_grace_window(fe.sunset_at, now_secs)
        {
            continue;
        }
        let norm = normalize_sync_url(&fe.write_url);
        if !norm.is_empty() && seen.insert(norm) {
            targets.push(fe.clone().into());
        }
    }
    for ps in &security_policy.public_syncs {
        if !is_endpoint_revoked(&ps.status)
            || ps.access_pubkey.trim().is_empty()
            || !is_within_post_grace_window(ps.sunset_at, now_secs)
        {
            continue;
        }
        if !ps.authorized_channels.is_empty() && !ps.authorized_channels.iter().any(|c| c == "post")
        {
            continue;
        }
        let norm = normalize_sync_url(&ps.write_url);
        if !norm.is_empty() && seen.insert(norm) {
            targets.push(humoco_market::DropDescriptor {
                write_url: ps.write_url.clone(),
                read_url: ps.read_url.clone(),
                slot_id: Some(ps.access_pubkey.clone()),
                drop_pub: ps.drop_pub.clone(),
            });
        }
    }

    targets
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn send_best_effort_single_post_ack(
    client: &reqwest::Client,
    state: &AppState,
    session: &SessionToken,
    pw: Option<&str>,
    security_policy: &SecurityPolicy,
    own_sync: Option<&crate::models::FrontendSyncDescriptor>,
    sync_ctx: &crate::services::common::SyncIdentityContext,
    source_write_url: Option<&str>,
    tag16_hex: &str,
    now_secs: u64,
) {
    if tag16_hex.is_empty() {
        return;
    }
    let targets = collect_own_inbox_poll_targets(security_policy, own_sync, now_secs);
    let wanted_norm = source_write_url.map(normalize_sync_url).unwrap_or_default();
    let tags = vec![tag16_hex.to_string()];
    let mut failed_norms = Vec::new();
    for desc in targets {
        let norm_w = normalize_sync_url(&desc.write_url);
        if !wanted_norm.is_empty() && norm_w != wanted_norm {
            continue;
        }
        let mut signer = super::make_post_drop_signer(sync_ctx, &desc);
        if sync_client::post_ack(client, &desc.write_url, &tags, &mut signer)
            .await
            .is_err()
        {
            failed_norms.push(norm_w);
        }
    }
    if !failed_norms.is_empty() {
        let _ = state.with_session(session, |service| {
            let mut pc = load_post_poll_cache_with_service(service, pw)?;
            let mut changed = false;
            for nw in &failed_norms {
                if pc.inbox_etags_by_write_url.remove(nw).is_some() {
                    changed = true;
                }
            }
            if changed {
                super::save_post_poll_cache_with_service(state, service, &pc, pw)?;
            }
            Ok(())
        });
    }
}

/// Accepts and commits a parked non-contact payment from `STORE_PENDING_NON_CONTACT_PAYMENTS`
/// after a fresh live L2 verification, sends `POST ?post_ack`, queues `PostDeliveryReceipt`
/// (with `reply_open_token`), and optionally saves the sender as a contact.
pub async fn accept_pending_non_contact_payment_impl(
    app: Option<&tauri::AppHandle>,
    msg_id: String,
    sender_did: String,
    save_as_contact: bool,
    password: Option<String>,
    state: &AppState,
) -> Result<crate::models::ReceiveSuccessPayload, FrontendError> {
    let (session, resolved_pw) = state.authorize_and_begin_session_secret(
        crate::state::RequiredAccess::Full,
        password.as_deref(),
    )?;
    let pw = resolved_pw.as_deref().map(String::as_str);
    let all_standards = crate::services::common::load_all_standard_tomls(app, None);
    let _post_guard = state.post_op_lock.lock().await;
    let now_secs = sync_client::current_unix_timestamp();

    let parked = state.with_session_required(
        &session,
        "Active wallet session changed before loading pending non-contact payment",
        |service| {
            let list: Vec<StoredPendingNonContactPayment> =
                load_store_or_default(service, STORE_PENDING_NON_CONTACT_PAYMENTS, pw)
                    .map_err(FrontendError::from)?;
            list.into_iter()
                .find(|p| p.msg_id == msg_id && are_dids_equal(&p.sender_did, &sender_did))
                .ok_or_else(|| {
                    FrontendError::from("Pending non-contact payment not found".to_string())
                })
        },
    )?;

    use base64::Engine as _;
    let container_bytes = base64::engine::general_purpose::STANDARD
        .decode(&parked.container_b64)
        .map_err(|e| {
            FrontendError::from(format!(
                "Corrupt stored pending non-contact payment bytes: {}",
                e
            ))
        })?;

    // Fresh live L2 pre-commit verification upon explicit user confirmation.
    let verification =
        crate::checkout::verify_bundle_l2_precommit(state, &session, &container_bytes, pw).await?;

    let (l2_evidence_owned, resolved_green_checkouts, is_conflict) = match verification {
        crate::checkout::PrecommitL2Verification::OfflineOnly => (None, Vec::new(), false),
        crate::checkout::PrecommitL2Verification::CleanQuorum {
            lock_receipts,
            green_checkouts,
        } => (
            Some(crate::state::StoredPrecommitL2Evidence {
                lock_receipts,
                competing_entries: Vec::new(),
                is_conflict: false,
                green_checkouts: green_checkouts.iter().map(|g| g.stored.clone()).collect(),
            }),
            green_checkouts,
            false,
        ),
        crate::checkout::PrecommitL2Verification::PastRetentionNeedsManualReview {
            lock_receipts,
            ..
        } => (
            (!lock_receipts.is_empty()).then_some(crate::state::StoredPrecommitL2Evidence {
                lock_receipts,
                competing_entries: Vec::new(),
                is_conflict: false,
                green_checkouts: Vec::new(),
            }),
            Vec::new(),
            false,
        ),
        crate::checkout::PrecommitL2Verification::ConflictDetected {
            lock_receipts,
            competing_entries,
        } => (
            Some(crate::state::StoredPrecommitL2Evidence {
                lock_receipts,
                competing_entries,
                is_conflict: true,
                green_checkouts: Vec::new(),
            }),
            Vec::new(),
            true,
        ),
        crate::checkout::PrecommitL2Verification::RetryLater { reason } => {
            return Err(FrontendError::from(reason));
        }
    };

    enum AcceptCommitOutcome {
        Committed(Box<crate::models::ReceiveSuccessPayload>),
        MovedToToleranceReview(String),
        CoreError(human_money_core::Error),
    }

    let owned_outgoing_states =
        crate::services::l2_anchor_service::probe_incoming_bundle_outgoing_slots(
            state,
            &session,
            &container_bytes,
            pw,
        )
        .await?;
    let borrowed_outgoing_states: Vec<(String, human_money_core::ObservedSlotState<'_>)> =
        owned_outgoing_states
            .iter()
            .map(|(vid, obs)| (vid.clone(), obs.as_observed()))
            .collect();

    let tag16: [u8; 16] = hex::decode(&parked.tag16_hex)
        .ok()
        .and_then(|b| b.try_into().ok())
        .unwrap_or([0u8; 16]);

    let commit_res = state.with_session_required(
        &session,
        "Active wallet session changed before accepting non-contact payment",
        |service| {
            let mut post_state = super::load_post_state_with_service(service, pw)?;
            let baseline = post_state.clone();
            let my_identity = service
                .with_wallet_and_identity(|_, id| id.clone())
                .map_err(FrontendError::from)?;
            let sync_ctx =
                crate::services::common::SyncIdentityContext::from_service(service, pw)?;
            let security_policy = state
                .get_or_load_security_policy(service, pw)
                .map_err(FrontendError::from)?;
            let own_sync_fe =
                crate::services::common::load_active_own_sync_descriptor(state, service, pw);
            let own_reply_syncs = super::collect_own_reply_syncs(
                &sync_ctx,
                &security_policy,
                own_sync_fe.as_ref(),
            );

            match super::handlers::commit_post_transaction_bundle(
                service,
                state,
                app,
                &container_bytes,
                &all_standards,
                l2_evidence_owned.as_ref(),
                &resolved_green_checkouts,
                &borrowed_outgoing_states,
                false,
                pw,
                &baseline,
                &post_state,
                |ps, result| {
                    ps.processed_msg_ids.insert(
                        scoped_processed_msg_key(&parked.sender_did, &parked.msg_id),
                        now_secs,
                    );
                    super::queue_receipt_with_target(
                        ps,
                        &my_identity,
                        &sync_ctx.my_ed_sk,
                        &parked.sender_did,
                        &parked.msg_id,
                        &tag16,
                        Some(&result.header.bundle_id),
                        &own_reply_syncs,
                        now_secs,
                        parked.reply_open_token_b64.clone(),
                        parked.reply_syncs.clone(),
                    );
                },
            )? {
                super::handlers::PostBundleCommitResult::Committed {
                    result,
                    post_state: next_ps,
                } => {
                    post_state = *next_ps;
                    crate::services::transfer_service::apply_receive_companion_side_effects(
                        service, state, &result, pw,
                    );
                    let mut cached_list: Vec<StoredPendingNonContactPayment> =
                        load_store_or_default(service, STORE_PENDING_NON_CONTACT_PAYMENTS, pw)
                            .map_err(FrontendError::from)?;
                    cached_list.retain(|p| {
                        p.msg_id != parked.msg_id || !are_dids_equal(&p.sender_did, &parked.sender_did)
                    });
                    let mut batch = crate::state::ProfileBatchCommit::new();
                    batch.pending_non_contact_payments(cached_list);
                    batch
                        .commit(state, service, pw)
                        .map_err(FrontendError::from)?;

                    if save_as_contact {
                        let existing = state
                            .load_contacts(service, pw)
                            .map(|list| list.iter().any(|c| are_dids_equal(&c.did, &parked.sender_did)))
                            .unwrap_or(false);
                        if existing {
                            let _ = state.update_contact_from_card(
                                service,
                                &parked.sender_did,
                                &parked.reply_syncs,
                                None,
                                pw,
                            );
                        } else {
                            let can_did = crate::state::canonicalize_did(&parked.sender_did)
                                .unwrap_or_else(|_| parked.sender_did.clone());
                            let first_name = parked
                                .sender_name
                                .clone()
                                .filter(|s| !s.trim().is_empty())
                                .unwrap_or_else(|| can_did.clone());
                            let new_contact = crate::models::FrontendContact {
                                did: can_did.clone(),
                                profile: crate::models::FrontendUserProfile {
                                    id: Some(can_did),
                                    first_name: Some(first_name),
                                    ..Default::default()
                                },
                                tags: Vec::new(),
                                added_at: human_money_core::services::utils::get_current_timestamp(),
                                notes: None,
                                trust_level: None,
                                desired_hops: None,
                                has_peer_list: false,
                                peer_list_updated_at: None,
                                is_mutual_contact: false,
                                syncs: parked.reply_syncs.clone(),
                                group_id: None,
                                account_label: None,
                                group_name: None,
                            };
                            let _ = state.save_contact(service, new_contact, pw);
                        }
                    }
                    let _ = state.reconcile_app_notices_with_post_state(service, &post_state, pw);
                    let payload = crate::services::transfer_service::build_receive_success_payload_from_result(
                        service,
                        state,
                        &container_bytes,
                        *result,
                        String::new(),
                        pw,
                    )?;
                    Ok(AcceptCommitOutcome::Committed(Box::new(payload)))
                }
                super::handlers::PostBundleCommitResult::CoreError(err) => {
                    if let Some(zone) = super::handlers::tolerance_zone_for_core_error(&err) {
                        let msg = err.to_string();
                        if !post_state.pending_tolerance_payments.iter().any(|p| {
                            p.msg_id == parked.msg_id
                                && are_dids_equal(&p.sender_did, &parked.sender_did)
                        }) {
                            post_state.pending_tolerance_payments.push(
                                crate::state::StoredPendingTolerancePayment {
                                    msg_id: parked.msg_id.clone(),
                                    sender_did: parked.sender_did.clone(),
                                    sender_name: parked.sender_name.clone(),
                                    created_at: parked.created_at,
                                    zone: zone.to_string(),
                                    error_message: msg.clone(),
                                    tag16_hex: parked.tag16_hex.clone(),
                                    container_b64: parked.container_b64.clone(),
                                    l2_evidence: l2_evidence_owned.clone(),
                                },
                            );
                        }
                        let mut cached_list: Vec<StoredPendingNonContactPayment> =
                            load_store_or_default(service, STORE_PENDING_NON_CONTACT_PAYMENTS, pw)
                                .map_err(FrontendError::from)?;
                        cached_list.retain(|p| {
                            p.msg_id != parked.msg_id
                                || !are_dids_equal(&p.sender_did, &parked.sender_did)
                        });
                        let mut batch = crate::state::ProfileBatchCommit::new();
                        batch.post_state(post_state.clone());
                        batch.pending_non_contact_payments(cached_list);
                        batch
                            .commit(state, service, pw)
                            .map_err(FrontendError::from)?;
                        let _ = state.reconcile_app_notices_with_post_state(service, &post_state, pw);
                        return Ok(AcceptCommitOutcome::MovedToToleranceReview(msg));
                    }
                    Ok(AcceptCommitOutcome::CoreError(err))
                }
            }
        },
    )?;

    match commit_res {
        AcceptCommitOutcome::Committed(payload) => {
            if is_conflict {
                if let Some(app_handle) = app {
                    let _ = app_handle.emit("humoco://conflicts-updated", ());
                }
            }
            if let Ok(Some((sec_pol, own_fe, sync_ctx))) = state.with_session(&session, |service| {
                let sec_pol = state
                    .get_or_load_security_policy(service, pw)
                    .map_err(FrontendError::from)?;
                let own_fe =
                    crate::services::common::load_own_sync_descriptor_for_inbox_poll(service, pw);
                let sync_ctx =
                    crate::services::common::SyncIdentityContext::from_service(service, pw)?;
                Ok((sec_pol, own_fe, sync_ctx))
            }) {
                let client = sync_client::create_sync_http_client();
                send_best_effort_single_post_ack(
                    &client,
                    state,
                    &session,
                    pw,
                    &sec_pol,
                    own_fe.as_ref(),
                    &sync_ctx,
                    parked.source_write_url.as_deref(),
                    &parked.tag16_hex,
                    now_secs,
                )
                .await;
                let mut ps = load_post_state_read_only_for_session(state, &session, pw)?;
                let mid_base = ps.clone();
                let _ = flush_post_slots_impl(
                    state,
                    &session,
                    &mut ps,
                    Some(&parked.sender_did),
                    &parked.reply_syncs,
                    pw,
                )
                .await;
                if ps != mid_base {
                    let _ = merge_and_save_post_state(state, &session, &mid_base, &mut ps, pw);
                }
            }
            Ok(*payload)
        }
        AcceptCommitOutcome::MovedToToleranceReview(msg) => {
            if let Ok(Some((sec_pol, own_fe, sync_ctx))) = state.with_session(&session, |service| {
                let sec_pol = state
                    .get_or_load_security_policy(service, pw)
                    .map_err(FrontendError::from)?;
                let own_fe =
                    crate::services::common::load_own_sync_descriptor_for_inbox_poll(service, pw);
                let sync_ctx =
                    crate::services::common::SyncIdentityContext::from_service(service, pw)?;
                Ok((sec_pol, own_fe, sync_ctx))
            }) {
                let client = sync_client::create_sync_http_client();
                send_best_effort_single_post_ack(
                    &client,
                    state,
                    &session,
                    pw,
                    &sec_pol,
                    own_fe.as_ref(),
                    &sync_ctx,
                    parked.source_write_url.as_deref(),
                    &parked.tag16_hex,
                    now_secs,
                )
                .await;
            }
            Err(FrontendError::with_code(
                "error.transfer.toleranceReviewRequired",
                msg,
            ))
        }
        AcceptCommitOutcome::CoreError(err) => Err(FrontendError::from(err)),
    }
}

/// Dismisses a parked non-contact payment without touching the wallet, sends `POST ?post_ack`,
/// and optionally adds the sender to `muted_post_senders` + immediately rebuilds `PUT ?post_acl`.
pub async fn dismiss_pending_non_contact_payment_impl(
    msg_id: String,
    sender_did: String,
    mute_sender: bool,
    password: Option<String>,
    state: &AppState,
) -> Result<(), FrontendError> {
    let (session, resolved_pw) = state.authorize_and_begin_session_secret(
        crate::state::RequiredAccess::DailyPay,
        password.as_deref(),
    )?;
    let pw = resolved_pw.as_deref().map(String::as_str);
    let _post_guard = state.post_op_lock.lock().await;
    let now_secs = sync_client::current_unix_timestamp();

    let (removed, sec_pol, own_fe, sync_ctx, mut post_state) = state.with_session_required(
        &session,
        "Active wallet session changed before dismissing pending non-contact payment",
        |service| {
            let mut list: Vec<StoredPendingNonContactPayment> =
                load_store_or_default(service, STORE_PENDING_NON_CONTACT_PAYMENTS, pw)
                    .map_err(FrontendError::from)?;
            let idx = list
                .iter()
                .position(|p| p.msg_id == msg_id && are_dids_equal(&p.sender_did, &sender_did))
                .ok_or_else(|| {
                    FrontendError::from("Pending non-contact payment not found".to_string())
                })?;
            let removed = list.remove(idx);
            save_store(service, STORE_PENDING_NON_CONTACT_PAYMENTS, &list, pw)
                .map_err(FrontendError::from)?;

            let mut post_state = super::load_post_state_with_service(service, pw)?;
            post_state.processed_msg_ids.insert(
                scoped_processed_msg_key(&removed.sender_did, &removed.msg_id),
                now_secs,
            );
            if mute_sender {
                let can = crate::state::canonicalize_did(&removed.sender_did)
                    .unwrap_or_else(|_| removed.sender_did.trim().to_string());
                if !can.is_empty()
                    && !post_state
                        .muted_post_senders
                        .iter()
                        .any(|d| are_dids_equal(d, &can))
                {
                    if post_state.muted_post_senders.len() >= super::MAX_MUTED_POST_SENDERS {
                        post_state.muted_post_senders.remove(0);
                    }
                    post_state.muted_post_senders.push(can);
                }
            }
            commit_post_state_and_reconcile_notices(state, service, &post_state, pw)?;

            let sec_pol = state
                .get_or_load_security_policy(service, pw)
                .map_err(FrontendError::from)?;
            let own_fe =
                crate::services::common::load_own_sync_descriptor_for_inbox_poll(service, pw);
            let sync_ctx = crate::services::common::SyncIdentityContext::from_service(service, pw)?;
            Ok((removed, sec_pol, own_fe, sync_ctx, post_state))
        },
    )?;

    let client = sync_client::create_sync_http_client();
    send_best_effort_single_post_ack(
        &client,
        state,
        &session,
        pw,
        &sec_pol,
        own_fe.as_ref(),
        &sync_ctx,
        removed.source_write_url.as_deref(),
        &removed.tag16_hex,
        now_secs,
    )
    .await;

    if mute_sender {
        let _ =
            sync_post_acl_to_own_servers(&client, state, &session, &mut post_state, true, pw).await;
    }
    Ok(())
}

/// Accepts & immediately returns an accidentally sent valid non-contact payment using
/// `reject_and_return_delayed_bundle_impl` (depositing back via DH ticket or `reply_open_token`
/// and keeping `.transfer` bytes in `return_bundle` as fallback), then cleans up server slot.
pub async fn return_pending_non_contact_payment_impl(
    app: Option<&tauri::AppHandle>,
    msg_id: String,
    sender_did: String,
    password: Option<String>,
    state: &AppState,
) -> Result<crate::models::RejectDelayedBundleResult, FrontendError> {
    let (session, resolved_pw) = state.authorize_and_begin_session_secret(
        crate::state::RequiredAccess::Full,
        password.as_deref(),
    )?;
    let pw = resolved_pw.as_deref().map(String::as_str);
    let now_secs = sync_client::current_unix_timestamp();

    let parked = {
        let _post_guard = state.post_op_lock.lock().await;
        state.with_session_required(
            &session,
            "Active wallet session changed before returning pending non-contact payment",
            |service| {
                let list: Vec<StoredPendingNonContactPayment> =
                    load_store_or_default(service, STORE_PENDING_NON_CONTACT_PAYMENTS, pw)
                        .map_err(FrontendError::from)?;
                list.into_iter()
                    .find(|p| p.msg_id == msg_id && are_dids_equal(&p.sender_did, &sender_did))
                    .ok_or_else(|| {
                        FrontendError::from("Pending non-contact payment not found".to_string())
                    })
            },
        )?
    };

    if !parked.can_return || parked.is_to_creator {
        return Err(FrontendError::with_code(
            "error.transfer.cannotReturnPayment",
            "This pending payment cannot be returned automatically.",
        ));
    }

    use base64::Engine as _;
    let container_bytes = base64::engine::general_purpose::STANDARD
        .decode(&parked.container_b64)
        .map_err(|e| {
            FrontendError::from(format!(
                "Corrupt stored pending non-contact payment bytes: {}",
                e
            ))
        })?;

    let mut ret = crate::services::transfer_service::reject_and_return_delayed_bundle_impl(
        app,
        Some(container_bytes),
        None,
        std::collections::HashMap::new(),
        Some(false),
        resolved_pw.as_deref().map(String::from),
        state,
    )
    .await?;

    if ret.outcome == "returned" {
        if let Some(ref mut bundle_res) = ret.return_bundle {
            match super::outbox::deposit_transfer_to_post_with_hints_session(
                &session,
                bundle_res.bundle_id.clone(),
                parked.reply_open_token_b64.clone(),
                parked.reply_syncs.clone(),
                pw,
                state,
            )
            .await
            {
                Ok(dep) => {
                    bundle_res.post_deposit = Some(dep);
                    bundle_res.post_deposit_error = None;
                }
                Err(err) => {
                    bundle_res.post_deposit = None;
                    bundle_res.post_deposit_error = Some(super::format_post_deposit_error(err));
                }
            }
        }
    }

    let _post_guard = state.post_op_lock.lock().await;
    let (sec_pol, own_fe, sync_ctx) = state.with_session_required(
        &session,
        "Active wallet session changed before finalizing non-contact payment return",
        |service| {
            let mut list: Vec<StoredPendingNonContactPayment> =
                load_store_or_default(service, STORE_PENDING_NON_CONTACT_PAYMENTS, pw)
                    .map_err(FrontendError::from)?;
            list.retain(|p| {
                p.msg_id != parked.msg_id || !are_dids_equal(&p.sender_did, &parked.sender_did)
            });
            save_store(service, STORE_PENDING_NON_CONTACT_PAYMENTS, &list, pw)
                .map_err(FrontendError::from)?;

            let mut post_state = super::load_post_state_with_service(service, pw)?;
            post_state.processed_msg_ids.insert(
                scoped_processed_msg_key(&parked.sender_did, &parked.msg_id),
                now_secs,
            );
            commit_post_state_and_reconcile_notices(state, service, &post_state, pw)?;

            let sec_pol = state
                .get_or_load_security_policy(service, pw)
                .map_err(FrontendError::from)?;
            let own_fe =
                crate::services::common::load_own_sync_descriptor_for_inbox_poll(service, pw);
            let sync_ctx = crate::services::common::SyncIdentityContext::from_service(service, pw)?;
            Ok((sec_pol, own_fe, sync_ctx))
        },
    )?;

    let client = sync_client::create_sync_http_client();
    send_best_effort_single_post_ack(
        &client,
        state,
        &session,
        pw,
        &sec_pol,
        own_fe.as_ref(),
        &sync_ctx,
        parked.source_write_url.as_deref(),
        &parked.tag16_hex,
        now_secs,
    )
    .await;

    Ok(ret)
}

/// Removes `sender_did` from `muted_post_senders` and immediately rebuilds `PUT ?post_acl`.
pub async fn unmute_post_sender_impl(
    sender_did: String,
    password: Option<String>,
    state: &AppState,
) -> Result<Vec<String>, FrontendError> {
    let (session, resolved_pw) = state.authorize_and_begin_session_secret(
        crate::state::RequiredAccess::DailyPay,
        password.as_deref(),
    )?;
    let pw = resolved_pw.as_deref().map(String::as_str);
    let _post_guard = state.post_op_lock.lock().await;

    let mut post_state = state.with_session_required(
        &session,
        "Active wallet session changed before unmuting post sender",
        |service| {
            let mut ps = super::load_post_state_with_service(service, pw)?;
            let before = ps.muted_post_senders.len();
            ps.muted_post_senders
                .retain(|d| !are_dids_equal(d, &sender_did));
            if ps.muted_post_senders.len() != before {
                save_post_state_with_service(state, service, &ps, pw)?;
            }
            Ok(ps)
        },
    )?;

    let client = sync_client::create_sync_http_client();
    let _ = sync_post_acl_to_own_servers(&client, state, &session, &mut post_state, true, pw).await;
    Ok(post_state.muted_post_senders)
}

/// Immediately revokes the previous `open_token` (no grace window), generates a fresh 16-byte
/// `open_token`, enforces the 10-minute emergency cooldown, re-signs the own published market
/// card, clears the ACL hash cache, and uploads a fresh `PUT ?post_acl`.
pub async fn rotate_post_open_token_impl(
    password: Option<String>,
    state: &AppState,
) -> Result<FrontendRotatePostOpenTokenResult, FrontendError> {
    let (session, resolved_pw) = state.authorize_and_begin_session_secret(
        crate::state::RequiredAccess::DailyPay,
        password.as_deref(),
    )?;
    let pw = resolved_pw.as_deref().map(String::as_str);
    let _post_guard = state.post_op_lock.lock().await;
    let now_secs = sync_client::current_unix_timestamp();

    let (mut post_state, republish_card, open_token_b64) = state.with_session_required(
        &session,
        "Active wallet session changed before rotating post open token",
        |service| {
            let mut ps = super::load_post_state_with_service(service, pw)?;
            ensure_post_inbox_keys(&mut ps);
            if let Some(last_rot) = ps.post_open_token_last_rotated_at {
                if now_secs >= last_rot {
                    let elapsed = now_secs - last_rot;
                    if elapsed < POST_OPEN_TOKEN_ROTATION_COOLDOWN_SECS {
                        let remaining = POST_OPEN_TOKEN_ROTATION_COOLDOWN_SECS - elapsed;
                        return Err(FrontendError::from(format!(
                            "POST_OPEN_TOKEN_COOLDOWN:{}",
                            remaining
                        )));
                    }
                }
            }

            let mut token = [0u8; 16];
            rand::rngs::OsRng.fill_bytes(&mut token);
            ps.post_open_tokens.clear();
            ps.post_open_tokens.push(token);
            ps.post_open_token_created_at = Some(now_secs);
            ps.post_open_token_last_rotated_at = Some(now_secs);
            save_post_state_with_service(state, service, &ps, pw)?;

            let mut republish_card = false;
            if let Ok(mut stored_card) =
                crate::services::market_service::load_own_market_profile_state(state, service, pw)
            {
                if stored_card.published {
                    if let Ok(drops) = crate::services::market_service::load_drops_from_settings(
                        state, service, None, pw,
                    ) {
                        if crate::services::market_service::rebuild_and_sign_own_card_with_drops(
                            service,
                            &mut stored_card,
                            now_secs,
                            Some(drops),
                            pw,
                        )
                        .is_ok()
                        {
                            let _ = crate::services::market_service::save_own_market_profile_state(
                                state,
                                service,
                                &stored_card,
                                pw,
                            );
                            republish_card = true;
                        }
                    }
                }
            }
            let new_token_b64 = humoco_market::encode_open_token_b64(&token);
            Ok((ps, republish_card, new_token_b64))
        },
    )?;

    let client = sync_client::create_sync_http_client();
    let mut poll_cache = state.with_session_required(
        &session,
        "Active wallet session changed before clearing post ACL cache",
        |service| load_post_poll_cache_with_service(service, pw),
    )?;
    let baseline_cache = poll_cache.clone();
    poll_cache.post_acl_hash_by_write_url.clear();
    let _ = merge_and_save_post_poll_cache(state, &session, &baseline_cache, &mut poll_cache, pw);

    let acl_outcome = sync_post_acl_to_own_servers_with_outcome(
        &client,
        state,
        &session,
        &mut post_state,
        true,
        pw,
    )
    .await;
    if republish_card {
        crate::services::market_service::wake_market_and_backup(state, true);
    }
    Ok(FrontendRotatePostOpenTokenResult {
        open_token_b64,
        updated_at: now_secs,
        acl_synced: acl_outcome.uploaded_count > 0 && acl_outcome.errors.is_empty(),
    })
}

fn open_verified_container(
    container: &SecureContainer,
    my_identity: &UserIdentity,
    sender_did: &str,
    errors: &mut Vec<String>,
) -> Option<Vec<u8>> {
    if container.et != human_money_core::models::secure_container::EncryptionType::Asymmetric {
        errors.push(format!(
            "Rejected PoST container with non-asymmetric encryption type: {:?}",
            container.et
        ));
        return None;
    }

    if let Err(e) = container.verify_integrity() {
        errors.push(format!("Integrity check failed: {}", e));
        return None;
    }

    // Anonymous/stealth `TransactionBundle` containers omit the outer signature per
    // `HMC-SEC-06-02` to prevent a permanent-key de-anonymization oracle; Core's
    // `open_and_verify_bundle` (`S05-F3`) enforces that only anonymous bundles omit
    // it and verifies `bundle.sender_signature`. All other payload types and signed
    // bundles MUST carry a valid container signature from `sender_did`.
    if container.c != PayloadType::TransactionBundle || !container.signature.is_empty() {
        if let Err(e) = container.verify_container_signature(sender_did) {
            errors.push(format!("Container signature check failed: {}", e));
            return None;
        }
    }

    match container.open(Some(my_identity), None) {
        Ok(b) => Some(b),
        Err(e) => {
            let allow_canonical_fallback = my_identity.user_id.contains('@')
                && !matches!(container.c, PayloadType::TransactionBundle)
                && container.c != PayloadType::Generic(PAYLOAD_POST_RECEIPT_V1.to_string());
            let alt_attempt = if allow_canonical_fallback {
                crate::state::canonicalize_did(&my_identity.user_id)
                    .ok()
                    .and_then(|can| {
                        let mut alt = my_identity.clone();
                        alt.user_id = can;
                        container.open(Some(&alt), None).ok()
                    })
            } else {
                None
            };
            if alt_attempt.is_some() {
                return alt_attempt;
            }
            if !matches!(
                e,
                human_money_core::VoucherCoreError::NotAnIntendedRecipient
            ) {
                errors.push(format!("Failed to open container payload: {}", e));
            } else {
                warn!(
                    "Skipped PoST container: NotAnIntendedRecipient (payload={:?})",
                    container.c
                );
            }
            None
        }
    }
}

fn build_post_notices(
    stats: &PostDispatchStats,
    post_state: &StoredPostState,
    now_secs: u64,
) -> Vec<FrontendAppNotice> {
    let mut post_notices = Vec::new();
    if stats.imported_payments > 0 {
        post_notices.push(FrontendAppNotice {
            id: uuid::Uuid::new_v4().to_string(),
            kind: "payment".to_string(),
            created_at: now_secs,
            read: false,
            imported_payments: stats.imported_payments,
            imported_receipts: 0,
            imported_signatures: 0,
            new_sign_requests: 0,
            new_wot_handshakes: 0,
            new_message_threads: 0,
            new_thread_messages: 0,
            imported_cards: 0,
            new_ads: 0,
            counterparty_name: None,
            thread_id: None,
            bundle_id: if stats.imported_payments == 1 {
                stats.last_payment_bundle_id.clone()
            } else {
                None
            },
        });
    }

    if !stats.message_notice_targets.is_empty() {
        let mut grouped: Vec<(String, Option<String>, usize, usize)> = Vec::new();
        for target in &stats.message_notice_targets {
            if !post_state
                .message_threads
                .iter()
                .any(|t| t.thread_id == target.thread_id && t.unread)
            {
                continue;
            }
            if let Some((_, existing_cp, new_t, new_m)) = grouped
                .iter_mut()
                .find(|(tid, _, _, _)| *tid == target.thread_id)
            {
                if existing_cp.is_none() {
                    *existing_cp = target.counterparty_name.clone();
                }
                if target.is_new_thread {
                    *new_t += 1;
                } else {
                    *new_m += 1;
                }
            } else {
                grouped.push((
                    target.thread_id.clone(),
                    target.counterparty_name.clone(),
                    usize::from(target.is_new_thread),
                    usize::from(!target.is_new_thread),
                ));
            }
        }
        for (thread_id, cp_name, new_message_threads, new_thread_messages) in grouped {
            post_notices.push(FrontendAppNotice {
                id: uuid::Uuid::new_v4().to_string(),
                kind: "message".to_string(),
                created_at: now_secs,
                read: false,
                imported_payments: 0,
                imported_receipts: 0,
                imported_signatures: 0,
                new_sign_requests: 0,
                new_wot_handshakes: 0,
                new_message_threads,
                new_thread_messages,
                imported_cards: 0,
                new_ads: 0,
                counterparty_name: cp_name,
                thread_id: Some(thread_id),
                bundle_id: None,
            });
        }
    }

    if stats.new_wot_handshakes > 0 || stats.new_sign_requests > 0 || stats.imported_signatures > 0
    {
        post_notices.push(FrontendAppNotice {
            id: uuid::Uuid::new_v4().to_string(),
            kind: "trust".to_string(),
            created_at: now_secs,
            read: false,
            imported_payments: 0,
            imported_receipts: 0,
            imported_signatures: stats.imported_signatures,
            new_sign_requests: stats.new_sign_requests,
            new_wot_handshakes: stats.new_wot_handshakes,
            new_message_threads: 0,
            new_thread_messages: 0,
            imported_cards: 0,
            new_ads: 0,
            counterparty_name: None,
            thread_id: None,
            bundle_id: None,
        });
    }
    post_notices
}

/// Synchronizes Post channels: prunes expired outbox entries, polls peer and own Post slots,
/// decrypts and dispatches incoming payloads, flushes receipts/outbox, and records notices.
pub async fn sync_post_channels_impl(
    app: Option<&tauri::AppHandle>,
    is_wifi: Option<bool>,
    extra_standards: Option<&HashMap<String, String>>,
    password: Option<String>,
    state: &AppState,
) -> Result<FrontendPostSyncResult, FrontendError> {
    sync_post_channels_with_options_impl(app, is_wifi, extra_standards, false, password, state)
        .await
}

pub async fn sync_post_channels_with_options_impl(
    app: Option<&tauri::AppHandle>,
    is_wifi: Option<bool>,
    extra_standards: Option<&HashMap<String, String>>,
    respect_cooldown: bool,
    password: Option<String>,
    state: &AppState,
) -> Result<FrontendPostSyncResult, FrontendError> {
    let (session, resolved_pw, ui_prefs, security_policy) = {
        let (mut service, resolved_pw) = state.authorize_and_lock_secret(
            crate::state::RequiredAccess::Unlocked,
            password.as_deref(),
        )?;
        let pw = resolved_pw.as_deref().map(String::as_str);
        let session = state.session_token_for_service(&service)?;
        let ui_prefs = state
            .get_or_load_ui_preferences(&mut service, pw)
            .map_err(FrontendError::from)?;
        let security_policy = state
            .get_or_load_security_policy(&mut service, pw)
            .map_err(FrontendError::from)?;
        (session, resolved_pw, ui_prefs, security_policy)
    };
    let pw = resolved_pw.as_deref().map(String::as_str);

    if ui_prefs.market_poll_wifi_only && is_wifi == Some(false) {
        return Ok(FrontendPostSyncResult {
            skipped_wifi_only: true,
            ..Default::default()
        });
    }

    if respect_cooldown && !security_policy.auto_sync_enabled {
        return Ok(FrontendPostSyncResult::default());
    }

    let _post_guard = state.post_op_lock.lock().await;
    let client = sync_client::create_sync_http_client();
    let (signing_ctx, mut post_state, mut poll_cache, cleanup_now_secs) = state
        .with_session_required(
            &session,
            "Active wallet session changed while preparing post sync",
            |service| {
                let ps = crate::services::post_service::load_post_state_with_service(service, pw)?;
                let pc = load_post_poll_cache_with_service(service, pw)?;
                let my_identity = service
                    .with_wallet_and_identity(|_w, id| id.clone())
                    .map_err(FrontendError::from)?;
                let sync_ctx =
                    crate::services::common::SyncIdentityContext::from_service(service, pw)?;
                let own_sync_fe =
                    crate::services::common::load_active_own_sync_descriptor(state, service, pw);
                let own_reply_syncs = crate::services::post_service::collect_own_reply_syncs(
                    &sync_ctx,
                    &security_policy,
                    own_sync_fe.as_ref(),
                );
                let cleanup_now_secs = service.conservative_cleanup_now_secs();
                Ok((
                    super::PostSigningContext {
                        identity: my_identity,
                        sync_ctx,
                        own_reply_syncs,
                    },
                    ps,
                    pc,
                    cleanup_now_secs,
                ))
            },
        )?;
    let mut baseline_post_state = post_state.clone();
    let baseline_poll_cache = poll_cache.clone();
    let now_secs = sync_client::current_unix_timestamp();

    let mut stats = PostDispatchStats::default();

    // 1. Pruning pass (90d TTL for outbox & Cache buffer) — Law 4 conservative clock guard
    let mut cache_modified = false;
    let mut pending_non_contact: Vec<StoredPendingNonContactPayment> = state
        .with_session_required(
            &session,
            "Active wallet session changed while loading pending non-contact cache",
            |service| {
                load_store_or_default(service, STORE_PENDING_NON_CONTACT_PAYMENTS, pw)
                    .map_err(FrontendError::from)
            },
        )?;

    let mut outgoing_notices: Vec<FrontendAppNotice> = Vec::new();
    if let Some(cleanup_now) = cleanup_now_secs {
        // Lazy backfill of voucher courtesy deadline / manual confirmation for ValueTransfer entries.
        let needs_deadline_backfill = post_state.outbox_entries.iter().any(|e| {
            e.message_class == crate::state::OutboxMessageClass::ValueTransfer
                && (e.voucher_deadline_at.is_none() || e.manual_received_confirmed_at.is_none())
                && e.bundle_id.is_some()
        });
        if needs_deadline_backfill {
            let _ = state.with_session(&session, |service| {
                if let Ok(history) = state.load_history_from_disk(service, pw) {
                    for entry in &mut post_state.outbox_entries {
                        if entry.message_class == crate::state::OutboxMessageClass::ValueTransfer
                            && (entry.voucher_deadline_at.is_none()
                                || entry.manual_received_confirmed_at.is_none())
                        {
                            if let Some(ref bid) = entry.bundle_id {
                                if let Some(rec) = history
                                    .iter()
                                    .find(|r| r.direction == "sent" && &r.bundle_id == bid)
                                {
                                    if entry.voucher_deadline_at.is_none() {
                                        entry.voucher_deadline_at =
                                            super::resolve_voucher_courtesy_deadline_secs(
                                                service,
                                                &rec.involved_vouchers,
                                            );
                                    }
                                    if entry.manual_received_confirmed_at.is_none() {
                                        entry.manual_received_confirmed_at =
                                            rec.manual_received_confirmed_at;
                                    }
                                }
                            }
                        }
                    }
                }
                Ok(())
            });
        }

        let before_count = post_state.outbox_entries.len();
        let mut pruned_tags = std::mem::take(&mut post_state.pruned_outbox_tag16s);
        post_state.outbox_entries.retain(|e| {
            if !super::is_outbox_entry_expired(e, cleanup_now) {
                true
            } else {
                push_pruned_outbox_tag16(&mut pruned_tags, e.tag16_hex.clone());
                false
            }
        });
        post_state.pruned_outbox_tag16s = pruned_tags;
        stats.pruned_boxes += before_count - post_state.outbox_entries.len();

        // Emit calm one-time notices for stalled (7d undeposited) and expiring-soon (<=30d left) payments.
        let need_resolver = post_state.outbox_entries.iter().any(|e| {
            if e.message_class != crate::state::OutboxMessageClass::ValueTransfer
                || e.manual_received_confirmed_at.is_some()
                || e.bundle_id.is_none()
            {
                return false;
            }
            let deadline = super::effective_outgoing_payment_deadline(e);
            let stalled = e.deposited_server_count == 0
                && e.reminded_7d_at.is_none()
                && cleanup_now.saturating_sub(e.created_at) >= super::OUTGOING_PAYMENT_STALL_SECS;
            let expiring = e.reminded_335d_at.is_none()
                && cleanup_now.saturating_add(super::OUTGOING_PAYMENT_FINAL_REMINDER_LEAD_SECS)
                    >= deadline;
            stalled || expiring
        });
        if need_resolver {
            let resolver =
                CounterpartyInfoResolver::load_for_session_read_only(state, &session, pw).ok();
            for entry in &mut post_state.outbox_entries {
                if entry.message_class != crate::state::OutboxMessageClass::ValueTransfer
                    || entry.manual_received_confirmed_at.is_some()
                {
                    continue;
                }
                let Some(ref bid) = entry.bundle_id else {
                    continue;
                };
                let counterparty_name = resolver.as_ref().and_then(|r| r.resolve(&entry.recipient_did).0);
                let deadline = super::effective_outgoing_payment_deadline(entry);
                let expiring_due = entry.reminded_335d_at.is_none()
                    && cleanup_now
                        .saturating_add(super::OUTGOING_PAYMENT_FINAL_REMINDER_LEAD_SECS)
                        >= deadline;
                let stalled_due = entry.deposited_server_count == 0
                    && entry.reminded_7d_at.is_none()
                    && cleanup_now.saturating_sub(entry.created_at)
                        >= super::OUTGOING_PAYMENT_STALL_SECS;
                if expiring_due {
                    entry.reminded_335d_at = Some(cleanup_now);
                    if entry.reminded_7d_at.is_none() && stalled_due {
                        entry.reminded_7d_at = Some(cleanup_now);
                    }
                    outgoing_notices.push(FrontendAppNotice {
                        id: format!("out-expiring-{}-{}", &bid[..bid.len().min(16)], cleanup_now),
                        kind: "outgoing_expiring".to_string(),
                        created_at: now_secs,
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
                        counterparty_name,
                        thread_id: None,
                        bundle_id: Some(bid.clone()),
                    });
                } else if stalled_due {
                    entry.reminded_7d_at = Some(cleanup_now);
                    outgoing_notices.push(FrontendAppNotice {
                        id: format!("out-stalled-{}-{}", &bid[..bid.len().min(16)], cleanup_now),
                        kind: "outgoing_stalled".to_string(),
                        created_at: now_secs,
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
                        counterparty_name,
                        thread_id: None,
                        bundle_id: Some(bid.clone()),
                    });
                }
            }
        }

        let cutoff_24h = cleanup_now.saturating_sub(super::NON_CONTACT_ANTI_DUST_WINDOW_SECS);
        post_state.non_contact_auto_accept_log.retain(|_, vec| {
            vec.retain(|ts| *ts > cutoff_24h);
            !vec.is_empty()
        });

        let before_cache = pending_non_contact.len();
        prune_expired_pending_non_contact(&mut pending_non_contact, cleanup_now);
        if pending_non_contact.len() != before_cache {
            cache_modified = true;
        }
    }

    let skip_poll_cooldown = respect_cooldown
        && poll_cache
            .last_poll_at
            .is_some_and(|last| now_secs.saturating_sub(last) < POST_POLL_COOLDOWN_SECS);

    // 2. Sync own POST ACL snapshot whenever not cooling down OR when an active own endpoint
    //    has no confirmed ACL upload yet (diff-checked via hash; 0 HTTP calls if unchanged).
    if !skip_poll_cooldown
        || super::postbox_update::has_unconfirmed_own_post_acl(
            &signing_ctx.own_reply_syncs,
            &poll_cache,
        )
    {
        let acl_errors =
            sync_post_acl_to_own_servers(&client, state, &session, &mut post_state, false, pw)
                .await;
        stats.errors.extend(acl_errors);

        // Reload poll_cache in case sync_post_acl_to_own_servers updated post_acl_hash_by_write_url
        poll_cache = state.with_session_required(
            &session,
            "Active wallet session changed after ACL sync",
            |service| load_post_poll_cache_with_service(service, pw),
        )?;
    }

    // 2b. Single central reconciler: silently announce our ACL-confirmed postbox endpoints to
    //     direct contacts whose last announced hash differs (before flushing outbox below).
    let _ = super::postbox_update::reconcile_own_postbox_announcements(
        state,
        &session,
        &signing_ctx,
        &poll_cache,
        &mut post_state,
        now_secs,
        pw,
    );

    let (polled_syncs, download_retry_after, any_post_poll_succeeded, ack_targets) =
        if skip_poll_cooldown {
            (0usize, None, false, Vec::new())
        } else {

            // 3. Collect ONLY own active (1..=3) + relocated post inbox servers
            let poll_targets = collect_own_inbox_poll_targets(
                &security_policy,
                own_sync_fe_from_ctx(state, &session, pw).as_ref(),
                now_secs,
            );
            let classifier = state.with_session_required(
                &session,
                "Active wallet session changed before classifying senders",
                |service| {
                    Ok(build_sender_classifier(
                        state,
                        service,
                        &post_state,
                        &signing_ctx.identity.user_id,
                        pw,
                    ))
                },
            )?;
            let my_ed_pk = signing_ctx.sync_ctx.my_ed_sk.verifying_key();
            let policy_is_standard = ui_prefs.post_payment_intake_policy != "strict";

            // 4. 1-request GET ?post_inbox per own sync server (ETag / 304)
            let mut polled_syncs = 0usize;
            let mut max_retry_after: Option<u64> = None;
            let mut health_updates: Vec<(String, bool)> = Vec::new();
            let mut downloaded_inboxes: Vec<(
                humoco_market::DropDescriptor,
                String,
                Option<String>,
                Vec<u8>,
            )> = Vec::new();
            let mut incomplete_servers: HashSet<String> = HashSet::new();

            for desc in &poll_targets {
                if !state.is_generation_current(session.generation) {
                    break;
                }
                let norm_w = normalize_sync_url(&desc.write_url);
                if norm_w.is_empty() {
                    continue;
                }
                if state.is_origin_cooling_down(&desc.write_url, std::time::Instant::now()) {
                    incomplete_servers.insert(norm_w);
                    continue;
                }
                polled_syncs += 1;
                let cached_etag = poll_cache
                    .inbox_etags_by_write_url
                    .get(&norm_w)
                    .map(String::as_str);
                let mut signer = super::make_post_drop_signer(&signing_ctx.sync_ctx, desc);
                match sync_client::get_post_inbox(
                    &client,
                    &desc.write_url,
                    cached_etag,
                    &mut signer,
                )
                .await
                {
                    Ok(sync_client::SlotFetchResult::NotModified) => {
                        health_updates.push((desc.write_url.clone(), true));
                    }
                    Ok(sync_client::SlotFetchResult::NotFound) => {
                        poll_cache.inbox_etags_by_write_url.remove(&norm_w);
                        health_updates.push((desc.write_url.clone(), true));
                    }
                    Ok(sync_client::SlotFetchResult::Modified { bytes, etag }) => {
                        health_updates.push((desc.write_url.clone(), true));
                        downloaded_inboxes.push((desc.clone(), norm_w, etag, bytes));
                    }
                    Err(err) => {
                        incomplete_servers.insert(norm_w);
                        if !err.is_local_validation()
                            && !matches!(err.http_status(), Some(403 | 429))
                        {
                            health_updates.push((desc.write_url.clone(), false));
                        }
                        if let Some(secs) = err.retry_after_secs() {
                            max_retry_after = Some(max_retry_after.map_or(secs, |p| p.max(secs)));
                        }
                        stats.errors.push(format!(
                            "GET ?post_inbox failed on {}: {}",
                            desc.write_url, err
                        ));
                    }
                }
            }

            let any_post_poll_succeeded = health_updates.iter().any(|(_, ok)| *ok);
            if !state.is_generation_current(session.generation) {
                return Ok(FrontendPostSyncResult::default());
            }
            if !health_updates.is_empty() {
                let health_changed = state.with_session(&session, |service| {
                    Ok(state.record_contact_sync_health_batch(
                        service,
                        &health_updates,
                        now_secs,
                        pw,
                    ))
                })?;
                if health_changed == Some(true) {
                    if let Some(app_handle) = app {
                        let _ = app_handle
                            .emit("humoco://sync-status-updated", serde_json::Value::Null);
                    }
                }
            }

            // 5. Open HMPOST02 boxes in O(Entries) single pass + Zombie-post_ack filter
            struct DecryptedEnvelopeItem {
                dep_rank: u8,
                sender_did: String,
                sender_class: SenderTrustClass,
                tag16: [u8; 16],
                tag16_hex: String,
                origin_norm_write_url: String,
                envelope: humoco_market::PostEnvelope,
                payload_type: PayloadType,
                decrypted_bytes: Vec<u8>,
            }

            let mut decrypted_items: Vec<DecryptedEnvelopeItem> = Vec::new();
            let mut tags_to_ack_by_write_url: HashMap<String, Vec<String>> = HashMap::new();
            let mut desc_by_norm_url: HashMap<String, humoco_market::DropDescriptor> =
                HashMap::new();
            let mut candidate_etags: HashMap<String, Option<String>> = HashMap::new();
            let mut boxes_processed: usize = 0;

            for (desc, norm_w, etag, slot_bytes) in downloaded_inboxes {
                desc_by_norm_url.insert(norm_w.clone(), desc);
                candidate_etags.insert(norm_w.clone(), etag);

                if slot_bytes.len() > sync_client::MAX_POST_INBOX_BODY_BYTES {
                    incomplete_servers.insert(norm_w);
                    continue;
                }
                if slot_bytes.len() < 10 || &slot_bytes[0..8] != POST_SLOT_MAGIC {
                    continue;
                }
                let entries = match humoco_market::decode_post_slot(&slot_bytes) {
                    Ok(e) => e,
                    Err(e) => {
                        incomplete_servers.insert(norm_w);
                        stats
                            .errors
                            .push(format!("Failed to decode HMPOST02 inbox: {}", e));
                        continue;
                    }
                };

                for box_entry in entries {
                    if boxes_processed >= MAX_BOXES_PER_POLL {
                        incomplete_servers.insert(norm_w.clone());
                        break;
                    }
                    boxes_processed += 1;

                    let tag16_hex = hex::encode(box_entry.tag16);
                    let envelope = match try_open_post_box(
                        &signing_ctx.sync_ctx.my_ed_sk,
                        &my_ed_pk,
                        &box_entry,
                    ) {
                        Ok(Some(env)) => env,
                        Ok(None) => continue,
                        Err(e) => {
                            warn!("Rejected tampered/invalid post box {}: {}", tag16_hex, e);
                            continue;
                        }
                    };

                    let msg_id_trimmed = envelope.msg_id.trim();
                    if msg_id_trimmed.is_empty()
                        || envelope.msg_id.len() > MAX_POST_MSG_ID_LEN
                        || envelope.msg_id.chars().any(char::is_control)
                    {
                        stats
                            .errors
                            .push("Rejected post entry: invalid msg_id".to_string());
                        tags_to_ack_by_write_url
                            .entry(norm_w.clone())
                            .or_default()
                            .push(tag16_hex);
                        continue;
                    }

                    let Ok(parsed_sender) =
                        human_money_core::ValidatedUserId::parse(&envelope.sender_did)
                    else {
                        tags_to_ack_by_write_url
                            .entry(norm_w.clone())
                            .or_default()
                            .push(tag16_hex);
                        continue;
                    };
                    let sender_did = parsed_sender.into_string();
                    let scoped_key = scoped_processed_msg_key(&sender_did, &envelope.msg_id);

                    // Zombie-post_ack protection: already locally committed in an earlier poll -> ack now!
                    if post_state.processed_msg_ids.contains_key(&scoped_key) {
                        tags_to_ack_by_write_url
                            .entry(norm_w.clone())
                            .or_default()
                            .push(tag16_hex);
                        continue;
                    }

                    // Already parked in Cache buffer -> leave on server un-acked with 0 extra L2 work.
                    if pending_non_contact.iter().any(|p| {
                        p.msg_id == envelope.msg_id && are_dids_equal(&p.sender_did, &sender_did)
                    }) {
                        continue;
                    }

                    let container: SecureContainer =
                        match SecureContainer::from_json_bytes(&envelope.container_bytes) {
                            Ok(c) => c,
                            Err(e) => {
                                stats
                                    .errors
                                    .push(format!("Failed to parse SecureContainer: {}", e));
                                continue;
                            }
                        };

                    let Some(decrypted_bytes) = open_verified_container(
                        &container,
                        &signing_ctx.identity,
                        &sender_did,
                        &mut stats.errors,
                    ) else {
                        continue;
                    };

                    let sender_class = classifier.classify(&sender_did);
                    let dep_rank = match &container.c {
                        PayloadType::TrustAssertion => 0,
                        PayloadType::Generic(ref s)
                            if s == PAYLOAD_MESSAGE_THREAD_START_V1
                                || s == humoco_market::PAYLOAD_GUARDIAN_ASSIGN_V1 =>
                        {
                            0
                        }
                        PayloadType::Generic(ref s)
                            if s == PAYLOAD_MESSAGE_THREAD_REPLY_V1
                                || s == humoco_market::PAYLOAD_GUARDIAN_LOCATOR_V1 =>
                        {
                            2
                        }
                        _ => 1,
                    };

                    decrypted_items.push(DecryptedEnvelopeItem {
                        dep_rank,
                        sender_did,
                        sender_class,
                        tag16: box_entry.tag16,
                        tag16_hex,
                        origin_norm_write_url: norm_w.clone(),
                        envelope,
                        payload_type: container.c.clone(),
                        decrypted_bytes,
                    });
                }
            }

            if !decrypted_items.is_empty() {
                let mut batch_offenders: HashSet<String> = HashSet::new();
                let _ = state.with_session(&session, |service| {
                    let _ = service.with_wallet(|w| {
                        for item in &decrypted_items {
                            if w.assert_not_known_offender(&item.sender_did).is_err() {
                                batch_offenders.insert(item.sender_did.clone());
                            }
                        }
                    });
                    Ok(())
                });
                if !batch_offenders.is_empty() {
                    for item in &mut decrypted_items {
                        if batch_offenders.contains(&item.sender_did) {
                            item.sender_class = SenderTrustClass::MutedOrOffender;
                        }
                    }
                }
            }

            decrypted_items.sort_by(|a, b| {
                a.dep_rank
                    .cmp(&b.dep_rank)
                    .then(a.envelope.created_at.cmp(&b.envelope.created_at))
                    .then_with(|| a.envelope.msg_id.cmp(&b.envelope.msg_id))
            });

            for item in decrypted_items {
                let scoped_key = scoped_processed_msg_key(&item.sender_did, &item.envelope.msg_id);
                if post_state.processed_msg_ids.contains_key(&scoped_key) {
                    tags_to_ack_by_write_url
                        .entry(item.origin_norm_write_url)
                        .or_default()
                        .push(item.tag16_hex);
                    continue;
                }

                let env_ctx = PostEnvelopeContext {
                    state,
                    session: &session,
                    app,
                    extra_standards,
                    password: pw,
                    my_identity: &signing_ctx.identity,
                    my_ed_sk: &signing_ctx.sync_ctx.my_ed_sk,
                    own_reply_syncs: &signing_ctx.own_reply_syncs,
                    sender_did: &item.sender_did,
                    envelope: &item.envelope,
                    tag16: &item.tag16,
                    decrypted_bytes: &item.decrypted_bytes,
                    now_secs,
                };

                match dispatch_post_payload_with_routing(
                    &env_ctx,
                    &item.payload_type,
                    item.sender_class,
                    &item.origin_norm_write_url,
                    policy_is_standard,
                    &mut post_state,
                    &mut baseline_post_state,
                    &mut stats,
                    &mut pending_non_contact,
                    &mut cache_modified,
                )
                .await
                {
                    PostDispatchOutcome::Handled => {
                        post_state.processed_msg_ids.insert(scoped_key, now_secs);
                        tags_to_ack_by_write_url
                            .entry(item.origin_norm_write_url)
                            .or_default()
                            .push(item.tag16_hex);
                        if item.sender_class == SenderTrustClass::FullContact
                            && !item.envelope.reply_drops.is_empty()
                        {
                            let reply_dtos =
                                crate::services::sync_endpoints::sanitize_untrusted_sync_descriptors(
                                    &item.envelope.reply_drops,
                                    humoco_market::MAX_CARD_DROPS,
                                );
                            if !reply_dtos.is_empty() {
                                let committed = state.with_session(&session, |service| {
                                    let changed = state.update_contact_from_card(
                                        service,
                                        &item.sender_did,
                                        &reply_dtos,
                                        None,
                                        pw,
                                    )?;
                                    Ok(changed)
                                })?;
                                match committed {
                                    Some(true) => {
                                        stats.updated_contact_syncs += 1;
                                    }
                                    Some(false) => {}
                                    None => {
                                        break;
                                    }
                                }
                            }
                        }
                    }
                    PostDispatchOutcome::DiscardedAndAck => {
                        post_state.processed_msg_ids.insert(scoped_key, now_secs);
                        tags_to_ack_by_write_url
                            .entry(item.origin_norm_write_url)
                            .or_default()
                            .push(item.tag16_hex);
                    }
                    PostDispatchOutcome::ParkedInCache => {
                        // Intentionally leave on server without post_ack until user decides.
                    }
                    PostDispatchOutcome::UnsupportedPayload { payload_type } => {
                        if item.sender_class == SenderTrustClass::FullContact
                            || (item.sender_class == SenderTrustClass::NetworkPeer
                                && payload_type == "payment_standard_mismatch")
                        {
                            let (sender_name, _, _) = resolve_counterparty_info_for_session(
                                state,
                                &session,
                                &item.sender_did,
                                pw,
                            );
                            if !post_state.unsupported_messages.iter().any(|u| {
                                u.msg_id == item.envelope.msg_id
                                    && are_dids_equal(&u.sender_did, &item.sender_did)
                            }) {
                                if post_state.unsupported_messages.len() >= 50 {
                                    post_state.unsupported_messages.remove(0);
                                }
                                post_state.unsupported_messages.push(
                                    crate::models::FrontendUnsupportedPostItem {
                                        msg_id: item.envelope.msg_id.clone(),
                                        sender_did: item.sender_did.clone(),
                                        sender_name,
                                        payload_type,
                                        created_at: clamp_post_ts(
                                            item.envelope.created_at,
                                            now_secs,
                                        ),
                                    },
                                );
                                stats.new_unsupported_messages += 1;
                            }
                        }
                        post_state.processed_msg_ids.insert(scoped_key, now_secs);
                        tags_to_ack_by_write_url
                            .entry(item.origin_norm_write_url)
                            .or_default()
                            .push(item.tag16_hex);
                    }
                    PostDispatchOutcome::RetryLater => {
                        incomplete_servers.insert(item.origin_norm_write_url);
                    }
                }
            }

            for (norm_w, etag_opt) in candidate_etags {
                if incomplete_servers.contains(&norm_w) {
                    continue;
                }
                let has_pending_ack = tags_to_ack_by_write_url
                    .get(&norm_w)
                    .is_some_and(|tags| !tags.is_empty());
                // Never cache a pre-ack ETag: if POST ?post_ack drops, subsequent polls would get
                // 304 Not Modified and skip zombie-ack recovery until an unrelated message arrives.
                if has_pending_ack {
                    poll_cache.inbox_etags_by_write_url.remove(&norm_w);
                } else if let Some(et) = etag_opt {
                    poll_cache.inbox_etags_by_write_url.insert(norm_w, et);
                } else {
                    poll_cache.inbox_etags_by_write_url.remove(&norm_w);
                }
            }
            if polled_syncs > 0 && incomplete_servers.is_empty() {
                poll_cache.last_poll_at = Some(now_secs);
            }

            let ack_targets: Vec<(humoco_market::DropDescriptor, Vec<String>)> =
                tags_to_ack_by_write_url
                    .into_iter()
                    .filter_map(|(norm_w, mut tags)| {
                        tags.sort();
                        tags.dedup();
                        let desc = desc_by_norm_url.get(&norm_w)?.clone();
                        (!tags.is_empty()).then_some((desc, tags))
                    })
                    .collect();

            (
                polled_syncs,
                max_retry_after,
                any_post_poll_succeeded,
                ack_targets,
            )
        };

    // 6. Strict commit-before-ack order: persist StoredPostState, StoredPostPollCache, and
    //    STORE_PENDING_NON_CONTACT_PAYMENTS BEFORE sending POST ?post_ack!
    if !state.is_generation_current(session.generation) {
        return Ok(FrontendPostSyncResult::default());
    }
    let final_cleanup_now_secs = state
        .with_session(&session, |service| {
            Ok(service.conservative_cleanup_now_secs())
        })
        .ok()
        .flatten()
        .flatten();
    if let Some(cleanup_now) = final_cleanup_now_secs {
        super::prune_expired_processed_msg_ids(&mut post_state.processed_msg_ids, cleanup_now);
    }
    if post_state != baseline_post_state {
        merge_and_save_post_state(state, &session, &baseline_post_state, &mut post_state, pw)?;
        baseline_post_state = post_state.clone();
    }
    if cache_modified {
        state.with_session_required(
            &session,
            "Active wallet session changed before saving pending non-contact cache",
            |service| {
                save_store(
                    service,
                    STORE_PENDING_NON_CONTACT_PAYMENTS,
                    &pending_non_contact,
                    pw,
                )
                .map_err(FrontendError::from)
            },
        )?;
    }
    if poll_cache != baseline_poll_cache {
        merge_and_save_post_poll_cache(state, &session, &baseline_poll_cache, &mut poll_cache, pw)?;
    }

    // 7. Send POST ?post_ack ONLY after durable local commit succeeded.
    for (desc, tags) in ack_targets {
        if !state.is_generation_current(session.generation) {
            break;
        }
        let mut signer = super::make_post_drop_signer(&signing_ctx.sync_ctx, &desc);
        if let Err(err) = sync_client::post_ack(&client, &desc.write_url, &tags, &mut signer).await
        {
            stats.errors.push(format!(
                "POST ?post_ack failed on {}: {}",
                desc.write_url, err
            ));
        }
    }

    let mut post_notices = build_post_notices(&stats, &post_state, now_secs);
    post_notices.extend(outgoing_notices);
    let pre_flush_sync_ts = if any_post_poll_succeeded {
        Some(now_secs)
    } else {
        None
    };
    if pre_flush_sync_ts.is_some() || !post_notices.is_empty() {
        let _ = state.with_session(&session, |service| {
            state.append_app_notices_with_service(service, pre_flush_sync_ts, post_notices, pw);
            let _ = state.reconcile_app_notices_with_post_state(service, &post_state, pw);
            Ok(())
        });
    }

    let flush_outcome =
        flush_post_slots_impl(state, &session, &mut post_state, None, &[], pw).await;
    let uploaded_to = flush_outcome.deposited_to;
    let retry_after_secs = match (download_retry_after, flush_outcome.max_retry_after_secs) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    };
    let deferred_no_addr_count = flush_outcome
        .errors
        .iter()
        .filter(|e| *e == "error.sync.noRecipientAddress")
        .count();
    if deferred_no_addr_count > 0 {
        log::debug!(
            "PoST flush skipped {} deferred outbox box(es) with no recipient sync address yet",
            deferred_no_addr_count
        );
    }
    stats.errors.extend(
        flush_outcome
            .errors
            .into_iter()
            .filter(|e| e != "error.sync.noRecipientAddress"),
    );

    if !state.is_generation_current(session.generation) {
        return Ok(FrontendPostSyncResult::default());
    }
    if post_state != baseline_post_state {
        merge_and_save_post_state(state, &session, &baseline_post_state, &mut post_state, pw)?;
    }
    if uploaded_to > 0 {
        let _ = state.with_session(&session, |service| {
            if pre_flush_sync_ts.is_none() {
                state.append_app_notices_with_service(service, Some(now_secs), Vec::new(), pw);
            }
            let _ = state.reconcile_app_notices_with_post_state(service, &post_state, pw);
            Ok(())
        });
    }

    let has_activity = uploaded_to > 0
        || stats.imported_payments > 0
        || stats.imported_receipts > 0
        || stats.imported_signatures > 0
        || stats.new_sign_requests > 0
        || stats.new_wot_handshakes > 0
        || stats.new_payment_requests > 0
        || stats.imported_wot_lists > 0
        || stats.new_message_threads > 0
        || stats.new_thread_messages > 0
        || stats.updated_contact_syncs > 0
        || stats.new_tolerance_payments > 0
        || stats.new_non_contact_payments > 0
        || stats.new_unsupported_messages > 0;

    if !stats.errors.is_empty() {
        let preview = super::format_error_preview(&stats.errors, 5, 160);
        warn!(
            "Post sync degraded: error_count={}, imported_payments={}, first_errors=[{}]",
            stats.errors.len(),
            stats.imported_payments,
            preview
        );
    } else if has_activity {
        log::info!(
            "PoST sync completed: polled={} imported_payments={} receipts={} handshakes={} messages={} parked={} unsupported={} uploaded={}",
            polled_syncs,
            stats.imported_payments,
            stats.imported_receipts,
            stats.new_wot_handshakes,
            stats.new_message_threads + stats.new_thread_messages,
            stats.new_tolerance_payments + stats.new_non_contact_payments,
            stats.new_unsupported_messages,
            uploaded_to
        );
    }

    Ok(FrontendPostSyncResult {
        uploaded_to,
        polled_syncs,
        imported_payments: stats.imported_payments,
        imported_receipts: stats.imported_receipts,
        imported_signatures: stats.imported_signatures,
        new_sign_requests: stats.new_sign_requests,
        new_wot_handshakes: stats.new_wot_handshakes,
        new_payment_requests: stats.new_payment_requests,
        imported_wot_lists: stats.imported_wot_lists,
        new_message_threads: stats.new_message_threads,
        new_thread_messages: stats.new_thread_messages,
        updated_contact_syncs: stats.updated_contact_syncs,
        new_tolerance_payments: stats.new_tolerance_payments,
        new_non_contact_payments: stats.new_non_contact_payments,
        new_unsupported_messages: stats.new_unsupported_messages,
        pruned_boxes: stats.pruned_boxes,
        deferred_outbox_boxes: flush_outcome.deferred_count,
        skipped_wifi_only: false,
        errors: stats.errors,
        retry_after_secs,
    })
}

fn own_sync_fe_from_ctx(
    state: &AppState,
    session: &crate::session::SessionToken,
    pw: Option<&str>,
) -> Option<crate::models::FrontendSyncDescriptor> {
    state
        .with_session(session, |service| {
            Ok(crate::services::common::load_own_sync_descriptor_for_inbox_poll(service, pw))
        })
        .ok()
        .flatten()
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stage4b_revoked_endpoint_remains_readable_for_post_inbox_polling() {
        let rev_drop = crate::test_support::test_ed25519_pub_hex(0x31);
        let rev_access = crate::test_support::test_ed25519_pub_hex(0x32);
        let policy = crate::settings::SecurityPolicy {
            market_selected_syncs: vec![crate::models::FrontendSyncDescriptor {
                write_url: "https://revoked-own.example/sync.php".to_string(),
                read_url: "https://revoked-own.example/d".to_string(),
                slot_id: None,
                drop_pub: rev_drop.clone(),
                status: "revoked".to_string(),
                ..Default::default()
            }],
            public_syncs: vec![crate::settings::StoredPublicSync {
                write_url: "https://revoked-pub.example/sync.php".to_string(),
                read_url: "https://revoked-pub.example/d".to_string(),
                drop_pub: rev_drop,
                access_pubkey: rev_access,
                enabled: false,
                status: "revoked".to_string(),
                authorized_channels: vec!["post".to_string()],
                register_url: None,
                sunset_at: Some(1_760_000_000),
                revocation_reason: Some("relocated".to_string()),
                replacement: None,
                ..Default::default()
            }],
            ..Default::default()
        };

        let targets = collect_own_inbox_poll_targets(&policy, None, 1_760_000_010);
        assert!(targets
            .iter()
            .any(|t| t.write_url == "https://revoked-own.example/sync.php"));
        assert!(targets
            .iter()
            .any(|t| t.write_url == "https://revoked-pub.example/sync.php"));

        let expired_targets = collect_own_inbox_poll_targets(
            &policy,
            None,
            1_760_000_000 + RELOCATION_POST_POLL_WINDOW_SECS + 1,
        );
        assert!(!expired_targets
            .iter()
            .any(|t| t.write_url == "https://revoked-pub.example/sync.php"));
    }

    #[test]
    fn m8_own_revoked_postbox_and_market_grace_expiry() {
        let drop_pub = crate::test_support::test_ed25519_pub_hex(0x41);
        let t0 = 1_760_000_000u64;
        let own_revoked = crate::models::FrontendSyncDescriptor {
            write_url: "https://own-relocated.example/sync.php".to_string(),
            read_url: "https://own-relocated.example/d".to_string(),
            slot_id: None,
            drop_pub: drop_pub.clone(),
            status: "revoked".to_string(),
            sunset_at: Some(t0),
            ..Default::default()
        };
        let policy = crate::settings::SecurityPolicy {
            market_selected_syncs: vec![crate::models::FrontendSyncDescriptor {
                write_url: "https://market-relocated.example/sync.php".to_string(),
                read_url: "https://market-relocated.example/d".to_string(),
                slot_id: None,
                drop_pub,
                status: "revoked".to_string(),
                sunset_at: Some(t0),
                ..Default::default()
            }],
            ..Default::default()
        };

        let within_grace = collect_own_inbox_poll_targets(&policy, Some(&own_revoked), t0 + 10);
        assert!(
            within_grace
                .iter()
                .any(|t| t.write_url == "https://own-relocated.example/sync.php"),
            "M8: own revoked postbox must be polled inside 20d relocation grace window"
        );
        assert!(within_grace
            .iter()
            .any(|t| t.write_url == "https://market-relocated.example/sync.php"));

        let after_grace = collect_own_inbox_poll_targets(
            &policy,
            Some(&own_revoked),
            t0 + RELOCATION_POST_POLL_WINDOW_SECS + 1,
        );
        assert!(
            !after_grace
                .iter()
                .any(|t| t.write_url == "https://own-relocated.example/sync.php"),
            "M8: own revoked postbox must stop polling after 20d grace window expires"
        );
        assert!(
            !after_grace
                .iter()
                .any(|t| t.write_url == "https://market-relocated.example/sync.php"),
            "M8: revoked market_selected_syncs must stop polling after 20d grace window expires"
        );
    }

    #[test]
    fn test_build_post_notices_sets_bundle_id_only_for_single_payment() {
        let post_state = StoredPostState::default();

        let mut single_stats = PostDispatchStats::default();
        single_stats.record_imported_payment("bundle-only-1");
        let single_notices = build_post_notices(&single_stats, &post_state, 100);
        assert_eq!(single_notices.len(), 1);
        assert_eq!(single_notices[0].kind, "payment");
        assert_eq!(single_notices[0].imported_payments, 1);
        assert_eq!(
            single_notices[0].bundle_id.as_deref(),
            Some("bundle-only-1")
        );

        let mut multi_stats = PostDispatchStats::default();
        multi_stats.record_imported_payment("bundle-first");
        multi_stats.record_imported_payment("bundle-second");
        let multi_notices = build_post_notices(&multi_stats, &post_state, 200);
        assert_eq!(multi_notices.len(), 1);
        assert_eq!(multi_notices[0].kind, "payment");
        assert_eq!(multi_notices[0].imported_payments, 2);
        assert_eq!(multi_notices[0].bundle_id, None);
    }

    fn make_test_outbox(
        msg_id: &str,
        message_class: crate::state::OutboxMessageClass,
        created_at: u64,
        deposited_server_count: u32,
    ) -> crate::state::PostOutboxEntry {
        crate::state::PostOutboxEntry {
            msg_id: msg_id.to_string(),
            recipient_did: "did:test:bob".to_string(),
            tag16_hex: "00".repeat(16),
            bundle_id: Some("bundle-test-1".to_string()),
            message_class,
            entry: humoco_market::PostBoxEntry {
                ephemeral_pk: [0; 32],
                msg_nonce: [0; 24],
                tag16: [0; 16],
                ciphertext: Vec::new(),
            },
            created_at,
            deposited_server_count,
            target_open_token_b64: None,
            target_syncs: Vec::new(),
            last_attempt_at: None,
            voucher_deadline_at: None,
            manual_received_confirmed_at: None,
            reminded_7d_at: None,
            reminded_335d_at: None,
        }
    }

    #[test]
    fn outgoing_payment_expiry_respects_365d_voucher_deadline_and_manual_confirm_90d() {
        let t0 = 1_700_000_000u64;
        // 1. Unconfirmed ValueTransfer (both undeposited and deposited > 90d) survives past 90d up to day 365
        for deposited in [0u32, 1u32] {
            let entry = make_test_outbox(
                "pay-1",
                crate::state::OutboxMessageClass::ValueTransfer,
                t0,
                deposited,
            );
            assert!(!super::super::is_outbox_entry_expired(&entry, t0 + 91 * 86_400));
            assert!(!super::super::is_outbox_entry_expired(&entry, t0 + 364 * 86_400));
            assert!(super::super::is_outbox_entry_expired(&entry, t0 + 365 * 86_400));
        }

        // 2. Shorter voucher courtesy deadline caps unconfirmed retention
        let mut short_voucher = make_test_outbox(
            "pay-short",
            crate::state::OutboxMessageClass::ValueTransfer,
            t0,
            0,
        );
        short_voucher.voucher_deadline_at = Some(t0 + 120 * 86_400);
        assert!(!super::super::is_outbox_entry_expired(
            &short_voucher,
            t0 + 119 * 86_400
        ));
        assert!(super::super::is_outbox_entry_expired(
            &short_voucher,
            t0 + 120 * 86_400
        ));

        // 3. Manual confirmation retains for 90d from confirmation timestamp
        let mut confirmed = make_test_outbox(
            "pay-conf",
            crate::state::OutboxMessageClass::ValueTransfer,
            t0,
            0,
        );
        let conf_at = t0 + 15 * 86_400;
        confirmed.manual_received_confirmed_at = Some(conf_at);
        assert!(!super::super::is_outbox_entry_expired(
            &confirmed,
            conf_at + 89 * 86_400
        ));
        assert!(super::super::is_outbox_entry_expired(
            &confirmed,
            conf_at + 90 * 86_400
        ));

        // 4. Control keeps 90d and relay keeps 7d
        let relay = make_test_outbox(
            "pbrel-abcd-1",
            crate::state::OutboxMessageClass::Control,
            t0,
            0,
        );
        assert!(!super::super::is_outbox_entry_expired(&relay, t0 + 7 * 86_400));
        assert!(super::super::is_outbox_entry_expired(&relay, t0 + 7 * 86_400 + 1));

        let ctrl = make_test_outbox(
            "pbupd-1",
            crate::state::OutboxMessageClass::Control,
            t0,
            0,
        );
        assert!(!super::super::is_outbox_entry_expired(&ctrl, t0 + POST_TTL_SECS));
        assert!(super::super::is_outbox_entry_expired(&ctrl, t0 + POST_TTL_SECS + 1));
    }

    #[test]
    fn outgoing_payment_throttle_starts_at_7d_and_resets_after_24h_or_clear() {
        let t0 = 1_700_000_000u64;
        let mut entry = make_test_outbox(
            "pay-throttle",
            crate::state::OutboxMessageClass::ValueTransfer,
            t0,
            0,
        );
        // Before day 7: never throttled even with recent attempt
        entry.last_attempt_at = Some(t0 + 6 * 86_400 - 60);
        assert!(!super::super::is_outbox_entry_throttled(&entry, t0 + 6 * 86_400));

        // At day 7 with attempt < 24h ago: throttled
        let day7 = t0 + 7 * 86_400;
        entry.last_attempt_at = Some(day7 - (86_400 - 1));
        assert!(super::super::is_outbox_entry_throttled(&entry, day7));

        // At day 7 with attempt == 24h ago: unthrottled
        entry.last_attempt_at = Some(day7 - 86_400);
        assert!(!super::super::is_outbox_entry_throttled(&entry, day7));

        // Resetting last_attempt_at (manual retry or postbox_update) unthrottles immediately
        entry.last_attempt_at = None;
        assert!(!super::super::is_outbox_entry_throttled(&entry, day7));

        // Already deposited entry is not throttled by this rule
        entry.deposited_server_count = 1;
        entry.last_attempt_at = Some(day7);
        assert!(!super::super::is_outbox_entry_throttled(&entry, day7));
    }
}
