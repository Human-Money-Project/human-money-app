use std::collections::HashMap;

use chrono::Utc;
use ed25519_dalek::SigningKey;
use human_money_core::crypto::get_pubkey_from_user_id;
use human_money_core::models::profile::UserIdentity;
use human_money_core::models::secure_container::PayloadType;
use humoco_market::{
    validate_message_thread_reply, validate_message_thread_start,
    validate_payment_request_post_payload, validate_post_delivery_receipt,
    validate_wot_handshake_assertion, MessageThreadReply, MessageThreadStart,
    PaymentRequestPostPayload, PostDeliveryReceipt, PostEnvelope, WotHandshakeAssertion,
    MAX_MESSAGES_PER_THREAD, MAX_STORED_THREADS, PAYLOAD_MESSAGE_THREAD_REPLY_V1,
    PAYLOAD_MESSAGE_THREAD_START_V1, PAYLOAD_PAYMENT_REQUEST_V1, PAYLOAD_POST_RECEIPT_V1,
};

use crate::models::{
    FrontendMessageThread, FrontendPendingPaymentRequest, FrontendPendingSignRequest,
    FrontendPendingWotHandshake, FrontendSyncDescriptor, FrontendThreadContext,
    FrontendThreadMessage, TransactionRecord,
};
use crate::services::common::{are_dids_equal, load_all_standard_tomls};
use crate::services::recovery_service::{load_guardian_vault, save_guardian_vault_with_cache};
use crate::state::{AppState, StoredPostState};

use super::{
    check_message_thread_context, queue_sealed_reply, resolve_counterparty_info_for_session,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SenderTrustClass {
    FullContact,
    NetworkPeer,
    UnknownStranger,
    MutedOrOffender,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PostDispatchOutcome {
    Handled,
    DiscardedAndAck,
    ParkedInCache,
    RetryLater,
    UnsupportedPayload { payload_type: String },
}

#[derive(Debug, Clone)]
pub(crate) struct MessageNoticeTarget {
    pub thread_id: String,
    pub counterparty_name: Option<String>,
    pub is_new_thread: bool,
}

/// Counters and notices accumulated while dispatching decrypted incoming Post envelopes.
#[derive(Default)]
pub(crate) struct PostDispatchStats {
    pub imported_payments: usize,
    pub last_payment_bundle_id: Option<String>,
    pub imported_receipts: usize,
    pub imported_signatures: usize,
    pub imported_resolutions: usize,
    pub new_sign_requests: usize,
    pub new_wot_handshakes: usize,
    pub new_payment_requests: usize,
    pub imported_wot_lists: usize,
    pub new_message_threads: usize,
    pub new_thread_messages: usize,
    pub updated_contact_syncs: usize,
    pub new_tolerance_payments: usize,
    pub new_non_contact_payments: usize,
    pub new_unsupported_messages: usize,
    pub pruned_boxes: usize,
    pub message_notice_targets: Vec<MessageNoticeTarget>,
    pub errors: Vec<String>,
}

impl PostDispatchStats {
    pub(crate) fn record_imported_payment(&mut self, bundle_id: &str) {
        if self.imported_payments == 0 && !bundle_id.trim().is_empty() {
            self.last_payment_bundle_id = Some(bundle_id.to_string());
        } else {
            self.last_payment_bundle_id = None;
        }
        self.imported_payments += 1;
    }
}

/// Borrowed context shared by all incoming Post payload handlers.
pub(crate) struct PostEnvelopeContext<'a> {
    pub state: &'a AppState,
    pub session: &'a crate::session::SessionToken,
    pub app: Option<&'a tauri::AppHandle>,
    pub extra_standards: Option<&'a HashMap<String, String>>,
    pub password: Option<&'a str>,
    pub my_identity: &'a UserIdentity,
    pub my_ed_sk: &'a SigningKey,
    pub own_reply_syncs: &'a [FrontendSyncDescriptor],
    pub sender_did: &'a str,
    pub envelope: &'a PostEnvelope,
    pub tag16: &'a [u8; 16],
    pub decrypted_bytes: &'a [u8],
    pub now_secs: u64,
}

fn payload_type_label(payload_type: &PayloadType) -> String {
    match payload_type {
        PayloadType::Generic(s) => s.clone(),
        other => format!("{:?}", other),
    }
}

/// Dispatches a verified and decrypted Post container payload to its domain handler
/// (defaulting to `SenderTrustClass::FullContact` for existing unit tests).
#[cfg(test)]
pub(crate) async fn dispatch_post_payload(
    ctx: &PostEnvelopeContext<'_>,
    payload_type: &PayloadType,
    post_state: &mut StoredPostState,
    baseline_post_state: &mut StoredPostState,
    stats: &mut PostDispatchStats,
) -> PostDispatchOutcome {
    let mut discard_cache = Vec::new();
    let mut discard_dirty = false;
    dispatch_post_payload_with_routing(
        ctx,
        payload_type,
        SenderTrustClass::FullContact,
        "",
        true,
        post_state,
        baseline_post_state,
        stats,
        &mut discard_cache,
        &mut discard_dirty,
    )
    .await
}

/// Dispatches an incoming Post payload enforcing §5.1 sender trust classification,
/// §5.2 payload-type matrix, and §5.3 Online-Green vs Offline-Yellow cache buffering.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn dispatch_post_payload_with_routing(
    ctx: &PostEnvelopeContext<'_>,
    payload_type: &PayloadType,
    sender_class: SenderTrustClass,
    origin_write_url: &str,
    policy_is_standard: bool,
    post_state: &mut StoredPostState,
    baseline_post_state: &mut StoredPostState,
    stats: &mut PostDispatchStats,
    pending_non_contact: &mut Vec<crate::state::StoredPendingNonContactPayment>,
    cache_dirty: &mut bool,
) -> PostDispatchOutcome {
    let as_outcome = |ok: bool| {
        if ok {
            PostDispatchOutcome::Handled
        } else {
            PostDispatchOutcome::RetryLater
        }
    };

    // §5.1 #4: Muted or known-offender senders are rejected immediately + ACKed,
    // salvaging any conflict/fraud proof if the payload is a TransactionBundle.
    if sender_class == SenderTrustClass::MutedOrOffender {
        if matches!(payload_type, PayloadType::TransactionBundle) {
            return handle_muted_or_offender_bundle(ctx, post_state, baseline_post_state, stats)
                .await;
        }
        return PostDispatchOutcome::DiscardedAndAck;
    }

    // §5.2 strict PayloadType Matrix across trust tiers.
    if sender_class != SenderTrustClass::FullContact {
        let allowed = match payload_type {
            PayloadType::TransactionBundle => true,
            PayloadType::VoucherForSigning | PayloadType::DetachedSignature => {
                sender_class == SenderTrustClass::NetworkPeer
            }
            PayloadType::Generic(ref s)
                if s == humoco_market::PAYLOAD_RESOLUTION_ENDORSEMENT_V1 =>
            {
                true
            }
            PayloadType::Generic(ref s)
                if s == PAYLOAD_MESSAGE_THREAD_START_V1 || s == PAYLOAD_MESSAGE_THREAD_REPLY_V1 =>
            {
                true
            }
            PayloadType::Generic(ref s) if s == PAYLOAD_POST_RECEIPT_V1 => {
                serde_json::from_slice::<PostDeliveryReceipt>(ctx.decrypted_bytes)
                    .ok()
                    .filter(|r| validate_post_delivery_receipt(r).is_ok())
                    .is_some_and(|r| {
                        post_state.outbox_entries.iter().any(|e| {
                            are_dids_equal(&e.recipient_did, ctx.sender_did)
                                && (e.msg_id == r.acknowledged_msg_id
                                    || e.tag16_hex == r.acknowledged_tag16_hex)
                        })
                    })
            }
            // PaymentRequest, TrustAssertion, PostboxUpdate, Guardian* only allowed from FullContact.
            PayloadType::TrustAssertion => false,
            PayloadType::Generic(ref s)
                if s == PAYLOAD_PAYMENT_REQUEST_V1
                    || s == humoco_market::PAYLOAD_POSTBOX_UPDATE_V1
                    || s == humoco_market::PAYLOAD_GUARDIAN_ASSIGN_V1
                    || s == humoco_market::PAYLOAD_GUARDIAN_ACK_V1
                    || s == humoco_market::PAYLOAD_GUARDIAN_LOCATOR_V1
                    || s == humoco_market::PAYLOAD_GUARDIAN_REVOKE_V1 =>
            {
                false
            }
            _ => true,
        };
        if !allowed {
            return PostDispatchOutcome::DiscardedAndAck;
        }
    }

    match payload_type {
        PayloadType::TransactionBundle => {
            if sender_class == SenderTrustClass::FullContact {
                handle_transaction_bundle(ctx, post_state, baseline_post_state, stats).await
            } else {
                handle_non_contact_transaction_bundle(
                    ctx,
                    sender_class,
                    origin_write_url,
                    policy_is_standard,
                    post_state,
                    baseline_post_state,
                    stats,
                    pending_non_contact,
                    cache_dirty,
                )
                .await
            }
        }
        PayloadType::VoucherForSigning => handle_voucher_for_signing(ctx, post_state, stats),
        PayloadType::DetachedSignature => as_outcome(handle_detached_signature(
            ctx,
            post_state,
            baseline_post_state,
            stats,
        )),
        PayloadType::TrustAssertion => as_outcome(handle_trust_assertion(ctx, post_state, stats)),
        PayloadType::Generic(ref s) if s == PAYLOAD_POST_RECEIPT_V1 => {
            as_outcome(handle_post_receipt(ctx, post_state, stats))
        }
        PayloadType::Generic(ref s) if s == humoco_market::PAYLOAD_POSTBOX_UPDATE_V1 => {
            super::postbox_update::handle_postbox_update(ctx, post_state, stats)
        }
        PayloadType::Generic(ref s) if s == PAYLOAD_MESSAGE_THREAD_START_V1 => {
            handle_message_thread_start(ctx, post_state, stats);
            PostDispatchOutcome::Handled
        }
        PayloadType::Generic(ref s) if s == PAYLOAD_MESSAGE_THREAD_REPLY_V1 => {
            handle_message_thread_reply(ctx, post_state, stats)
        }
        PayloadType::Generic(ref s) if s == PAYLOAD_PAYMENT_REQUEST_V1 => {
            as_outcome(handle_payment_request(ctx, post_state, stats))
        }
        PayloadType::Generic(ref s) if s == humoco_market::PAYLOAD_GUARDIAN_ASSIGN_V1 => {
            as_outcome(handle_guardian_assign(ctx, post_state, stats))
        }
        PayloadType::Generic(ref s) if s == humoco_market::PAYLOAD_GUARDIAN_ACK_V1 => {
            as_outcome(handle_guardian_ack(ctx, post_state, stats))
        }
        PayloadType::Generic(ref s) if s == humoco_market::PAYLOAD_GUARDIAN_LOCATOR_V1 => {
            as_outcome(handle_guardian_locator(ctx, post_state, stats))
        }
        PayloadType::Generic(ref s) if s == humoco_market::PAYLOAD_GUARDIAN_REVOKE_V1 => {
            as_outcome(handle_guardian_revoke(ctx, post_state, stats))
        }
        PayloadType::Generic(ref s) if s == humoco_market::PAYLOAD_RESOLUTION_ENDORSEMENT_V1 => {
            handle_resolution_endorsement(ctx, post_state, stats)
        }
        _ => PostDispatchOutcome::UnsupportedPayload {
            payload_type: payload_type_label(payload_type),
        },
    }
}

fn queue_ack_receipt(
    ctx: &PostEnvelopeContext<'_>,
    post_state: &mut StoredPostState,
    bundle_id: Option<&str>,
) {
    let target_syncs = crate::services::sync_endpoints::sanitize_untrusted_sync_descriptors(
        &ctx.envelope.reply_drops,
        humoco_market::MAX_CARD_DROPS,
    );
    super::queue_receipt_with_target(
        post_state,
        ctx.my_identity,
        ctx.my_ed_sk,
        ctx.sender_did,
        &ctx.envelope.msg_id,
        ctx.tag16,
        bundle_id,
        ctx.own_reply_syncs,
        ctx.now_secs,
        ctx.envelope.reply_open_token_b64.clone(),
        target_syncs,
    );
}

const MAX_PENDING_TOLERANCE_PAYMENTS: usize = 20;
const MAX_PENDING_TOLERANCE_TOTAL_B64_BYTES: usize = 4 * 1024 * 1024;
const MAX_PENDING_SIGN_REQUESTS: usize = 32;
const MAX_PENDING_SIGN_REQUESTS_PER_SENDER: usize = 4;
const MAX_SIGN_REQUEST_CONTAINER_BYTES: usize = 512 * 1024;
const MAX_PENDING_WOT_HANDSHAKES: usize = 50;
const MAX_PENDING_QUEUE_BYTES: usize = 4 * 1024 * 1024;

pub(crate) fn is_retryable_bundle_error(err: &human_money_core::Error) -> bool {
    matches!(
        err,
        human_money_core::Error::App(
            human_money_core::error::AppError::WalletLocked
                | human_money_core::error::AppError::SessionExpired { .. }
                | human_money_core::error::AppError::SessionNotActive { .. }
                | human_money_core::error::AppError::InsufficientAccessMode { .. }
        ) | human_money_core::Error::Storage(_)
            | human_money_core::Error::Io(_)
            | human_money_core::Error::Wallet(
                human_money_core::error::WalletError::StandardNotFound { .. }
            )
    )
}

pub(crate) enum PostBundleCommitResult {
    Committed {
        result: Box<human_money_core::wallet::types::ProcessBundleResult>,
        post_state: Box<StoredPostState>,
    },
    CoreError(human_money_core::Error),
}

/// Commits an incoming PoST transaction bundle together with its history and `market_post_state`
/// companions and stored/precommit L2 evidence on an already-locked `AppService`.
pub(super) fn tolerance_zone_for_core_error(e: &human_money_core::Error) -> Option<&'static str> {
    match e {
        human_money_core::Error::BundleInRecoveryToleranceZone => Some("soft"),
        human_money_core::Error::BundleInExtendedRecoveryToleranceZone => Some("critical"),
        human_money_core::Error::Validation(
            human_money_core::error::ValidationError::IssuanceMinimumValidityViolated { .. },
        ) => Some("delayed_validity"),
        human_money_core::Error::Validation(
            human_money_core::error::ValidationError::RedeemRequiredForExpiredIssuance { .. },
        ) => Some("delayed_creator_redeem"),
        human_money_core::Error::Validation(
            human_money_core::error::ValidationError::DelayedGuarantorClaimPastExpiry { .. },
        ) => Some("delayed_guarantor_claim"),
        _ => None,
    }
}

#[allow(clippy::too_many_arguments)]
fn park_pending_manual_review_payment(
    ctx: &PostEnvelopeContext<'_>,
    post_state: &mut StoredPostState,
    stats: &mut PostDispatchStats,
    zone: &str,
    error_message: String,
    l2_evidence: Option<crate::state::StoredPrecommitL2Evidence>,
) -> PostDispatchOutcome {
    if post_state
        .pending_tolerance_payments
        .iter()
        .any(|p| p.msg_id == ctx.envelope.msg_id && are_dids_equal(&p.sender_did, ctx.sender_did))
    {
        return PostDispatchOutcome::Handled;
    }
    use base64::Engine as _;
    let container_b64 =
        base64::engine::general_purpose::STANDARD.encode(&ctx.envelope.container_bytes);
    let current_total_b64: usize = post_state
        .pending_tolerance_payments
        .iter()
        .map(|p| p.container_b64.len())
        .sum();
    if post_state.pending_tolerance_payments.len() >= MAX_PENDING_TOLERANCE_PAYMENTS
        || current_total_b64.saturating_add(container_b64.len())
            > MAX_PENDING_TOLERANCE_TOTAL_B64_BYTES
    {
        stats.errors.push(
            "Pending tolerance payment queue limit reached; confirm or dismiss pending payments first"
                .to_string(),
        );
        return PostDispatchOutcome::RetryLater;
    }
    let (sender_name, _, _) =
        resolve_counterparty_info_for_session(ctx.state, ctx.session, ctx.sender_did, ctx.password);
    post_state
        .pending_tolerance_payments
        .push(crate::state::StoredPendingTolerancePayment {
            msg_id: ctx.envelope.msg_id.clone(),
            sender_did: ctx.sender_did.to_string(),
            sender_name,
            created_at: super::clamp_post_ts(ctx.envelope.created_at, ctx.now_secs),
            zone: zone.to_string(),
            error_message,
            tag16_hex: hex::encode(ctx.tag16),
            container_b64,
            l2_evidence,
        });
    stats.new_tolerance_payments += 1;
    log::warn!(
        "Parked incoming PoST payment for manual review (zone={}, tag={}..)",
        zone,
        &hex::encode(ctx.tag16)[..8]
    );
    PostDispatchOutcome::Handled
}

const MAX_PENDING_NON_CONTACT_PAYMENTS: usize = 12;
const MAX_PENDING_NON_CONTACT_PER_SENDER: usize = 2;
const MAX_PENDING_NON_CONTACT_BYTES: usize = 2 * 1024 * 1024;

async fn handle_muted_or_offender_bundle(
    ctx: &PostEnvelopeContext<'_>,
    post_state: &mut StoredPostState,
    baseline_post_state: &mut StoredPostState,
    stats: &mut PostDispatchStats,
) -> PostDispatchOutcome {
    // Only probe if L2 reports an active conflict so SST / conflict proof can be quarantined
    // (Law 1). Never auto-accept spendable value or emit inbox banners for muted/offender senders.
    if let Ok(crate::checkout::PrecommitL2Verification::ConflictDetected {
        lock_receipts,
        competing_entries,
    }) = crate::checkout::verify_bundle_l2_precommit(
        ctx.state,
        ctx.session,
        &ctx.envelope.container_bytes,
        ctx.password,
    )
    .await
    {
        let all_standards = load_all_standard_tomls(ctx.app, ctx.extra_standards);
        let ev = crate::state::StoredPrecommitL2Evidence {
            lock_receipts,
            competing_entries,
            is_conflict: true,
            green_checkouts: Vec::new(),
        };
        let _ = ctx.state.with_session(ctx.session, |service| {
            if let Ok(PostBundleCommitResult::Committed {
                post_state: committed_post_state,
                ..
            }) = commit_post_transaction_bundle(
                service,
                ctx.state,
                ctx.app,
                &ctx.envelope.container_bytes,
                &all_standards,
                Some(&ev),
                &[],
                &[],
                false,
                ctx.password,
                baseline_post_state,
                post_state,
                |_ps, _res| {},
            ) {
                *post_state = *committed_post_state;
                *baseline_post_state = post_state.clone();
                if let Some(app_handle) = ctx.app {
                    use tauri::Emitter;
                    let _ = app_handle.emit("humoco://conflicts-updated", ());
                }
            }
            Ok(())
        });
    }
    let _ = stats;
    PostDispatchOutcome::DiscardedAndAck
}

struct NonContactInspection {
    sender_relation: String,
    sender_name: Option<String>,
    amount_display: String,
    currency_label: String,
    standard_name: Option<String>,
    creator_name: Option<String>,
    creator_did: String,
    is_to_creator: bool,
    all_positive_wot_trust: bool,
    trust_score_pct: u8,
    can_return: bool,
    reply_syncs: Vec<FrontendSyncDescriptor>,
}

fn park_non_contact_in_cache(
    ctx: &PostEnvelopeContext<'_>,
    inspected: NonContactInspection,
    origin_write_url: &str,
    l2_status: &str,
    stats: &mut PostDispatchStats,
    pending_non_contact: &mut Vec<crate::state::StoredPendingNonContactPayment>,
    cache_dirty: &mut bool,
) -> PostDispatchOutcome {
    if pending_non_contact
        .iter()
        .any(|p| p.msg_id == ctx.envelope.msg_id && are_dids_equal(&p.sender_did, ctx.sender_did))
    {
        return PostDispatchOutcome::ParkedInCache;
    }

    let can_sender = crate::state::canonicalize_did(ctx.sender_did)
        .unwrap_or_else(|_| ctx.sender_did.trim().to_string());
    let sender_count = pending_non_contact
        .iter()
        .filter(|p| {
            crate::state::canonicalize_did(&p.sender_did)
                .unwrap_or_else(|_| p.sender_did.trim().to_string())
                == can_sender
        })
        .count();

    use base64::Engine as _;
    let total_decoded_bytes: usize = pending_non_contact
        .iter()
        .map(|p| (p.container_b64.len() * 3) / 4)
        .sum();
    let incoming_bytes = ctx.envelope.container_bytes.len();

    // Hard bounds & ZERO FIFO eviction: leave incoming on server un-acked when buffer is full.
    if pending_non_contact.len() >= MAX_PENDING_NON_CONTACT_PAYMENTS
        || sender_count >= MAX_PENDING_NON_CONTACT_PER_SENDER
        || total_decoded_bytes.saturating_add(incoming_bytes) > MAX_PENDING_NON_CONTACT_BYTES
    {
        return PostDispatchOutcome::ParkedInCache;
    }

    let container_b64 =
        base64::engine::general_purpose::STANDARD.encode(&ctx.envelope.container_bytes);
    pending_non_contact.push(crate::state::StoredPendingNonContactPayment {
        msg_id: ctx.envelope.msg_id.clone(),
        sender_did: ctx.sender_did.to_string(),
        sender_name: inspected.sender_name,
        sender_relation: inspected.sender_relation,
        created_at: super::clamp_post_ts(ctx.envelope.created_at, ctx.now_secs),
        received_at: ctx.now_secs,
        tag16_hex: hex::encode(ctx.tag16),
        source_write_url: (!origin_write_url.trim().is_empty())
            .then(|| origin_write_url.to_string()),
        container_b64,
        reply_syncs: inspected.reply_syncs,
        reply_open_token_b64: ctx.envelope.reply_open_token_b64.clone(),
        amount_display: inspected.amount_display,
        currency_label: inspected.currency_label,
        standard_name: inspected.standard_name,
        creator_name: inspected.creator_name,
        creator_did: inspected.creator_did,
        is_to_creator: inspected.is_to_creator,
        trust_score_pct: inspected.trust_score_pct,
        is_online_green_cached: l2_status == "online_green",
        l2_status: l2_status.to_string(),
        can_return: inspected.can_return,
    });
    *cache_dirty = true;
    stats.new_non_contact_payments += 1;
    log::info!(
        "Parked non-contact PoST payment (relation={}, l2_status={}, tag={}..)",
        pending_non_contact
            .last()
            .map(|p| p.sender_relation.as_str())
            .unwrap_or("unknown"),
        l2_status,
        &hex::encode(ctx.tag16)[..8]
    );
    PostDispatchOutcome::ParkedInCache
}

pub(super) fn format_non_contact_currency_label(raw_unit: &str, has_test_voucher: bool) -> String {
    if has_test_voucher
        && !raw_unit.trim().is_empty()
        && !raw_unit
            .trim_start()
            .to_ascii_uppercase()
            .starts_with("TEST")
    {
        format!("TEST-{}", raw_unit)
    } else {
        raw_unit.to_string()
    }
}

#[allow(clippy::too_many_arguments)]
async fn handle_non_contact_transaction_bundle(
    ctx: &PostEnvelopeContext<'_>,
    sender_class: SenderTrustClass,
    origin_write_url: &str,
    policy_is_standard: bool,
    post_state: &mut StoredPostState,
    baseline_post_state: &mut StoredPostState,
    stats: &mut PostDispatchStats,
    pending_non_contact: &mut Vec<crate::state::StoredPendingNonContactPayment>,
    cache_dirty: &mut bool,
) -> PostDispatchOutcome {
    if pending_non_contact
        .iter()
        .any(|p| p.msg_id == ctx.envelope.msg_id && are_dids_equal(&p.sender_did, ctx.sender_did))
    {
        return PostDispatchOutcome::ParkedInCache;
    }
    if post_state
        .pending_tolerance_payments
        .iter()
        .any(|p| p.msg_id == ctx.envelope.msg_id && are_dids_equal(&p.sender_did, ctx.sender_did))
    {
        return PostDispatchOutcome::Handled;
    }

    enum PrecheckDecision {
        Inspect(NonContactInspection),
        DiscardAndAck,
        Unsupported(String),
    }

    let reply_syncs = crate::services::sync_endpoints::sanitize_untrusted_sync_descriptors(
        &ctx.envelope.reply_drops,
        humoco_market::MAX_CARD_DROPS,
    );
    let now_rfc3339 = human_money_core::services::utils::get_current_timestamp();
    let (resolved_sender_name, _, _) =
        resolve_counterparty_info_for_session(ctx.state, ctx.session, ctx.sender_did, ctx.password);
    let has_known_return_sync = !reply_syncs.is_empty()
        || !super::lookup_counterparty_syncs(ctx.state, ctx.session, ctx.sender_did, ctx.password)
            .is_empty();

    let precheck = ctx.state.with_session(ctx.session, |service| {
        let opened = match service.with_wallet_and_identity(|_, id| {
            human_money_core::services::bundle_processor::open_and_verify_bundle(
                id,
                &ctx.envelope.container_bytes,
            )
        }) {
            Ok(Ok(b)) => b,
            Ok(Err(human_money_core::VoucherCoreError::UnsupportedFutureFormat {
                component,
                found,
                ..
            })) if is_wire_payload_future_component(&component) => {
                return Ok(PrecheckDecision::Unsupported(format!(
                    "{component}_v{found}"
                )));
            }
            Ok(Err(_)) | Err(_) => return Ok(PrecheckDecision::DiscardAndAck),
        };

        if opened.vouchers.is_empty()
            || matches!(
                service.check_reputation(&opened.sender_id),
                Ok(human_money_core::models::conflict::TrustStatus::KnownOffender(_))
            )
            || opened
                .vouchers
                .iter()
                .any(|v| v.is_expired(Some(&now_rfc3339)))
        {
            return Ok(PrecheckDecision::DiscardAndAck);
        }

        let (own_user_id, amount_display, currency_label) = service
            .with_wallet_and_identity(|w, id| {
                let mut total: f64 = 0.0;
                let mut unit = String::new();
                let mut has_test_voucher = false;
                for v in &opened.vouchers {
                    if v.non_redeemable_test_voucher {
                        has_test_voucher = true;
                    }
                    if unit.is_empty() {
                        unit = v.nominal_value.unit.clone();
                    }
                    let amt_str = w
                        .resolve_last_tx_spendable_amount(id, v)
                        .or_else(|| v.transactions.last().map(|t| t.amount.clone()))
                        .unwrap_or_else(|| v.nominal_value.amount.clone());
                    if let Ok(parsed) = amt_str.trim().parse::<f64>() {
                        total += parsed;
                    }
                }
                unit = format_non_contact_currency_label(&unit, has_test_voucher);
                let formatted = if (total.fract()).abs() < 1e-6 {
                    format!("{:.0}", total)
                } else {
                    format!("{:.2}", total)
                };
                (w.get_user_id().to_string(), formatted, unit)
            })
            .map_err(crate::models::FrontendError::from)?;

        let all_to_creator = opened
            .vouchers
            .iter()
            .all(|v| v.is_to_creator(&own_user_id));
        let standard_name = Some(opened.vouchers[0].voucher_standard.name.trim().to_string())
            .filter(|s| !s.is_empty());
        let first_creator = &opened.vouchers[0].creator_profile;
        let creator_did = first_creator.id.clone().unwrap_or_default();
        let creator_name = {
            let full = format!(
                "{} {}",
                first_creator.first_name.as_deref().unwrap_or("").trim(),
                first_creator.last_name.as_deref().unwrap_or("").trim()
            )
            .trim()
            .to_string();
            if !full.is_empty() {
                Some(full)
            } else {
                first_creator
                    .organization
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
            }
        };

        let reg = ctx
            .state
            .get_or_load_wot_register(service, ctx.password)
            .map_err(crate::models::FrontendError::from)?;

        let mut all_positive_wot_trust = true;
        let mut min_score: f64 = 1.0;
        let mut blocked_offender = false;
        for v in &opened.vouchers {
            let cid = v.creator_profile.id.as_deref().unwrap_or("");
            let c_can = crate::state::canonicalize_did(cid).unwrap_or_else(|_| cid.to_string());
            let guarantors: Vec<String> = v
                .signatures
                .iter()
                .filter(|s| s.role.eq_ignore_ascii_case("guarantor"))
                .map(|s| {
                    crate::state::canonicalize_did(&s.signer_id)
                        .unwrap_or_else(|_| s.signer_id.clone())
                })
                .collect();
            let g_refs: Vec<&str> = guarantors.iter().map(String::as_str).collect();
            match reg.evaluate_voucher(&c_can, &g_refs, false, Some(ctx.now_secs)) {
                Ok(eval) => {
                    if eval.blocked_by_offender {
                        blocked_offender = true;
                        break;
                    }
                    if eval.score <= 0.0 {
                        all_positive_wot_trust = false;
                    }
                    min_score = min_score.min(eval.score);
                }
                Err(_) => {
                    all_positive_wot_trust = false;
                    min_score = 0.0;
                }
            }
        }
        if blocked_offender {
            return Ok(PrecheckDecision::DiscardAndAck);
        }
        let trust_score_pct = if all_positive_wot_trust {
            (min_score * 100.0).round().clamp(1.0, 100.0) as u8
        } else {
            0u8
        };

        let sender_relation = if sender_class == SenderTrustClass::NetworkPeer {
            "network_peer".to_string()
        } else {
            "unknown_stranger".to_string()
        };
        let can_return = !all_to_creator && all_positive_wot_trust && has_known_return_sync;

        Ok(PrecheckDecision::Inspect(NonContactInspection {
            sender_relation,
            sender_name: resolved_sender_name.clone(),
            amount_display,
            currency_label,
            standard_name,
            creator_name,
            creator_did,
            is_to_creator: all_to_creator,
            all_positive_wot_trust,
            trust_score_pct,
            can_return,
            reply_syncs: reply_syncs.clone(),
        }))
    });

    let inspected = match precheck {
        Ok(Some(PrecheckDecision::Inspect(i))) => i,
        Ok(Some(PrecheckDecision::DiscardAndAck)) => return PostDispatchOutcome::DiscardedAndAck,
        Ok(Some(PrecheckDecision::Unsupported(pt))) => {
            return PostDispatchOutcome::UnsupportedPayload { payload_type: pt }
        }
        Ok(None) | Err(_) => return PostDispatchOutcome::RetryLater,
    };

    let can_sender = crate::state::canonicalize_did(ctx.sender_did)
        .unwrap_or_else(|_| ctx.sender_did.trim().to_string());
    let cutoff = ctx
        .now_secs
        .saturating_sub(super::NON_CONTACT_ANTI_DUST_WINDOW_SECS);
    let recent_accepts = post_state
        .non_contact_auto_accept_log
        .get(&can_sender)
        .map(|vec| vec.iter().filter(|ts| **ts > cutoff).count())
        .unwrap_or(0);
    let within_anti_dust_budget = recent_accepts < super::NON_CONTACT_ANTI_DUST_LIMIT;

    let eligible_for_auto_accept = inspected.is_to_creator
        || (sender_class == SenderTrustClass::NetworkPeer
            && policy_is_standard
            && inspected.all_positive_wot_trust
            && within_anti_dust_budget);

    // Zero live L2 network calls for parked non-contact spam/unknown/strict/dust bursts.
    if !eligible_for_auto_accept {
        return park_non_contact_in_cache(
            ctx,
            inspected,
            origin_write_url,
            "unverified",
            stats,
            pending_non_contact,
            cache_dirty,
        );
    }

    // Eligible: run live L2 pre-commit verification. Offline-Yellow MUST NOT auto-accept!
    let all_standards = load_all_standard_tomls(ctx.app, ctx.extra_standards);
    let verification = match crate::checkout::verify_bundle_l2_precommit(
        ctx.state,
        ctx.session,
        &ctx.envelope.container_bytes,
        ctx.password,
    )
    .await
    {
        Ok(v) => v,
        Err(err) if err.code == "error.validation.voucherExpired" => {
            return PostDispatchOutcome::DiscardedAndAck;
        }
        Err(_) => return PostDispatchOutcome::RetryLater,
    };

    let (l2_evidence_owned, resolved_green_checkouts) = match verification {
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
        ),
        crate::checkout::PrecommitL2Verification::OfflineOnly
        | crate::checkout::PrecommitL2Verification::PastRetentionNeedsManualReview { .. } => {
            // MANDATORY Offline-Yellow safety barrier: non-contacts NEVER bypass L2 online check!
            return park_non_contact_in_cache(
                ctx,
                inspected,
                origin_write_url,
                "offline_yellow",
                stats,
                pending_non_contact,
                cache_dirty,
            );
        }
        crate::checkout::PrecommitL2Verification::ConflictDetected {
            lock_receipts,
            competing_entries,
        } => {
            let ev = crate::state::StoredPrecommitL2Evidence {
                lock_receipts,
                competing_entries,
                is_conflict: true,
                green_checkouts: Vec::new(),
            };
            let _ = ctx.state.with_session(ctx.session, |service| {
                if let Ok(PostBundleCommitResult::Committed {
                    post_state: committed_ps,
                    ..
                }) = commit_post_transaction_bundle(
                    service,
                    ctx.state,
                    ctx.app,
                    &ctx.envelope.container_bytes,
                    &all_standards,
                    Some(&ev),
                    &[],
                    &[],
                    false,
                    ctx.password,
                    baseline_post_state,
                    post_state,
                    |_ps, _res| {},
                ) {
                    *post_state = *committed_ps;
                    *baseline_post_state = post_state.clone();
                }
                Ok(())
            });
            return PostDispatchOutcome::DiscardedAndAck;
        }
        crate::checkout::PrecommitL2Verification::RetryLater { .. } => {
            return PostDispatchOutcome::RetryLater;
        }
    };

    enum AutoCommitOutcome {
        Committed(Box<StoredPostState>, String),
        CoreError(human_money_core::Error),
    }

    let is_to_creator = inspected.is_to_creator;
    let commit_res =
        ctx.state
            .with_session(ctx.session, |service| match commit_post_transaction_bundle(
                service,
                ctx.state,
                ctx.app,
                &ctx.envelope.container_bytes,
                &all_standards,
                l2_evidence_owned.as_ref(),
                &resolved_green_checkouts,
                &[],
                false,
                ctx.password,
                baseline_post_state,
                post_state,
                |ps, result| {
                    ps.processed_msg_ids.insert(
                        super::scoped_processed_msg_key(ctx.sender_did, &ctx.envelope.msg_id),
                        ctx.now_secs,
                    );
                    if !is_to_creator {
                        let log_vec = ps
                            .non_contact_auto_accept_log
                            .entry(can_sender.clone())
                            .or_default();
                        log_vec.retain(|ts| *ts > cutoff);
                        log_vec.push(ctx.now_secs);
                    }
                    queue_ack_receipt(ctx, ps, Some(&result.header.bundle_id));
                },
            )? {
                PostBundleCommitResult::Committed {
                    result,
                    post_state: committed_post_state,
                } => {
                    let bundle_id = result.header.bundle_id.clone();
                    crate::services::transfer_service::apply_receive_companion_side_effects(
                        service,
                        ctx.state,
                        &result,
                        ctx.password,
                    );
                    Ok(AutoCommitOutcome::Committed(committed_post_state, bundle_id))
                }
                PostBundleCommitResult::CoreError(e) => Ok(AutoCommitOutcome::CoreError(e)),
            });

    match commit_res {
        Ok(Some(AutoCommitOutcome::Committed(committed_post_state, bundle_id))) => {
            *post_state = *committed_post_state;
            *baseline_post_state = post_state.clone();
            stats.record_imported_payment(&bundle_id);
            PostDispatchOutcome::Handled
        }
        Ok(Some(AutoCommitOutcome::CoreError(e))) => {
            if let Some(zone) = tolerance_zone_for_core_error(&e) {
                return park_pending_manual_review_payment(
                    ctx,
                    post_state,
                    stats,
                    zone,
                    e.to_string(),
                    l2_evidence_owned,
                );
            }
            if is_standard_mismatch_error(&e) {
                log::warn!(
                    "Incoming non-contact/to-creator PoST payment rejected due to standard mismatch (tag={}..): {}",
                    &hex::encode(ctx.tag16)[..8],
                    e
                );
                return PostDispatchOutcome::UnsupportedPayload {
                    payload_type: "payment_standard_mismatch".to_string(),
                };
            }
            if matches!(e, human_money_core::Error::BundleAlreadyProcessed { .. }) {
                queue_ack_receipt(ctx, post_state, None);
                PostDispatchOutcome::Handled
            } else if is_retryable_bundle_error(&e) {
                PostDispatchOutcome::RetryLater
            } else {
                PostDispatchOutcome::DiscardedAndAck
            }
        }
        Ok(None) | Err(_) => PostDispatchOutcome::RetryLater,
    }
}

fn is_standard_mismatch_error(e: &human_money_core::Error) -> bool {
    matches!(
        e,
        human_money_core::Error::Standard(_)
            | human_money_core::Error::Validation(
                human_money_core::error::ValidationError::StandardUuidMismatch { .. }
            )
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn commit_post_transaction_bundle(
    service: &mut human_money_core::app_service::AppService,
    state: &AppState,
    app: Option<&tauri::AppHandle>,
    container_bytes: &[u8],
    all_standards: &HashMap<String, String>,
    l2_evidence: Option<&crate::state::StoredPrecommitL2Evidence>,
    resolved_green_checkouts: &[crate::checkout::ResolvedGreenCheckout],
    outgoing_slot_states: &[(String, human_money_core::ObservedSlotState<'_>)],
    force_accept_tolerance_bundle: bool,
    password: Option<&str>,
    baseline_post_state: &StoredPostState,
    working_post_state: &StoredPostState,
    update_post_state: impl FnOnce(
        &mut StoredPostState,
        &human_money_core::wallet::types::ProcessBundleResult,
    ),
) -> Result<PostBundleCommitResult, crate::models::FrontendError> {
    let archive = app.and_then(|a| crate::services::common::open_wallet_archive(a, service));
    let baseline_history = state
        .load_history_from_disk(service, password)
        .map_err(crate::models::FrontendError::from)?;
    let mut candidate_post_state = working_post_state.clone();
    super::merge_post_state_with_service(
        service,
        baseline_post_state,
        &mut candidate_post_state,
        password,
    )?;
    let borrowed_green: Vec<human_money_core::ReceiveGreenCheckout<'_>> = resolved_green_checkouts
        .iter()
        .map(|g| g.as_borrowed())
        .collect();
    let core_l2_evidence =
        (l2_evidence.is_some() || !outgoing_slot_states.is_empty() || !borrowed_green.is_empty())
            .then(|| human_money_core::ReceiveL2Evidence {
                lock_receipts: l2_evidence
                    .map(|ev| ev.lock_receipts.as_slice())
                    .unwrap_or(&[]),
                competing_entries: l2_evidence
                    .map(|ev| ev.competing_entries.as_slice())
                    .unwrap_or(&[]),
                outgoing_slot_states,
                green_checkouts: &borrowed_green,
            });
    let next_history_cell = std::cell::RefCell::new(None::<Vec<TransactionRecord>>);
    let post_state_cell = std::cell::RefCell::new(Some(candidate_post_state));
    let update_cell = std::cell::RefCell::new(Some(update_post_state));
    let committed_post_cell = std::cell::RefCell::new(None::<StoredPostState>);
    match service.receive_bundle_with_companions(
        container_bytes,
        all_standards,
        archive.as_ref(),
        password,
        force_accept_tolerance_bundle,
        core_l2_evidence.as_ref(),
        |result, _wallet| {
            let notes = result
                .header
                .notes
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let record = TransactionRecord {
                id: uuid::Uuid::new_v4().to_string(),
                direction: "received".to_string(),
                recipient_id: result.header.recipient_id.clone(),
                sender_id: result.header.sender_id.clone(),
                timestamp: Utc::now().to_rfc3339(),
                summable_amounts: result.transfer_summary.summable_amounts.clone(),
                countable_items: result.transfer_summary.countable_items.clone(),
                involved_vouchers: result.involved_vouchers.clone(),
                involved_sources_details: Some(
                    result
                        .involved_vouchers_details
                        .iter()
                        .cloned()
                        .map(Into::into)
                        .collect(),
                ),
                bundle_data: Vec::new(),
                bundle_id: result.header.bundle_id.clone(),
                notes,
                sender_profile_name: result.header.sender_profile_name.clone(),
                acknowledged_at: None,
                manual_received_confirmed_at: None,
            };
            let (mut blobs, next_hist) =
                crate::state::prepare_receive_history_companion(&baseline_history, record)
                    .map_err(|e| {
                        human_money_core::Error::Storage(
                            human_money_core::StorageError::InvalidFormat(e.message),
                        )
                    })?;
            let mut next_post = post_state_cell.borrow_mut().take().ok_or_else(|| {
                human_money_core::Error::Storage(human_money_core::StorageError::InvalidFormat(
                    "Missing post_state companion buffer".to_string(),
                ))
            })?;
            if let Some(update_fn) = update_cell.borrow_mut().take() {
                update_fn(&mut next_post, result);
            }
            let post_bytes = serde_json::to_vec(&next_post).map_err(|e| {
                human_money_core::Error::Storage(human_money_core::StorageError::InvalidFormat(
                    format!(
                        "Failed to serialize {}: {}",
                        crate::state::STORE_POST_STATE.key,
                        e
                    ),
                ))
            })?;
            blobs.push((crate::state::STORE_POST_STATE.key.to_string(), post_bytes));
            *next_history_cell.borrow_mut() = Some(next_hist);
            *committed_post_cell.borrow_mut() = Some(next_post);
            Ok(blobs)
        },
    ) {
        Ok(result) => {
            if let Some(next_hist) = next_history_cell.into_inner() {
                state.write_cache_slot_for_service(service, |c| &mut c.history, Some(next_hist));
            }
            let post_state = committed_post_cell.into_inner().ok_or_else(|| {
                crate::models::FrontendError::from(
                    "Missing committed post_state after receive_bundle_with_companions".to_string(),
                )
            })?;
            state.write_cache_slot_for_service(
                service,
                |c| &mut c.post_state,
                Some(post_state.clone()),
            );
            Ok(PostBundleCommitResult::Committed {
                result: Box::new(result),
                post_state: Box::new(post_state),
            })
        }
        Err(e) => Ok(PostBundleCommitResult::CoreError(e)),
    }
}

fn is_wire_payload_future_component(component: &str) -> bool {
    matches!(
        component,
        "transaction_bundle" | "voucher" | "secure_container"
    )
}

fn unsupported_future_payload(component: &str, found: &str) -> PostDispatchOutcome {
    PostDispatchOutcome::UnsupportedPayload {
        payload_type: format!("{component}_v{found}"),
    }
}

async fn handle_transaction_bundle(
    ctx: &PostEnvelopeContext<'_>,
    post_state: &mut StoredPostState,
    baseline_post_state: &mut StoredPostState,
    stats: &mut PostDispatchStats,
) -> PostDispatchOutcome {
    let all_standards = load_all_standard_tomls(ctx.app, ctx.extra_standards);
    let verification = match crate::checkout::verify_bundle_l2_precommit(
        ctx.state,
        ctx.session,
        &ctx.envelope.container_bytes,
        ctx.password,
    )
    .await
    {
        Ok(crate::checkout::PrecommitL2Verification::RetryLater { reason }) => {
            log::warn!(
                "Pre-commit L2 verification deferred (tag={}..): {}",
                &hex::encode(ctx.tag16)[..8],
                reason
            );
            stats.errors.push(reason);
            return PostDispatchOutcome::RetryLater;
        }
        Ok(v) => v,
        Err(err) if err.code == "error.validation.voucherExpired" => {
            log::warn!(
                "Pre-commit L2 verification rejected expired bundle (tag={}..): {}",
                &hex::encode(ctx.tag16)[..8],
                err.message
            );
            stats.errors.push(format!(
                "Pre-commit L2 verification rejected expired bundle: {}",
                err.message
            ));
            return PostDispatchOutcome::Handled;
        }
        Err(err)
            if err.code == "error.storage.unsupportedFutureFormat"
                && err
                    .details
                    .get("component")
                    .map(String::as_str)
                    .is_some_and(is_wire_payload_future_component) =>
        {
            let component = err.details["component"].as_str();
            let found = err.details.get("found").map(String::as_str).unwrap_or("?");
            return unsupported_future_payload(component, found);
        }
        Err(err) => {
            log::warn!(
                "Pre-commit L2 verification failed (tag={}..): {}",
                &hex::encode(ctx.tag16)[..8],
                err.message
            );
            stats.errors.push(format!(
                "Pre-commit L2 verification failed: {}",
                err.message
            ));
            return PostDispatchOutcome::RetryLater;
        }
    };

    let (l2_evidence_owned, resolved_green_checkouts) = match verification {
        crate::checkout::PrecommitL2Verification::OfflineOnly => (None, Vec::new()),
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
        ),
        crate::checkout::PrecommitL2Verification::PastRetentionNeedsManualReview {
            lock_receipts,
            reason,
        } => {
            let ev =
                (!lock_receipts.is_empty()).then_some(crate::state::StoredPrecommitL2Evidence {
                    lock_receipts,
                    competing_entries: Vec::new(),
                    is_conflict: false,
                    green_checkouts: Vec::new(),
                });
            return park_pending_manual_review_payment(
                ctx,
                post_state,
                stats,
                "past_l2_retention",
                reason,
                ev,
            );
        }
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
        ),
        crate::checkout::PrecommitL2Verification::RetryLater { .. } => unreachable!(),
    };
    let is_conflict = l2_evidence_owned.as_ref().is_some_and(|e| e.is_conflict);

    enum HandleCommitOutcome {
        Committed(Box<StoredPostState>, String),
        CoreError(human_money_core::Error),
    }

    let commit_res =
        ctx.state
            .with_session(ctx.session, |service| match commit_post_transaction_bundle(
                service,
                ctx.state,
                ctx.app,
                &ctx.envelope.container_bytes,
                &all_standards,
                l2_evidence_owned.as_ref(),
                &resolved_green_checkouts,
                &[],
                false,
                ctx.password,
                baseline_post_state,
                post_state,
                |ps, result| {
                    ps.processed_msg_ids.insert(
                        super::scoped_processed_msg_key(ctx.sender_did, &ctx.envelope.msg_id),
                        ctx.now_secs,
                    );
                    queue_ack_receipt(ctx, ps, Some(&result.header.bundle_id));
                },
            )? {
                PostBundleCommitResult::Committed {
                    result,
                    post_state: committed_post_state,
                } => {
                    let bundle_id = result.header.bundle_id.clone();
                    crate::services::transfer_service::apply_receive_companion_side_effects(
                        service,
                        ctx.state,
                        &result,
                        ctx.password,
                    );
                    Ok(HandleCommitOutcome::Committed(committed_post_state, bundle_id))
                }
                PostBundleCommitResult::CoreError(e) => Ok(HandleCommitOutcome::CoreError(e)),
            });

    let outcome = match commit_res {
        Ok(Some(res)) => res,
        Ok(None) => {
            stats
                .errors
                .push("Receive payment bundle deferred: active wallet session changed".to_string());
            return PostDispatchOutcome::RetryLater;
        }
        Err(err) => {
            stats
                .errors
                .push(format!("Receive payment bundle failed: {}", err.message));
            return PostDispatchOutcome::RetryLater;
        }
    };

    match outcome {
        HandleCommitOutcome::Committed(committed_post_state, bundle_id) => {
            *post_state = *committed_post_state;
            *baseline_post_state = post_state.clone();
            stats.record_imported_payment(&bundle_id);
            if is_conflict {
                if let Some(app_handle) = ctx.app {
                    use tauri::Emitter;
                    let _ = app_handle.emit("humoco://conflicts-updated", ());
                }
            }
            PostDispatchOutcome::Handled
        }
        HandleCommitOutcome::CoreError(e) => {
            if let Some(zone) = tolerance_zone_for_core_error(&e) {
                return park_pending_manual_review_payment(
                    ctx,
                    post_state,
                    stats,
                    zone,
                    e.to_string(),
                    l2_evidence_owned,
                );
            }
            if matches!(
                e,
                human_money_core::Error::BundlePredatesCurrentEpoch
                    | human_money_core::Error::BundleAlreadySpentOnL2 { .. }
            ) {
                log::warn!(
                    "Incoming PoST payment rejected (tag={}.., stale or already spent): {}",
                    &hex::encode(ctx.tag16)[..8],
                    e
                );
                stats.errors.push(format!(
                    "Receive payment bundle rejected (stale or already spent): {}",
                    e
                ));
                return PostDispatchOutcome::Handled;
            }
            if is_standard_mismatch_error(&e) {
                log::warn!(
                    "Incoming PoST payment rejected due to standard mismatch (tag={}..): {}",
                    &hex::encode(ctx.tag16)[..8],
                    e
                );
                return PostDispatchOutcome::UnsupportedPayload {
                    payload_type: "payment_standard_mismatch".to_string(),
                };
            }
            let is_duplicate = matches!(e, human_money_core::Error::BundleAlreadyProcessed { .. });
            if is_duplicate {
                queue_ack_receipt(ctx, post_state, None);
                PostDispatchOutcome::Handled
            } else {
                let retryable = is_retryable_bundle_error(&e);
                log::warn!(
                    "Incoming PoST payment failed (tag={}.., retryable={}): {}",
                    &hex::encode(ctx.tag16)[..8],
                    retryable,
                    e
                );
                stats
                    .errors
                    .push(format!("Receive payment bundle failed: {}", e));
                if retryable {
                    PostDispatchOutcome::RetryLater
                } else {
                    PostDispatchOutcome::Handled
                }
            }
        }
    }
}

fn handle_voucher_for_signing(
    ctx: &PostEnvelopeContext<'_>,
    post_state: &mut StoredPostState,
    stats: &mut PostDispatchStats,
) -> PostDispatchOutcome {
    if post_state
        .pending_sign_requests
        .iter()
        .any(|r| r.msg_id == ctx.envelope.msg_id && are_dids_equal(&r.sender_did, ctx.sender_did))
    {
        return PostDispatchOutcome::Handled;
    }
    if ctx.envelope.container_bytes.len() > MAX_SIGN_REQUEST_CONTAINER_BYTES {
        stats.errors.push(format!(
            "Dropped oversized voucher signing request from {} ({} bytes)",
            ctx.sender_did,
            ctx.envelope.container_bytes.len()
        ));
        return PostDispatchOutcome::Handled;
    }
    enum SignRequestCheck {
        Valid(bool, Option<String>),
        UnsupportedFuture(PostDispatchOutcome),
    }
    let check = match ctx.state.with_session(ctx.session, |service| {
        match service.open_voucher_signing_request(&ctx.envelope.container_bytes, ctx.password) {
            Ok(bundle) => {
                let mut valid = bundle
                    .voucher
                    .creator_profile
                    .id
                    .as_deref()
                    .is_some_and(|cid| are_dids_equal(cid, ctx.sender_did));
                if valid {
                    let all_standards = load_all_standard_tomls(ctx.app, ctx.extra_standards);
                    if let Some(std_toml) =
                        all_standards.get(&bundle.voucher.voucher_standard.uuid)
                    {
                        if let Ok((std_def, _)) =
                            human_money_core::models::voucher_standard_definition::VoucherStandardDefinition::from_toml(std_toml)
                        {
                            if let Err(err) = human_money_core::services::voucher_validation::validate_voucher_draft_against_standard(&bundle.voucher, &std_def) {
                                log::warn!(
                                    "Rejected invalid voucher draft signing request from {}: {}",
                                    ctx.sender_did,
                                    err
                                );
                                valid = false;
                            }
                        }
                    }
                }
                let voucher_id = if valid && !bundle.voucher.voucher_id.trim().is_empty() {
                    Some(bundle.voucher.voucher_id.clone())
                } else {
                    None
                };
                Ok(SignRequestCheck::Valid(valid, voucher_id))
            }
            Err(human_money_core::Error::UnsupportedFutureFormat {
                component, found, ..
            }) if is_wire_payload_future_component(&component) => {
                Ok(SignRequestCheck::UnsupportedFuture(
                    unsupported_future_payload(&component, &found.to_string()),
                ))
            }
            Err(e) => {
                log::warn!(
                    "Rejected malformed/unreadable voucher signing request from {}: {}",
                    ctx.sender_did,
                    e
                );
                Ok(SignRequestCheck::Valid(false, None))
            }
        }
    }) {
        Ok(Some(res)) => res,
        Ok(None) | Err(_) => return PostDispatchOutcome::RetryLater,
    };
    let (validated, voucher_id) = match check {
        SignRequestCheck::UnsupportedFuture(outcome) => return outcome,
        SignRequestCheck::Valid(v, vid) => (v, vid),
    };
    if !validated {
        stats.errors.push(format!(
            "Dropped invalid or spoofed voucher signing request from {}",
            ctx.sender_did
        ));
        return PostDispatchOutcome::Handled;
    }
    // Compute queue limits excluding any replaceable entry from the same sender for the same
    // voucher_id BEFORE calling retain(), so a rejected replacement never destroys the valid one.
    let is_replaceable = |r: &FrontendPendingSignRequest| -> bool {
        voucher_id.as_deref().is_some_and(|vid| {
            are_dids_equal(&r.sender_did, ctx.sender_did) && r.voucher_id.as_deref() == Some(vid)
        })
    };
    let sender_pending_count = post_state
        .pending_sign_requests
        .iter()
        .filter(|r| !is_replaceable(r) && are_dids_equal(&r.sender_did, ctx.sender_did))
        .count();
    let retained_total_count = post_state
        .pending_sign_requests
        .iter()
        .filter(|r| !is_replaceable(r))
        .count();
    let retained_bytes: usize = post_state
        .pending_sign_requests
        .iter()
        .filter(|r| !is_replaceable(r))
        .map(|r| r.container_bytes.len())
        .sum();
    if sender_pending_count >= MAX_PENDING_SIGN_REQUESTS_PER_SENDER
        || retained_total_count >= MAX_PENDING_SIGN_REQUESTS
        || retained_bytes.saturating_add(ctx.envelope.container_bytes.len())
            > MAX_PENDING_QUEUE_BYTES
    {
        stats.errors.push(
            "Pending sign request queue limit reached; answer or dismiss requests first"
                .to_string(),
        );
        return PostDispatchOutcome::RetryLater;
    }
    if voucher_id.is_some() {
        post_state.pending_sign_requests.retain(|r| !is_replaceable(r));
    }
    let (sender_name, _, _) =
        resolve_counterparty_info_for_session(ctx.state, ctx.session, ctx.sender_did, ctx.password);
    post_state
        .pending_sign_requests
        .push(FrontendPendingSignRequest {
            msg_id: ctx.envelope.msg_id.clone(),
            sender_did: ctx.sender_did.to_string(),
            sender_name,
            created_at: super::clamp_post_ts(ctx.envelope.created_at, ctx.now_secs),
            reply_syncs: crate::services::sync_endpoints::sanitize_untrusted_sync_descriptors(
                &ctx.envelope.reply_drops,
                humoco_market::MAX_CARD_DROPS,
            ),
            container_bytes: ctx.envelope.container_bytes.clone(),
            voucher_id,
        });
    stats.new_sign_requests += 1;
    PostDispatchOutcome::Handled
}

fn is_retryable_post_attach_error(err: &human_money_core::app_service::AppFacadeError) -> bool {
    matches!(
        err,
        human_money_core::app_service::AppFacadeError::WalletLocked
            | human_money_core::app_service::AppFacadeError::SessionExpired(_)
            | human_money_core::app_service::AppFacadeError::SessionNotActive(_)
            | human_money_core::app_service::AppFacadeError::Storage(_)
            | human_money_core::app_service::AppFacadeError::Io(_)
            | human_money_core::app_service::AppFacadeError::VoucherNotFound(_)
            | human_money_core::app_service::AppFacadeError::Wallet(
                human_money_core::error::WalletError::StandardNotFound { .. }
            )
            | human_money_core::app_service::AppFacadeError::App(
                human_money_core::error::AppError::InsufficientAccessMode { .. }
            )
    )
}

fn handle_detached_signature(
    ctx: &PostEnvelopeContext<'_>,
    post_state: &mut StoredPostState,
    baseline_post_state: &mut StoredPostState,
    stats: &mut PostDispatchStats,
) -> bool {
    let all_standards = load_all_standard_tomls(ctx.app, ctx.extra_standards);
    let mut attached = false;
    let mut duplicate_already_attached = false;
    let mut dropped_deleted_draft = false;
    let mut retryable_error: Option<String> = None;
    let baseline_snapshot = baseline_post_state.clone();
    let working_snapshot = post_state.clone();
    let committed_post_cell = std::cell::RefCell::new(None::<StoredPostState>);

    let lock_res = ctx.state.with_session(ctx.session, |service| {
        if !service.is_wallet_unlocked() {
            return Ok(Some(
                "Detached signature attachment deferred: wallet session is locked".to_string(),
            ));
        }
        let mut candidate_ps = working_snapshot.clone();
        super::merge_post_state_with_service(
            service,
            &baseline_snapshot,
            &mut candidate_ps,
            ctx.password,
        )?;
        queue_ack_receipt(ctx, &mut candidate_ps, None);
        candidate_ps.processed_msg_ids.insert(
            super::scoped_processed_msg_key(ctx.sender_did, &ctx.envelope.msg_id),
            ctx.now_secs,
        );

        let companion_ps = std::cell::RefCell::new(Some(candidate_ps));
        match service.process_and_attach_signature_with_policy_and_companions(
            &ctx.envelope.container_bytes,
            &all_standards,
            None,
            ctx.password,
            human_money_core::wallet::SignatureAttachPolicy::BackgroundInboxOnlyIncomplete,
            |_updated_id, _wallet| {
                let next_ps = companion_ps.borrow_mut().take().ok_or_else(|| {
                    human_money_core::Error::Storage(human_money_core::StorageError::InvalidFormat(
                        "Missing post_state companion buffer".to_string(),
                    ))
                })?;
                let bytes = serde_json::to_vec(&next_ps).map_err(|e| {
                    human_money_core::Error::Storage(human_money_core::StorageError::InvalidFormat(
                        format!(
                            "Failed to serialize {}: {}",
                            crate::state::STORE_POST_STATE.key,
                            e
                        ),
                    ))
                })?;
                *committed_post_cell.borrow_mut() = Some(next_ps);
                Ok(vec![(
                    crate::state::STORE_POST_STATE.key.to_string(),
                    bytes,
                )])
            },
        ) {
            Ok(_) => {
                attached = true;
                retryable_error = None;
                let _ = ctx.state.refresh_events_cache(service, ctx.password);
                if let Some(saved_ps) = committed_post_cell.borrow().as_ref() {
                    ctx.state.write_cache_slot_for_service(
                        service,
                        |c| &mut c.post_state,
                        Some(saved_ps.clone()),
                    );
                }
            }
            Err(e) => {
                let is_already_attached = matches!(
                    &e,
                    human_money_core::app_service::AppFacadeError::MismatchedSignatureData(msg)
                        if msg.to_ascii_lowercase().contains("already attached")
                );
                let deleted_draft_vid = match &e {
                    human_money_core::app_service::AppFacadeError::VoucherNotFound(msg) => msg
                        .strip_prefix("No voucher found matching signature's voucher_id: ")
                        .map(str::trim)
                        .filter(|s| !s.is_empty()),
                    _ => None,
                };
                if is_already_attached {
                    duplicate_already_attached = true;
                } else if deleted_draft_vid.is_some_and(|vid| {
                    super::is_deleted_draft_voucher_id(service, vid, ctx.password)
                }) {
                    dropped_deleted_draft = true;
                } else if is_retryable_post_attach_error(&e) {
                    retryable_error = Some(e.to_string());
                }
            }
        }
        Ok(None)
    });
    match lock_res {
        Ok(Some(Some(deferred_msg))) => {
            stats.errors.push(deferred_msg);
            return false;
        }
        Ok(None) => {
            stats
                .errors
                .push("Detached signature attachment deferred: wallet session changed".to_string());
            return false;
        }
        Err(e) => {
            stats.errors.push(format!(
                "Detached signature attachment deferred: {}",
                e.message
            ));
            return false;
        }
        Ok(Some(None)) => {}
    }
    if attached {
        if let Some(saved_ps) = committed_post_cell.into_inner() {
            *post_state = saved_ps;
            *baseline_post_state = post_state.clone();
        }
        stats.imported_signatures += 1;
        return true;
    }
    if duplicate_already_attached {
        queue_ack_receipt(ctx, post_state, None);
        return true;
    }
    if dropped_deleted_draft {
        // Late detached signature for a draft the user explicitly deleted: ACK and drop cleanly
        // so the sender's reply does not stall the inbox poll ETag forever.
        return true;
    }
    if let Some(err) = retryable_error {
        stats
            .errors
            .push(format!("Detached signature attachment deferred: {}", err));
        return false;
    }
    true
}

fn handle_trust_assertion(
    ctx: &PostEnvelopeContext<'_>,
    post_state: &mut StoredPostState,
    stats: &mut PostDispatchStats,
) -> bool {
    let assertion = match serde_json::from_slice::<WotHandshakeAssertion>(ctx.decrypted_bytes) {
        Ok(a) => a,
        Err(e) => {
            stats
                .errors
                .push(format!("Failed to parse WotHandshakeAssertion: {}", e));
            return true;
        }
    };
    if let Err(e) = validate_wot_handshake_assertion(&assertion) {
        stats
            .errors
            .push(format!("Invalid WoT handshake assertion: {}", e));
        return true;
    }
    if !are_dids_equal(&assertion.sender_did, ctx.sender_did) {
        stats.errors.push(format!(
            "Rejected WoT handshake assertion with spoofed sender DID: {} != {}",
            assertion.sender_did, ctx.sender_did
        ));
        return true;
    }

    let is_known_trusted_contact = match ctx.state.with_session(ctx.session, |service| {
        ctx.state
            .load_contacts(service, ctx.password)
            .map(|list| {
                list.iter().any(|c| {
                    are_dids_equal(&c.did, ctx.sender_did) && c.trust_level.unwrap_or(0) >= 1
                })
            })
            .map_err(crate::models::FrontendError::from)
    }) {
        Ok(Some(trusted)) => trusted,
        Ok(None) => {
            stats
                .errors
                .push("WoT assertion deferred: active wallet session changed".to_string());
            return false;
        }
        Err(e) => {
            stats.errors.push(format!(
                "WoT assertion deferred (failed to load contacts): {}",
                e.message
            ));
            return false;
        }
    };

    if is_known_trusted_contact {
        // Silent auto-accept for established contacts (Zero-Click).
        match serde_json::from_str::<humoco_wot::WotSyncPackage>(&assertion.wot_sync_json) {
            Ok(pkg) => {
                match ctx.state.with_session(ctx.session, |service| {
                    let mut reg = ctx
                        .state
                        .get_or_load_wot_register(service, ctx.password)
                        .map_err(crate::models::FrontendError::from)?;
                    let can_sender_did = crate::state::canonicalize_did(ctx.sender_did)
                        .unwrap_or_else(|_| ctx.sender_did.to_string());
                    if let Err(e) =
                        reg.import_sync_package(&pkg, Some(&can_sender_did), ctx.now_secs)
                    {
                        return Ok(Some(format!(
                            "Rejected incoming WoT sync package from {}: {}",
                            ctx.sender_did, e
                        )));
                    }
                    ctx.state
                        .ensure_wot_list_signed(service, &mut reg)
                        .map_err(crate::models::FrontendError::from)?;
                    ctx.state
                        .save_wot_register(service, &reg, ctx.password)
                        .map_err(crate::models::FrontendError::from)?;
                    if !pkg.server_equivocations.is_empty() {
                        crate::l2_lifecycle::merge_pkg_server_equivocations_for_service(
                            ctx.state,
                            service,
                            &pkg.server_equivocations,
                            ctx.now_secs,
                            ctx.password,
                        )?;
                    }
                    if !pkg.hmnn_server_equivocations.is_empty() {
                        crate::l2_lifecycle::merge_pkg_hmnn_equivocations_for_service(
                            ctx.state,
                            service,
                            &pkg.hmnn_server_equivocations,
                            ctx.now_secs,
                            ctx.password,
                        )?;
                    }
                    Ok(None)
                }) {
                    Ok(Some(None)) => {
                        stats.imported_wot_lists += 1;
                    }
                    Ok(Some(Some(pkg_err))) => {
                        stats.errors.push(pkg_err);
                    }
                    Ok(None) => {
                        stats.errors.push(
                            "WoT assertion deferred: active wallet session changed".to_string(),
                        );
                        return false;
                    }
                    Err(e) => {
                        stats.errors.push(format!(
                            "WoT assertion deferred (WoT register error): {}",
                            e.message
                        ));
                        return false;
                    }
                }
            }
            Err(e) => {
                stats
                    .errors
                    .push(format!("Invalid incoming WoT sync package JSON: {}", e));
            }
        }

        // If counterparty requested a mutual sync package, automatically queue a return package.
        if assertion.reply_requested {
            let can_recipient = crate::state::canonicalize_did(ctx.sender_did)
                .unwrap_or_else(|_| ctx.sender_did.to_string());
            match ctx.state.with_session(ctx.session, |service| {
                let mut reg = ctx
                    .state
                    .get_or_load_wot_register(service, ctx.password)
                    .map_err(crate::models::FrontendError::from)?;
                if reg.own_list_dirty || reg.own_signed_list.is_none() {
                    ctx.state
                        .ensure_wot_list_signed(service, &mut reg)
                        .map_err(crate::models::FrontendError::from)?;
                }
                let wot_sync_json = match reg.prepare_sync_package(
                    Some(&can_recipient),
                    None,
                    true,
                    humoco_wot::SyncScope::WithThirdParty,
                ) {
                    Ok((pkg, _)) => serde_json::to_string(&pkg).ok(),
                    Err(_) => None,
                };
                let my_name = service
                    .with_wallet(|w| w.profile.first_name.clone())
                    .ok()
                    .flatten();
                Ok(wot_sync_json.map(|j| (j, my_name)))
            }) {
                Ok(Some(Some((wot_sync_json, my_name)))) => {
                    let auto_reply_assertion = WotHandshakeAssertion {
                        sender_did: ctx.my_identity.user_id.clone(),
                        sender_name: my_name,
                        proposed_level: 1,
                        wot_sync_json,
                        reply_requested: false,
                        created_at: ctx.now_secs,
                    };
                    queue_sealed_reply(
                        post_state,
                        ctx.my_identity,
                        ctx.my_ed_sk,
                        ctx.sender_did,
                        PayloadType::TrustAssertion,
                        &auto_reply_assertion,
                        uuid::Uuid::new_v4().to_string(),
                        ctx.own_reply_syncs,
                        ctx.now_secs,
                        "auto-reply assertion",
                    );
                }
                Ok(Some(None)) => {}
                Ok(None) => {
                    stats
                        .errors
                        .push("WoT auto-reply deferred: wallet session changed".to_string());
                    return false;
                }
                Err(e) => {
                    stats
                        .errors
                        .push(format!("WoT auto-reply deferred: {}", e.message));
                    return false;
                }
            }
        }
        true
    } else {
        if post_state.pending_wot_handshakes.iter().any(|h| {
            h.msg_id == ctx.envelope.msg_id && are_dids_equal(&h.sender_did, ctx.sender_did)
        }) {
            return true;
        }
        let current_pkg_bytes: usize = post_state
            .pending_wot_packages_by_msg_id
            .values()
            .map(String::len)
            .sum();
        if post_state.pending_wot_handshakes.len() >= MAX_PENDING_WOT_HANDSHAKES
            || current_pkg_bytes.saturating_add(assertion.wot_sync_json.len())
                > MAX_PENDING_QUEUE_BYTES
        {
            stats.errors.push(
                "Pending WoT handshake queue limit reached; accept or dismiss handshakes first"
                    .to_string(),
            );
            return false;
        }
        let scoped_key = super::scoped_processed_msg_key(ctx.sender_did, &ctx.envelope.msg_id);
        post_state
            .pending_wot_packages_by_msg_id
            .insert(scoped_key, assertion.wot_sync_json.clone());
        post_state
            .pending_wot_handshakes
            .push(FrontendPendingWotHandshake {
                msg_id: ctx.envelope.msg_id.clone(),
                sender_did: ctx.sender_did.to_string(),
                sender_name: assertion.sender_name,
                proposed_level: assertion.proposed_level,
                reply_requested: assertion.reply_requested,
                created_at: super::clamp_post_ts(assertion.created_at, ctx.now_secs),
            });
        stats.new_wot_handshakes += 1;
        true
    }
}

pub(crate) fn handle_post_receipt(
    ctx: &PostEnvelopeContext<'_>,
    post_state: &mut StoredPostState,
    stats: &mut PostDispatchStats,
) -> bool {
    let receipt = match serde_json::from_slice::<PostDeliveryReceipt>(ctx.decrypted_bytes) {
        Ok(r) => r,
        Err(e) => {
            stats
                .errors
                .push(format!("Failed to parse PostDeliveryReceipt: {}", e));
            return true;
        }
    };
    if let Err(e) = validate_post_delivery_receipt(&receipt) {
        stats
            .errors
            .push(format!("Invalid delivery receipt: {}", e));
        return true;
    }

    let mut matched_indices: Vec<usize> = Vec::new();
    let mut acked_bundle_ids: Vec<String> = Vec::new();
    for (idx, entry) in post_state.outbox_entries.iter().enumerate() {
        let matches_sender = are_dids_equal(&entry.recipient_did, ctx.sender_did);
        let matches_msg = entry.msg_id == receipt.acknowledged_msg_id
            || entry.tag16_hex == receipt.acknowledged_tag16_hex;
        if matches_sender && matches_msg {
            matched_indices.push(idx);
            if let Some(ref bid) = entry.bundle_id {
                if !bid.trim().is_empty()
                    && !acked_bundle_ids.iter().any(|existing| existing == bid)
                {
                    acked_bundle_ids.push(bid.clone());
                }
            }
        }
    }

    if acked_bundle_ids.is_empty() {
        if let Some(ref bid) = receipt.bundle_id {
            let trimmed = bid.trim();
            if !trimmed.is_empty() {
                acked_bundle_ids.push(trimmed.to_string());
            }
        }
    }

    if !acked_bundle_ids.is_empty() {
        let acked_ts = super::clamp_post_ts(receipt.received_at, ctx.now_secs);
        let history_modified = match ctx.state.with_session(ctx.session, |service| {
            let mut history = match ctx.state.load_history_from_disk(service, ctx.password) {
                Ok(h) => h,
                Err(e) => {
                    return Ok(Err(format!(
                        "Failed to load transaction history for receipt ack: {}",
                        e
                    )));
                }
            };
            let mut modified = false;
            for record in &mut history {
                if record.direction == "sent"
                    && record.acknowledged_at.is_none()
                    && are_dids_equal(&record.recipient_id, ctx.sender_did)
                    && acked_bundle_ids.iter().any(|bid| bid == &record.bundle_id)
                {
                    record.acknowledged_at = Some(acked_ts);
                    modified = true;
                }
            }
            if modified {
                if let Err(e) = ctx.state.save_history(service, history, ctx.password) {
                    return Ok(Err(format!(
                        "Failed to save transaction history for receipt ack: {}",
                        e
                    )));
                }
            }
            if let Ok(mut outgoing) = crate::state::load_outgoing_bundles(service, ctx.password) {
                let prev_len = outgoing.bundles.len();
                for bid in &acked_bundle_ids {
                    outgoing.bundles.remove(bid);
                }
                if outgoing.bundles.len() != prev_len {
                    let mut batch = crate::state::ProfileBatchCommit::new();
                    batch.outgoing_bundles(outgoing);
                    if let Err(e) = batch.commit(ctx.state, service, ctx.password) {
                        return Ok(Err(format!(
                            "Failed to prune acknowledged outgoing bundles: {}",
                            e
                        )));
                    }
                }
            }
            Ok(Ok(modified))
        }) {
            Ok(Some(Ok(modified))) => modified,
            Ok(Some(Err(msg))) => {
                stats.errors.push(msg);
                return false;
            }
            Ok(None) => {
                stats.errors.push(
                    "Session not active while persisting delivery receipt acknowledgement"
                        .to_string(),
                );
                return false;
            }
            Err(e) => {
                stats.errors.push(format!(
                    "Failed to acquire session while persisting delivery receipt acknowledgement: {}",
                    e.message
                ));
                return false;
            }
        };
        if history_modified && matched_indices.is_empty() {
            stats.imported_receipts += 1;
        }
    }

    let removed = matched_indices.len();
    for idx in matched_indices.into_iter().rev() {
        let removed_entry = post_state.outbox_entries.remove(idx);
        super::push_pruned_outbox_tag16(
            &mut post_state.pruned_outbox_tag16s,
            removed_entry.tag16_hex,
        );
    }
    if removed > 0 {
        stats.imported_receipts += removed;
        stats.pruned_boxes += removed;
    }
    true
}

fn handle_message_thread_start(
    ctx: &PostEnvelopeContext<'_>,
    post_state: &mut StoredPostState,
    stats: &mut PostDispatchStats,
) {
    let start = match serde_json::from_slice::<MessageThreadStart>(ctx.decrypted_bytes) {
        Ok(s) => s,
        Err(e) => {
            stats
                .errors
                .push(format!("Failed to parse MessageThreadStart: {}", e));
            return;
        }
    };
    if let Err(e) = validate_message_thread_start(&start) {
        stats
            .errors
            .push(format!("Invalid message thread start: {}", e));
        return;
    }

    let (sender_name, sender_pic, is_contact) =
        resolve_counterparty_info_for_session(ctx.state, ctx.session, ctx.sender_did, ctx.password);

    let Some(canonical_context) = check_message_thread_context(
        ctx.state,
        ctx.session,
        &start.context,
        is_contact,
        ctx.now_secs,
        ctx.password,
    ) else {
        stats.errors.push(format!(
            "Message thread start from {} rejected by local receive policy",
            ctx.sender_did
        ));
        return;
    };

    if let Some(existing) = post_state
        .message_threads
        .iter()
        .find(|t| t.thread_id == start.thread_id)
    {
        if are_dids_equal(&existing.counterparty_did, ctx.sender_did) {
            return;
        } else {
            stats.errors.push(format!(
                "Rejected duplicate thread_id {} from different counterparty {}",
                start.thread_id, ctx.sender_did
            ));
        }
        return;
    }

    if post_state.message_threads.len() >= MAX_STORED_THREADS {
        stats.errors.push(format!(
            "Rejected new message thread {} from {}: local limit ({}) reached",
            start.thread_id, ctx.sender_did, MAX_STORED_THREADS
        ));
        return;
    }

    let sender_pk_hex = get_pubkey_from_user_id(ctx.sender_did)
        .map(|pk| hex::encode(pk.as_bytes()))
        .unwrap_or_default();
    let frontend_context = FrontendThreadContext::from(canonical_context);
    let context_key = super::message_rate_limit_key(&frontend_context);
    if let Err(e) = post_state
        .message_rate_tracker
        .record_thread(&sender_pk_hex, &context_key)
    {
        stats.errors.push(format!(
            "Message rate limit rejected for {}: {}",
            ctx.sender_did, e
        ));
        return;
    }

    let ts = super::clamp_post_ts(start.created_at, ctx.now_secs);
    stats.message_notice_targets.push(MessageNoticeTarget {
        thread_id: start.thread_id.clone(),
        counterparty_name: sender_name.clone(),
        is_new_thread: true,
    });
    post_state.message_threads.push(FrontendMessageThread {
        thread_id: start.thread_id.clone(),
        context: frontend_context,
        counterparty_did: ctx.sender_did.to_string(),
        counterparty_name: sender_name,
        counterparty_picture_url: sender_pic,
        is_contact,
        created_at: ts,
        updated_at: ts,
        unread: true,
        reply_syncs: crate::services::sync_endpoints::sanitize_untrusted_sync_descriptors(
            &ctx.envelope.reply_drops,
            humoco_market::MAX_CARD_DROPS,
        ),
        messages: vec![FrontendThreadMessage {
            msg_id: ctx.envelope.msg_id.clone(),
            sender: "them".to_string(),
            text: start.text.trim().to_string(),
            created_at: ts,
        }],
    });
    stats.new_message_threads += 1;
}

fn handle_message_thread_reply(
    ctx: &PostEnvelopeContext<'_>,
    post_state: &mut StoredPostState,
    stats: &mut PostDispatchStats,
) -> PostDispatchOutcome {
    let reply = match serde_json::from_slice::<MessageThreadReply>(ctx.decrypted_bytes) {
        Ok(m) => m,
        Err(e) => {
            stats
                .errors
                .push(format!("Failed to parse MessageThreadReply: {}", e));
            return PostDispatchOutcome::Handled;
        }
    };
    if let Err(e) = validate_message_thread_reply(&reply) {
        stats
            .errors
            .push(format!("Invalid message thread reply: {}", e));
        return PostDispatchOutcome::Handled;
    }
    let Some(thread) = post_state.message_threads.iter_mut().find(|t| {
        t.thread_id == reply.thread_id && are_dids_equal(&t.counterparty_did, ctx.sender_did)
    }) else {
        return if super::is_within_retry_window(ctx.envelope.created_at, ctx.now_secs) {
            PostDispatchOutcome::RetryLater
        } else {
            PostDispatchOutcome::Handled
        };
    };

    if thread.messages.iter().any(|m| m.msg_id == reply.msg_id) {
        return PostDispatchOutcome::Handled;
    }

    if thread.messages.len() >= MAX_MESSAGES_PER_THREAD {
        stats.errors.push(format!(
            "Thread {} reached MAX_MESSAGES_PER_THREAD ({}); reply ignored without eviction",
            reply.thread_id, MAX_MESSAGES_PER_THREAD
        ));
        return PostDispatchOutcome::Handled;
    }

    if !ctx.envelope.reply_drops.is_empty() {
        let sanitized_reply = crate::services::sync_endpoints::sanitize_untrusted_sync_descriptors(
            &ctx.envelope.reply_drops,
            humoco_market::MAX_CARD_DROPS,
        );
        if !sanitized_reply.is_empty() {
            thread.reply_syncs = sanitized_reply;
        }
    }

    let msg_ts = super::clamp_post_ts(reply.created_at, ctx.now_secs);
    thread.messages.push(FrontendThreadMessage {
        msg_id: reply.msg_id.clone(),
        sender: "them".to_string(),
        text: reply.text.trim().to_string(),
        created_at: msg_ts,
    });
    thread
        .messages
        .sort_by(|a, b| a.created_at.cmp(&b.created_at));
    thread.updated_at = thread.updated_at.max(msg_ts);
    thread.unread = true;
    stats.new_thread_messages += 1;

    let cp_name =
        resolve_counterparty_info_for_session(ctx.state, ctx.session, ctx.sender_did, ctx.password)
            .0;
    stats.message_notice_targets.push(MessageNoticeTarget {
        thread_id: thread.thread_id.clone(),
        counterparty_name: cp_name,
        is_new_thread: false,
    });
    PostDispatchOutcome::Handled
}

const MAX_PENDING_PAYMENT_REQUESTS: usize = 50;

fn handle_payment_request(
    ctx: &PostEnvelopeContext<'_>,
    post_state: &mut StoredPostState,
    stats: &mut PostDispatchStats,
) -> bool {
    let payload = match serde_json::from_slice::<PaymentRequestPostPayload>(ctx.decrypted_bytes) {
        Ok(p) => p,
        Err(e) => {
            stats
                .errors
                .push(format!("Failed to parse PaymentRequestPostPayload: {}", e));
            return true;
        }
    };
    if let Err(e) = validate_payment_request_post_payload(&payload) {
        stats
            .errors
            .push(format!("Invalid payment request payload rejected: {}", e));
        return true;
    }
    if !are_dids_equal(&payload.to, ctx.sender_did) {
        stats.errors.push(format!(
            "Payment request `to` DID {} does not match sender {}",
            payload.to, ctx.sender_did
        ));
        return true;
    }

    if post_state.pending_payment_requests.iter().any(|r| {
        (r.msg_id == ctx.envelope.msg_id || r.request_id == payload.request_id)
            && are_dids_equal(&r.sender_did, ctx.sender_did)
    }) {
        return true;
    }

    let jwt_len = payload
        .own_wot_list_sd_jwt
        .as_deref()
        .map(str::len)
        .unwrap_or(0);
    let current_bytes: usize = post_state
        .pending_payment_requests
        .iter()
        .filter_map(|r| r.ephemeral_wot_list.as_deref().map(str::len))
        .sum();
    if post_state.pending_payment_requests.len() >= MAX_PENDING_PAYMENT_REQUESTS
        || current_bytes.saturating_add(jwt_len) > MAX_PENDING_QUEUE_BYTES
    {
        stats.errors.push(
            "Pending payment request queue limit reached; pay or dismiss existing requests first"
                .to_string(),
        );
        return false;
    }

    // Verify optional ephemeral own_wot_list_sd_jwt signature & iss == canonicalize_did(sender_did).
    let verified_wot_jwt = payload.own_wot_list_sd_jwt.as_deref().and_then(|jwt| {
        let can_sender = crate::state::canonicalize_did(ctx.sender_did)
            .unwrap_or_else(|_| ctx.sender_did.to_string());
        let scratch_reg =
            humoco_wot::TrustRegister::new(&can_sender, humoco_wot::WotPolicy::default()).ok()?;
        if scratch_reg
            .evaluate_voucher_with_ephemeral_list(
                &can_sender,
                jwt.trim(),
                &can_sender,
                &[],
                false,
                ctx.now_secs,
            )
            .is_ok()
        {
            Some(jwt.trim().to_string())
        } else {
            None
        }
    });

    let (sender_name, _, _) =
        resolve_counterparty_info_for_session(ctx.state, ctx.session, ctx.sender_did, ctx.password);

    post_state
        .pending_payment_requests
        .push(FrontendPendingPaymentRequest {
            msg_id: ctx.envelope.msg_id.clone(),
            request_id: payload.request_id,
            sender_did: ctx.sender_did.to_string(),
            sender_name,
            name: payload.name,
            standard_uuid: payload.standard_uuid,
            standard_name: payload.standard_name,
            unit: payload.unit,
            amount: payload.amount,
            note: payload.note,
            is_test: payload.is_test,
            geo: payload.geo,
            ephemeral_wot_list: verified_wot_jwt,
            created_at: super::clamp_post_ts(ctx.envelope.created_at, ctx.now_secs),
        });
    stats.new_payment_requests += 1;
    true
}

fn handle_guardian_assign(
    ctx: &PostEnvelopeContext<'_>,
    post_state: &mut StoredPostState,
    stats: &mut PostDispatchStats,
) -> bool {
    let save_res: Result<humoco_market::GuardianVaultEntry, (String, bool)> =
        match ctx.state.with_session(ctx.session, |service| {
            Ok(
                crate::services::recovery_service::verify_and_store_guardian_assign(
                    ctx.state,
                    service,
                    ctx.sender_did,
                    ctx.decrypted_bytes,
                    ctx.password,
                )
                .map_err(|e| {
                    let mark_processed = !e.is_transient();
                    (e.message().to_string(), mark_processed)
                }),
            )
        }) {
            Ok(Some(res)) => res,
            Ok(None) => Err((
                "Guardian assign deferred: active wallet session changed".to_string(),
                false,
            )),
            Err(e) => Err((format!("Guardian assign failed: {}", e.message), false)),
        };

    match save_res {
        Ok(entry) => {
            let ack = humoco_market::GuardianVaultAck {
                owner_did: entry.owner_did,
                rotation_epoch: entry.rotation_epoch,
                acked_at: ctx.now_secs,
            };
            queue_sealed_reply(
                post_state,
                ctx.my_identity,
                ctx.my_ed_sk,
                ctx.sender_did,
                PayloadType::Generic(humoco_market::PAYLOAD_GUARDIAN_ACK_V1.to_string()),
                &ack,
                uuid::Uuid::new_v4().to_string(),
                ctx.own_reply_syncs,
                ctx.now_secs,
                "guardian ack",
            );
            true
        }
        Err((err_msg, mark_processed)) => {
            stats.errors.push(err_msg);
            mark_processed
        }
    }
}

fn handle_guardian_ack(
    ctx: &PostEnvelopeContext<'_>,
    _post_state: &mut StoredPostState,
    stats: &mut PostDispatchStats,
) -> bool {
    let ack_parse = serde_json::from_slice::<humoco_market::GuardianVaultAck>(ctx.decrypted_bytes);
    let clamped_ts = match &ack_parse {
        Ok(ack) => super::clamp_post_ts(ack.acked_at, ctx.now_secs),
        Err(e) => {
            stats
                .errors
                .push(format!("Failed to parse GuardianVaultAck: {}", e));
            return true;
        }
    };
    match ctx.state.with_session(ctx.session, |service| {
        Ok(
            crate::services::recovery_service::verify_and_apply_guardian_ack(
                ctx.state,
                service,
                &ctx.my_identity.user_id,
                ctx.sender_did,
                ctx.decrypted_bytes,
                clamped_ts,
                ctx.password,
            )
            .map_err(|e| e.message),
        )
    }) {
        Ok(Some(Ok(_))) => {}
        Ok(Some(Err(msg))) => {
            stats.errors.push(msg);
            return false;
        }
        Ok(None) => return false,
        Err(e) => {
            stats.errors.push(e.message);
            return false;
        }
    }
    true
}

fn handle_guardian_locator(
    ctx: &PostEnvelopeContext<'_>,
    _post_state: &mut StoredPostState,
    stats: &mut PostDispatchStats,
) -> bool {
    let update =
        match serde_json::from_slice::<humoco_market::GuardianLocatorUpdate>(ctx.decrypted_bytes) {
            Ok(u) => u,
            Err(e) => {
                stats
                    .errors
                    .push(format!("Failed to parse GuardianLocatorUpdate: {}", e));
                return true;
            }
        };
    if !are_dids_equal(ctx.sender_did, &update.owner_did) {
        stats.errors.push(format!(
            "Guardian locator update sender mismatch: {} != {}",
            ctx.sender_did, update.owner_did
        ));
        return true;
    }

    let can_owner = match humoco_market::canonicalize_owner_account_id(&update.owner_did) {
        Ok(k) => k,
        Err(e) => {
            stats
                .errors
                .push(format!("Invalid GuardianLocatorUpdate owner DID: {}", e));
            return true;
        }
    };

    let update_res: Result<(), (String, bool)> =
        match ctx.state.with_session(ctx.session, |service| {
            Ok(match load_guardian_vault(service, ctx.password) {
                Ok(mut vault) => {
                    let blocked_by_epoch = vault
                        .revoked_epoch_by_owner
                        .get(&can_owner)
                        .is_some_and(|&rev| update.rotation_epoch <= rev)
                        || vault
                            .highest_epoch_by_owner
                            .get(&can_owner)
                            .is_some_and(|&hi| update.rotation_epoch < hi);
                    let awaiting_assign = !blocked_by_epoch
                        && match vault.wards.get(&can_owner) {
                            None => true,
                            Some(entry) => update.rotation_epoch > entry.rotation_epoch,
                        };
                    if awaiting_assign {
                        let within_window =
                            super::is_within_retry_window(ctx.envelope.created_at, ctx.now_secs);
                        Err((
                            "Guardian locator deferred: awaiting matching guardian assignment"
                                .to_string(),
                            !within_window,
                        ))
                    } else {
                        match vault.update_locator(&update) {
                            Ok(updated) => {
                                if updated {
                                    save_guardian_vault_with_cache(
                                        ctx.state,
                                        service,
                                        &vault,
                                        ctx.password,
                                    )
                                    .map_err(|e| {
                                        (
                                            format!("Failed to save guardian vault: {}", e.message),
                                            false,
                                        )
                                    })
                                } else {
                                    Ok(())
                                }
                            }
                            Err(e) => {
                                Err((format!("Failed to update guardian locator: {}", e), true))
                            }
                        }
                    }
                }
                Err(e) => Err((
                    format!("Failed to load guardian vault: {}", e.message),
                    false,
                )),
            })
        }) {
            Ok(Some(res)) => res,
            Ok(None) => Err((
                "Guardian locator update deferred: wallet session changed".to_string(),
                false,
            )),
            Err(e) => Err((
                format!("Guardian locator update failed: {}", e.message),
                false,
            )),
        };

    match update_res {
        Ok(()) => true,
        Err((err_msg, mark_processed)) => {
            stats.errors.push(err_msg);
            mark_processed
        }
    }
}

fn handle_guardian_revoke(
    ctx: &PostEnvelopeContext<'_>,
    _post_state: &mut StoredPostState,
    stats: &mut PostDispatchStats,
) -> bool {
    let revoke = match serde_json::from_slice::<humoco_market::GuardianRevoke>(ctx.decrypted_bytes)
    {
        Ok(r) => r,
        Err(e) => {
            stats
                .errors
                .push(format!("Failed to parse GuardianRevoke: {}", e));
            return true;
        }
    };
    if !are_dids_equal(ctx.sender_did, &revoke.owner_did) {
        stats.errors.push(format!(
            "Guardian revoke sender mismatch: {} != {}",
            ctx.sender_did, revoke.owner_did
        ));
        return true;
    }

    let revoke_res: Result<(), (String, bool)> =
        match ctx.state.with_session(ctx.session, |service| {
            Ok(match load_guardian_vault(service, ctx.password) {
                Ok(mut vault) => match vault.revoke_ward(&revoke) {
                    Ok(revoked) => {
                        if revoked {
                            save_guardian_vault_with_cache(ctx.state, service, &vault, ctx.password)
                                .map_err(|e| {
                                    (
                                        format!("Failed to save guardian vault: {}", e.message),
                                        false,
                                    )
                                })
                        } else {
                            Ok(())
                        }
                    }
                    Err(e) => Err((
                        format!("Failed to revoke ward from guardian vault: {}", e),
                        true,
                    )),
                },
                Err(e) => Err((
                    format!("Failed to load guardian vault: {}", e.message),
                    false,
                )),
            })
        }) {
            Ok(Some(res)) => res,
            Ok(None) => Err((
                "Guardian revoke deferred: wallet session changed".to_string(),
                false,
            )),
            Err(e) => Err((format!("Guardian revoke failed: {}", e.message), false)),
        };

    match revoke_res {
        Ok(()) => true,
        Err((err_msg, mark_processed)) => {
            stats.errors.push(err_msg);
            mark_processed
        }
    }
}

fn handle_resolution_endorsement(
    ctx: &PostEnvelopeContext<'_>,
    _post_state: &mut StoredPostState,
    stats: &mut PostDispatchStats,
) -> PostDispatchOutcome {
    if ctx.decrypted_bytes.len() > humoco_market::MAX_RESOLUTION_ENDORSEMENT_JSON_BYTES {
        stats.errors.push(format!(
            "Dropped oversized resolution endorsement from {} ({} bytes)",
            ctx.sender_did,
            ctx.decrypted_bytes.len()
        ));
        return PostDispatchOutcome::DiscardedAndAck;
    }

    let endorsement = match serde_json::from_slice::<
        human_money_core::models::conflict::ResolutionEndorsement,
    >(ctx.decrypted_bytes)
    {
        Ok(e) => e,
        Err(e) => {
            stats
                .errors
                .push(format!("Failed to parse ResolutionEndorsement: {}", e));
            return PostDispatchOutcome::DiscardedAndAck;
        }
    };

    if !are_dids_equal(ctx.sender_did, &endorsement.endorser_id) {
        stats.errors.push(format!(
            "ResolutionEndorsement sender mismatch: {} != {}",
            ctx.sender_did, endorsement.endorser_id
        ));
        return PostDispatchOutcome::DiscardedAndAck;
    }

    match ctx.state.with_session(ctx.session, |service| {
        Ok(service.import_resolution_endorsement(endorsement, ctx.password))
    }) {
        Ok(Some(Ok(()))) => {
            stats.imported_resolutions += 1;
            PostDispatchOutcome::Handled
        }
        Ok(Some(Err(human_money_core::Error::Wallet(
            human_money_core::error::WalletError::ProofNotFound { .. },
        )))) => PostDispatchOutcome::DiscardedAndAck,
        Ok(Some(Err(e))) => {
            stats.errors.push(format!(
                "Rejected ResolutionEndorsement from {}: {}",
                ctx.sender_did, e
            ));
            PostDispatchOutcome::DiscardedAndAck
        }
        Ok(None) => PostDispatchOutcome::RetryLater,
        Err(e) => {
            stats.errors.push(e.message);
            PostDispatchOutcome::RetryLater
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::fs_helpers::TempDirGuard;
    use crate::state::{
        load_blob_opt, save_blob_bytes, save_store, StorageTier, STORE_GUARDIAN_VAULT,
        STORE_POST_STATE,
    };
    use crate::test_support::{create_test_state, setup_test_app, temp_test_dir, ALICE_PHRASE};

    #[tokio::test]
    async fn test_corrupt_guardian_vault_returns_retry_later_and_preserves_bytes() {
        let base_dir_guard = TempDirGuard(temp_test_dir("handlers_corrupt_guardian_vault"));
        let base_dir = &base_dir_guard.0;
        let password = "TestPassword123!";
        let service = setup_test_app(base_dir, "Alice", ALICE_PHRASE, password);
        let state = create_test_state(service);

        let (session, my_identity, sender_did) = {
            let mut s = state.service.lock().unwrap();
            let session = state.session_token_for_service(&s).unwrap();
            save_blob_bytes(
                &mut s,
                StorageTier::Sealed,
                STORE_GUARDIAN_VAULT.key,
                b"{corrupt-vault",
                Some(password),
            )
            .unwrap();
            let id = s.with_wallet_and_identity(|_, id| id.clone()).unwrap();
            let did = id.user_id.clone();
            (session, id, did)
        };

        let update = humoco_market::GuardianLocatorUpdate {
            owner_did: sender_did.clone(),
            rotation_epoch: 1,
            backup_sync_descriptors: Vec::new(),
            updated_at: 1_750_000_000,
        };
        let payload_bytes = serde_json::to_vec(&update).unwrap();
        let envelope = humoco_market::PostEnvelope {
            msg_id: "msg-corrupt-vault-1".to_string(),
            sender_did: sender_did.clone(),
            recipient_did: sender_did.clone(),
            created_at: 1_750_000_000,
            reply_drops: Vec::new(),
            reply_open_token_b64: None,
            container_bytes: Vec::new(),
            sender_sig_b64: String::new(),
        };
        let tag16 = [7u8; 16];
        let my_ed_sk = my_identity.signing_key.clone();
        let ctx = PostEnvelopeContext {
            state: &state,
            session: &session,
            app: None,
            extra_standards: None,
            password: Some(password),
            my_identity: &my_identity,
            my_ed_sk: &my_ed_sk,
            own_reply_syncs: &[],
            sender_did: &sender_did,
            envelope: &envelope,
            tag16: &tag16,
            decrypted_bytes: &payload_bytes,
            now_secs: 1_750_000_000,
        };

        let mut post_state = StoredPostState::default();
        let mut baseline_post_state = post_state.clone();
        let mut stats = PostDispatchStats::default();
        let outcome = dispatch_post_payload(
            &ctx,
            &PayloadType::Generic(humoco_market::PAYLOAD_GUARDIAN_LOCATOR_V1.to_string()),
            &mut post_state,
            &mut baseline_post_state,
            &mut stats,
        )
        .await;

        assert_eq!(
            outcome,
            PostDispatchOutcome::RetryLater,
            "Corrupt guardian vault store must return RetryLater so msg_id stays retryable"
        );
        assert!(!stats.errors.is_empty());

        let stored_raw = {
            let mut s = state.service.lock().unwrap();
            load_blob_opt(
                &mut s,
                StorageTier::Sealed,
                STORE_GUARDIAN_VAULT.key,
                Some(password),
            )
            .unwrap()
            .unwrap()
        };
        assert_eq!(stored_raw, b"{corrupt-vault");
    }

    #[tokio::test]
    async fn h14_unknown_post_payload_records_unsupported_and_dismisses() {
        let base_dir_guard = TempDirGuard(temp_test_dir("h14_unsupported_payload"));
        let base_dir = &base_dir_guard.0;
        let password = "TestPassword123!";
        let service = setup_test_app(base_dir, "Alice", ALICE_PHRASE, password);
        let state = create_test_state(service);

        let (session, my_identity, sender_did) = {
            let s = state.service.lock().unwrap();
            let session = state.session_token_for_service(&s).unwrap();
            let id = s.with_wallet_and_identity(|_, id| id.clone()).unwrap();
            let did = id.user_id.clone();
            (session, id, did)
        };

        let envelope = humoco_market::PostEnvelope {
            msg_id: "msg-unsupported-v99".to_string(),
            sender_did: sender_did.clone(),
            recipient_did: sender_did.clone(),
            created_at: 1_750_000_001,
            reply_drops: Vec::new(),
            reply_open_token_b64: None,
            container_bytes: Vec::new(),
            sender_sig_b64: String::new(),
        };
        let tag16 = [3u8; 16];
        let my_ed_sk = my_identity.signing_key.clone();
        let ctx = PostEnvelopeContext {
            state: &state,
            session: &session,
            app: None,
            extra_standards: None,
            password: Some(password),
            my_identity: &my_identity,
            my_ed_sk: &my_ed_sk,
            own_reply_syncs: &[],
            sender_did: &sender_did,
            envelope: &envelope,
            tag16: &tag16,
            decrypted_bytes: br#"{"future":true}"#,
            now_secs: 1_750_000_001,
        };

        let mut post_state = StoredPostState::default();
        let mut baseline_post_state = post_state.clone();
        let mut stats = PostDispatchStats::default();
        let outcome = dispatch_post_payload(
            &ctx,
            &PayloadType::Generic("future-feature+v99".to_string()),
            &mut post_state,
            &mut baseline_post_state,
            &mut stats,
        )
        .await;

        assert_eq!(
            outcome,
            PostDispatchOutcome::UnsupportedPayload {
                payload_type: "future-feature+v99".to_string()
            }
        );

        // Mirror inbox_poller persistence when UnsupportedPayload is returned
        post_state
            .unsupported_messages
            .push(crate::models::FrontendUnsupportedPostItem {
                msg_id: envelope.msg_id.clone(),
                sender_did: sender_did.clone(),
                sender_name: None,
                payload_type: "future-feature+v99".to_string(),
                created_at: envelope.created_at,
            });
        {
            let mut s = state.service.lock().unwrap();
            save_store(&mut s, STORE_POST_STATE, &post_state, Some(password)).unwrap();
        }

        let summary = super::super::inbox_poller::get_post_inbox_summary_impl(
            Some(password.to_string()),
            &state,
        )
        .unwrap();
        assert_eq!(summary.unsupported_messages.len(), 1);
        assert_eq!(
            summary.unsupported_messages[0].payload_type,
            "future-feature+v99"
        );

        super::super::inbox_poller::dismiss_pending_post_item_impl(
            "unsupported".to_string(),
            envelope.msg_id.clone(),
            Some(password.to_string()),
            &state,
        )
        .unwrap();
        let after = super::super::inbox_poller::get_post_inbox_summary_impl(
            Some(password.to_string()),
            &state,
        )
        .unwrap();
        assert!(after.unsupported_messages.is_empty());
    }

    #[tokio::test]
    async fn test_handle_guardian_revoke_rejects_mismatched_sender_and_revokes_matching_ward() {
        let base_dir_guard = TempDirGuard(temp_test_dir("handlers_guardian_revoke"));
        let password = "TestPassword123!";
        let service = setup_test_app(&base_dir_guard.0, "Alice", ALICE_PHRASE, password);
        let state = create_test_state(service);
        let bob_did = human_money_core::test_utils::ACTORS.bob.user_id.clone();
        let bob_key = humoco_market::canonicalize_owner_account_id(&bob_did).unwrap();

        let (session, my_identity, alice_did) = {
            let mut s = state.service.lock().unwrap();
            let session = state.session_token_for_service(&s).unwrap();
            let mut vault = humoco_market::GuardianVaultStore::new();
            vault.wards.insert(
                bob_key.clone(),
                humoco_market::GuardianVaultEntry {
                    owner_did: bob_did.clone(),
                    owner_display_name: "Bob".to_string(),
                    rotation_epoch: 1,
                    threshold_m: 2,
                    total_n: 3,
                    share: humoco_market::ShamirShare {
                        index: 1,
                        y: [5u8; 32],
                    },
                    share_commitments: Vec::new(),
                    r_enc: Vec::new(),
                    kdf_params: humoco_market::RecoveryKdfParams::new_fast_test(),
                    question_ids: [1, 2, 3],
                    owner_sig: [0u8; 64],
                    backup_sync_descriptors: Vec::new(),
                    updated_at: 1_750_000_000,
                },
            );
            save_guardian_vault_with_cache(&state, &mut s, &vault, Some(password)).unwrap();
            let id = s.with_wallet_and_identity(|_, id| id.clone()).unwrap();
            let did = id.user_id.clone();
            (session, id, did)
        };

        let revoke = humoco_market::GuardianRevoke {
            owner_did: bob_did.clone(),
            rotation_epoch: 1,
        };
        let payload_bytes = serde_json::to_vec(&revoke).unwrap();
        let my_ed_sk = my_identity.signing_key.clone();
        let tag16 = [9u8; 16];

        // Subcase A: sender DID mismatch must be rejected without revoking Bob's ward
        let env_spoof = humoco_market::PostEnvelope {
            msg_id: "msg-revoke-spoof".to_string(),
            sender_did: alice_did.clone(),
            recipient_did: alice_did.clone(),
            created_at: 1_750_000_010,
            reply_drops: Vec::new(),
            reply_open_token_b64: None,
            container_bytes: Vec::new(),
            sender_sig_b64: String::new(),
        };
        let ctx_spoof = PostEnvelopeContext {
            state: &state,
            session: &session,
            app: None,
            extra_standards: None,
            password: Some(password),
            my_identity: &my_identity,
            my_ed_sk: &my_ed_sk,
            own_reply_syncs: &[],
            sender_did: &alice_did,
            envelope: &env_spoof,
            tag16: &tag16,
            decrypted_bytes: &payload_bytes,
            now_secs: 1_750_000_010,
        };
        let mut post_state = StoredPostState::default();
        let mut baseline_post_state = post_state.clone();
        let mut stats = PostDispatchStats::default();
        let spoof_outcome = dispatch_post_payload(
            &ctx_spoof,
            &PayloadType::Generic(humoco_market::PAYLOAD_GUARDIAN_REVOKE_V1.to_string()),
            &mut post_state,
            &mut baseline_post_state,
            &mut stats,
        )
        .await;
        assert_eq!(spoof_outcome, PostDispatchOutcome::Handled);
        assert!(
            stats
                .errors
                .iter()
                .any(|e| e.contains("Guardian revoke sender mismatch")),
            "expected sender mismatch error, got {:?}",
            stats.errors
        );
        assert!(post_state.outbox_entries.is_empty());
        {
            let mut s = state.service.lock().unwrap();
            let vault = load_guardian_vault(&mut s, Some(password)).unwrap();
            assert!(vault.wards.contains_key(&bob_key));
        }

        // Subcase B: matching owner sender revokes ward, records epoch 1, and queues ACK receipt
        let errors_before = stats.errors.len();
        let env_valid = humoco_market::PostEnvelope {
            msg_id: "msg-revoke-valid".to_string(),
            sender_did: bob_did.clone(),
            recipient_did: alice_did.clone(),
            created_at: 1_750_000_020,
            reply_drops: Vec::new(),
            reply_open_token_b64: None,
            container_bytes: Vec::new(),
            sender_sig_b64: String::new(),
        };
        let ctx_valid = PostEnvelopeContext {
            state: &state,
            session: &session,
            app: None,
            extra_standards: None,
            password: Some(password),
            my_identity: &my_identity,
            my_ed_sk: &my_ed_sk,
            own_reply_syncs: &[],
            sender_did: &bob_did,
            envelope: &env_valid,
            tag16: &tag16,
            decrypted_bytes: &payload_bytes,
            now_secs: 1_750_000_020,
        };
        let valid_outcome = dispatch_post_payload(
            &ctx_valid,
            &PayloadType::Generic(humoco_market::PAYLOAD_GUARDIAN_REVOKE_V1.to_string()),
            &mut post_state,
            &mut baseline_post_state,
            &mut stats,
        )
        .await;
        assert_eq!(valid_outcome, PostDispatchOutcome::Handled);
        assert_eq!(
            stats.errors.len(),
            errors_before,
            "unexpected errors: {:?}",
            stats.errors
        );
        assert!(
            post_state.outbox_entries.is_empty(),
            "guardian revoke (Control) must not queue a dead ack receipt"
        );
        let vault_after = {
            let mut s = state.service.lock().unwrap();
            load_guardian_vault(&mut s, Some(password)).unwrap()
        };
        assert!(!vault_after.wards.contains_key(&bob_key));
        assert_eq!(vault_after.revoked_epoch_by_owner.get(&bob_key), Some(&1));
    }

    #[tokio::test]
    async fn test_future_transaction_bundle_schema_v2_returns_unsupported_payload() {
        let base_dir_guard = TempDirGuard(temp_test_dir("handlers_future_bundle_v2"));
        let password = "TestPassword123!";
        let service = setup_test_app(&base_dir_guard.0, "Alice", ALICE_PHRASE, password);
        let state = create_test_state(service);

        let (session, my_identity, alice_did) = {
            let s = state.service.lock().unwrap();
            let session = state.session_token_for_service(&s).unwrap();
            let id = s.with_wallet_and_identity(|_, id| id.clone()).unwrap();
            let did = id.user_id.clone();
            (session, id, did)
        };

        let future_bundle_json = br#"{"schema_version":3,"hmnn_anchors":{}}"#;
        let container = human_money_core::models::secure_container::SecureContainer::seal(
            &my_identity,
            &human_money_core::models::secure_container::ContainerConfig::TargetDid(
                alice_did.clone(),
                human_money_core::models::secure_container::PrivacyMode::TrialDecryption,
            ),
            future_bundle_json,
            PayloadType::TransactionBundle,
        )
        .unwrap();
        let container_bytes = serde_json::to_vec(&container).unwrap();

        let envelope = humoco_market::PostEnvelope {
            msg_id: "msg-future-bundle-v2".to_string(),
            sender_did: alice_did.clone(),
            recipient_did: alice_did.clone(),
            created_at: 1_750_000_050,
            reply_drops: Vec::new(),
            reply_open_token_b64: None,
            container_bytes,
            sender_sig_b64: String::new(),
        };

        let tag16 = [9u8; 16];
        let my_ed_sk = my_identity.signing_key.clone();
        let ctx = PostEnvelopeContext {
            state: &state,
            session: &session,
            app: None,
            extra_standards: None,
            password: Some(password),
            my_identity: &my_identity,
            my_ed_sk: &my_ed_sk,
            own_reply_syncs: &[],
            sender_did: &alice_did,
            envelope: &envelope,
            tag16: &tag16,
            decrypted_bytes: future_bundle_json,
            now_secs: 1_750_000_050,
        };

        let mut post_state = StoredPostState::default();
        let mut baseline_post_state = post_state.clone();
        let mut stats = PostDispatchStats::default();
        let outcome = dispatch_post_payload(
            &ctx,
            &PayloadType::TransactionBundle,
            &mut post_state,
            &mut baseline_post_state,
            &mut stats,
        )
        .await;
        assert_eq!(
            outcome,
            PostDispatchOutcome::UnsupportedPayload {
                payload_type: "transaction_bundle_v3".to_string(),
            }
        );

        // Positive baseline: invalid/unreadable non-v2 container still yields RetryLater.
        let bad_envelope = humoco_market::PostEnvelope {
            msg_id: "msg-corrupt-bundle".to_string(),
            sender_did: alice_did.clone(),
            recipient_did: alice_did.clone(),
            created_at: 1_750_000_050,
            reply_drops: Vec::new(),
            reply_open_token_b64: None,
            container_bytes: b"not-a-container".to_vec(),
            sender_sig_b64: String::new(),
        };
        let bad_ctx = PostEnvelopeContext {
            envelope: &bad_envelope,
            ..ctx
        };
        let bad_outcome = dispatch_post_payload(
            &bad_ctx,
            &PayloadType::TransactionBundle,
            &mut post_state,
            &mut baseline_post_state,
            &mut stats,
        )
        .await;
        assert_eq!(bad_outcome, PostDispatchOutcome::RetryLater);

        // Guard: local storage components must NOT be misclassified as UnsupportedPayload.
        assert!(is_wire_payload_future_component("transaction_bundle"));
        assert!(!is_wire_payload_future_component("seal"));
        assert!(!is_wire_payload_future_component("voucher_standard"));
    }

    #[tokio::test]
    async fn test_future_voucher_for_signing_schema_v2_returns_unsupported_payload() {
        let base_dir_guard = TempDirGuard(temp_test_dir("handlers_future_sign_req_v2"));
        let password = "TestPassword123!";
        let service = setup_test_app(&base_dir_guard.0, "Alice", ALICE_PHRASE, password);
        let state = create_test_state(service);

        let (session, my_identity, alice_did) = {
            let s = state.service.lock().unwrap();
            let session = state.session_token_for_service(&s).unwrap();
            let id = s.with_wallet_and_identity(|_, id| id.clone()).unwrap();
            let did = id.user_id.clone();
            (session, id, did)
        };

        let future_sign_req_json = br#"{"voucher":{"schema_version":2}}"#;
        let container = human_money_core::models::secure_container::SecureContainer::seal(
            &my_identity,
            &human_money_core::models::secure_container::ContainerConfig::TargetDid(
                String::from(alice_did.as_str()),
                human_money_core::models::secure_container::PrivacyMode::TrialDecryption,
            ),
            future_sign_req_json,
            PayloadType::VoucherForSigning,
        )
        .unwrap();
        let container_bytes = serde_json::to_vec(&container).unwrap();

        let envelope = humoco_market::PostEnvelope {
            msg_id: "msg-future-sign-req-v2".to_string(),
            sender_did: alice_did.clone(),
            recipient_did: alice_did.clone(),
            created_at: 1_750_000_060,
            reply_drops: Vec::new(),
            reply_open_token_b64: None,
            container_bytes,
            sender_sig_b64: String::new(),
        };

        let tag16 = [10u8; 16];
        let ctx = PostEnvelopeContext {
            state: &state,
            session: &session,
            app: None,
            extra_standards: None,
            password: Some(password),
            my_identity: &my_identity,
            my_ed_sk: &my_identity.signing_key,
            own_reply_syncs: &[],
            sender_did: &alice_did,
            envelope: &envelope,
            tag16: &tag16,
            decrypted_bytes: future_sign_req_json,
            now_secs: 1_750_000_060,
        };

        let mut post_state = StoredPostState::default();
        let mut baseline_post_state = StoredPostState::default();
        let mut stats = PostDispatchStats::default();
        let outcome = dispatch_post_payload(
            &ctx,
            &PayloadType::VoucherForSigning,
            &mut post_state,
            &mut baseline_post_state,
            &mut stats,
        )
        .await;
        assert_eq!(
            outcome,
            PostDispatchOutcome::UnsupportedPayload {
                payload_type: "voucher_v2".to_string(),
            }
        );

        // Positive baseline: malformed non-future VoucherForSigning still drops as Handled.
        let bad_envelope = humoco_market::PostEnvelope {
            msg_id: "msg-corrupt-sign-req".to_string(),
            sender_did: alice_did.clone(),
            recipient_did: alice_did.clone(),
            created_at: 1_750_000_060,
            reply_drops: Vec::new(),
            reply_open_token_b64: None,
            container_bytes: b"not-a-container".to_vec(),
            sender_sig_b64: String::new(),
        };
        let bad_ctx = PostEnvelopeContext {
            envelope: &bad_envelope,
            ..ctx
        };
        let bad_outcome = dispatch_post_payload(
            &bad_ctx,
            &PayloadType::VoucherForSigning,
            &mut post_state,
            &mut baseline_post_state,
            &mut stats,
        )
        .await;
        assert_eq!(bad_outcome, PostDispatchOutcome::Handled);
    }

    #[tokio::test]
    async fn f03_handle_voucher_for_signing_rejects_invalid_draft_against_standard() {
        let base_dir_guard = TempDirGuard(temp_test_dir("handlers_f03_invalid_draft"));
        let password = "TestPassword123!";
        let mut service = setup_test_app(&base_dir_guard.0, "Alice", ALICE_PHRASE, password);
        service.unlock_session(password, 600).unwrap();

        let creator_id = service
            .with_wallet(|w| w.get_user_id().to_string())
            .unwrap();
        let mut v_data = human_money_core::test_utils::create_minuto_voucher_data(
            human_money_core::models::profile::PublicProfile {
                id: Some(creator_id.clone()),
                ..Default::default()
            },
        );
        v_data.validity_duration = Some("P3Y".to_string());
        let mut voucher = service
            .create_new_voucher(
                human_money_core::BUILTIN_MINUTO_V1_TOML,
                v_data,
                Some(password),
            )
            .unwrap();
        // Tamper draft amount to 0 so standard validation rejects it
        voucher.nominal_value.amount = "0".to_string();

        let state = create_test_state(service);
        let (session, my_identity, bytes) = {
            let s = state.service.lock().unwrap();
            let session = state.session_token_for_service(&s).unwrap();
            let id = s.with_wallet_and_identity(|_, id| id.clone()).unwrap();
            let bundle = human_money_core::models::signature::SigningRequestBundle {
                schema_version: 1,
                voucher,
                anchor_manifest: None,
                anchor_delegations_json: None,
            };
            let payload_bytes = serde_json::to_vec(&bundle).unwrap();
            let container = human_money_core::models::secure_container::SecureContainer::seal(
                &id,
                &human_money_core::models::secure_container::ContainerConfig::TargetDid(
                    creator_id.clone(),
                    human_money_core::models::secure_container::PrivacyMode::TrialDecryption,
                ),
                &payload_bytes,
                PayloadType::VoucherForSigning,
            )
            .unwrap();
            (session, id, serde_json::to_vec(&container).unwrap())
        };

        let envelope = humoco_market::PostEnvelope {
            msg_id: "msg-f03-invalid-draft".to_string(),
            sender_did: creator_id.clone(),
            recipient_did: creator_id.clone(),
            created_at: 1_750_000_060,
            reply_drops: Vec::new(),
            reply_open_token_b64: None,
            container_bytes: bytes,
            sender_sig_b64: String::new(),
        };
        let tag16 = [11u8; 16];
        let ctx = PostEnvelopeContext {
            state: &state,
            session: &session,
            app: None,
            extra_standards: None,
            password: Some(password),
            my_identity: &my_identity,
            my_ed_sk: &my_identity.signing_key,
            own_reply_syncs: &[],
            sender_did: &creator_id,
            envelope: &envelope,
            tag16: &tag16,
            decrypted_bytes: &[],
            now_secs: 1_750_000_060,
        };

        let mut post_state = StoredPostState::default();
        let mut baseline_post_state = StoredPostState::default();
        let mut stats = PostDispatchStats::default();
        let outcome = dispatch_post_payload(
            &ctx,
            &PayloadType::VoucherForSigning,
            &mut post_state,
            &mut baseline_post_state,
            &mut stats,
        )
        .await;
        assert_eq!(outcome, PostDispatchOutcome::Handled);
        assert!(
            post_state.pending_sign_requests.is_empty(),
            "F03: invalid voucher draft must NOT enter pending_sign_requests"
        );
        assert!(
            stats.errors.iter().any(|e| e.contains("Dropped invalid")),
            "expected invalid-draft drop log, got {:?}",
            stats.errors
        );
    }

    async fn dispatch_b2_resolution_case(
        state: &AppState,
        session: &crate::session::SessionToken,
        password: &str,
        alice_id: &human_money_core::models::profile::UserIdentity,
        bob_uid: &str,
        bytes: Vec<u8>,
        msg_id: &str,
    ) -> (PostDispatchOutcome, StoredPostState, PostDispatchStats) {
        let envelope = humoco_market::PostEnvelope {
            msg_id: msg_id.to_string(),
            sender_did: bob_uid.to_string(),
            recipient_did: alice_id.user_id.clone(),
            created_at: 1_750_000_100,
            reply_drops: Vec::new(),
            reply_open_token_b64: None,
            container_bytes: Vec::new(),
            sender_sig_b64: String::new(),
        };
        let tag16 = [21u8; 16];
        let ctx = PostEnvelopeContext {
            state,
            session,
            app: None,
            extra_standards: None,
            password: Some(password),
            my_identity: alice_id,
            my_ed_sk: &alice_id.signing_key,
            own_reply_syncs: &[],
            sender_did: bob_uid,
            envelope: &envelope,
            tag16: &tag16,
            decrypted_bytes: &bytes,
            now_secs: 1_750_000_100,
        };
        let mut post_state = StoredPostState::default();
        let mut baseline = StoredPostState::default();
        let mut stats = PostDispatchStats::default();
        let outcome = dispatch_post_payload(
            &ctx,
            &PayloadType::Generic(humoco_market::PAYLOAD_RESOLUTION_ENDORSEMENT_V1.to_string()),
            &mut post_state,
            &mut baseline,
            &mut stats,
        )
        .await;
        (outcome, post_state, stats)
    }

    #[tokio::test]
    async fn b2_resolution_endorsement_post_imports_valid_and_discards_missing_or_forged() {
        let base_dir_guard = TempDirGuard(temp_test_dir("b2_resolution_post"));
        let bob_dir_guard = TempDirGuard(temp_test_dir("b2_resolution_post_bob"));
        let charlie_dir_guard = TempDirGuard(temp_test_dir("b2_resolution_post_charlie"));
        let password = "TestPassword123!";
        let mut service = setup_test_app(&base_dir_guard.0, "Alice", ALICE_PHRASE, password);
        let mut bob_service = setup_test_app(
            &bob_dir_guard.0,
            "Bob",
            crate::test_support::BOB_PHRASE,
            password,
        );
        let charlie_service = setup_test_app(
            &charlie_dir_guard.0,
            "Charlie",
            crate::test_support::CHARLIE_PHRASE,
            password,
        );

        let bob_uid = bob_service
            .with_wallet(|w| w.get_user_id().to_string())
            .unwrap();
        let proof = crate::commands::integrity::tests::build_attributed_proof_from_service(
            &charlie_service,
            &bob_service,
            77,
        );
        let proof_id = proof.proof_id.clone();
        service.import_proof(proof.clone(), Some(password)).unwrap();
        bob_service.import_proof(proof, Some(password)).unwrap();

        let signed_endorsement = bob_service
            .create_resolution_endorsement(
                &proof_id,
                Some("Settled in person".to_string()),
                Some(password),
            )
            .unwrap();
        let mut missing_proof_endorsement = signed_endorsement.clone();
        missing_proof_endorsement.proof_id = "proof-does-not-exist".to_string();

        let alice_id = service
            .with_wallet_and_identity(|_, id| id.clone())
            .unwrap();
        let state = create_test_state(service);
        let session = {
            let s = state.service.lock().unwrap();
            state.session_token_for_service(&s).unwrap()
        };

        // 1. Valid signed endorsement attaches to proof and queues ack
        let (outcome_ok, post_ok, stats_ok) = dispatch_b2_resolution_case(
            &state,
            &session,
            password,
            &alice_id,
            &bob_uid,
            serde_json::to_vec(&signed_endorsement).unwrap(),
            "msg-b2-ok",
        )
        .await;
        assert_eq!(
            outcome_ok,
            PostDispatchOutcome::Handled,
            "expected Handled, errors={:?}",
            stats_ok.errors
        );
        assert_eq!(stats_ok.imported_resolutions, 1);
        assert!(
            post_ok.outbox_entries.is_empty(),
            "resolution endorsement (Control) must not queue a dead ack receipt"
        );
        let stored = state
            .service
            .lock()
            .unwrap()
            .get_proof_of_double_spend(&proof_id)
            .unwrap();
        assert_eq!(
            stored.resolutions.unwrap()[0].notes.as_deref(),
            Some("Settled in person")
        );

        // 2. Spoofed sender & tampered signature discard cleanly without failing poll
        let mut spoofed = signed_endorsement.clone();
        spoofed.endorser_id = alice_id.user_id.clone();
        let (outcome_spoofed, post_spoofed, stats_spoofed) = dispatch_b2_resolution_case(
            &state,
            &session,
            password,
            &alice_id,
            &bob_uid,
            serde_json::to_vec(&spoofed).unwrap(),
            "msg-b2-spoofed",
        )
        .await;
        assert_eq!(outcome_spoofed, PostDispatchOutcome::DiscardedAndAck);
        assert_eq!(stats_spoofed.imported_resolutions, 0);
        assert!(post_spoofed.outbox_entries.is_empty());

        let mut forged_sig = signed_endorsement;
        let ch = forged_sig
            .endorser_signature
            .pop()
            .expect("non-empty signature");
        forged_sig
            .endorser_signature
            .push(if ch == 'A' { 'B' } else { 'A' });
        let (outcome_forged, post_forged, stats_forged) = dispatch_b2_resolution_case(
            &state,
            &session,
            password,
            &alice_id,
            &bob_uid,
            serde_json::to_vec(&forged_sig).unwrap(),
            "msg-b2-forged-sig",
        )
        .await;
        assert_eq!(outcome_forged, PostDispatchOutcome::DiscardedAndAck);
        assert_eq!(stats_forged.imported_resolutions, 0);
        assert!(post_forged.outbox_entries.is_empty());

        // 3. Missing local proof discards and acks cleanly
        let (outcome_missing, post_missing, stats_missing) = dispatch_b2_resolution_case(
            &state,
            &session,
            password,
            &alice_id,
            &bob_uid,
            serde_json::to_vec(&missing_proof_endorsement).unwrap(),
            "msg-b2-missing",
        )
        .await;
        assert_eq!(outcome_missing, PostDispatchOutcome::DiscardedAndAck);
        assert_eq!(stats_missing.imported_resolutions, 0);
        assert!(post_missing.outbox_entries.is_empty());
    }

    #[test]
    fn format_non_contact_currency_label_prefixes_test_vouchers_once() {
        assert_eq!(
            super::format_non_contact_currency_label("Minuto", false),
            "Minuto"
        );
        assert_eq!(
            super::format_non_contact_currency_label("Minuto", true),
            "TEST-Minuto"
        );
        assert_eq!(
            super::format_non_contact_currency_label("TEST-Minuto", true),
            "TEST-Minuto"
        );
        assert_eq!(super::format_non_contact_currency_label("", true), "");
    }

    #[test]
    fn is_standard_mismatch_error_matches_only_standard_errors() {
        let std_err = human_money_core::Error::Standard(
            human_money_core::error::StandardDefinitionError::StandardHashMismatch,
        );
        let uuid_err = human_money_core::Error::Validation(
            human_money_core::error::ValidationError::StandardUuidMismatch {
                expected: "a".to_string(),
                found: "b".to_string(),
            },
        );
        let unrelated = human_money_core::Error::Validation(
            human_money_core::error::ValidationError::InvalidCreatorSignature {
                creator_id: "did:key:z".to_string(),
                data_hash: "h".to_string(),
            },
        );
        assert!(super::is_standard_mismatch_error(&std_err));
        assert!(super::is_standard_mismatch_error(&uuid_err));
        assert!(!super::is_standard_mismatch_error(&unrelated));
    }

    #[tokio::test]
    async fn todo_0118_handle_voucher_for_signing_preserves_existing_on_rejected_replacement() {
        let base_dir_guard = TempDirGuard(temp_test_dir("handlers_todo_0118_replace"));
        let password = "TestPassword123!";
        let mut service = setup_test_app(&base_dir_guard.0, "Alice", ALICE_PHRASE, password);
        service.unlock_session(password, 600).unwrap();

        let creator_id = service
            .with_wallet(|w| w.get_user_id().to_string())
            .unwrap();
        let mut v_data = human_money_core::test_utils::create_minuto_voucher_data(
            human_money_core::models::profile::PublicProfile {
                id: Some(creator_id.clone()),
                ..Default::default()
            },
        );
        v_data.validity_duration = Some("P3Y".to_string());
        let voucher = service
            .create_new_voucher(
                human_money_core::BUILTIN_MINUTO_V1_TOML,
                v_data,
                Some(password),
            )
            .unwrap();
        let voucher_id = voucher.voucher_id.clone();

        let state = create_test_state(service);
        let (session, my_identity, bytes) = {
            let s = state.service.lock().unwrap();
            let session = state.session_token_for_service(&s).unwrap();
            let id = s.with_wallet_and_identity(|_, id| id.clone()).unwrap();
            let bundle = human_money_core::models::signature::SigningRequestBundle {
                schema_version: 1,
                voucher,
                anchor_manifest: None,
                anchor_delegations_json: None,
            };
            let payload_bytes = serde_json::to_vec(&bundle).unwrap();
            let container = human_money_core::models::secure_container::SecureContainer::seal(
                &id,
                &human_money_core::models::secure_container::ContainerConfig::TargetDid(
                    creator_id.clone(),
                    human_money_core::models::secure_container::PrivacyMode::TrialDecryption,
                ),
                &payload_bytes,
                PayloadType::VoucherForSigning,
            )
            .unwrap();
            (session, id, serde_json::to_vec(&container).unwrap())
        };

        let existing = FrontendPendingSignRequest {
            msg_id: "msg-orig".to_string(),
            sender_did: creator_id.clone(),
            sender_name: Some("Alice".to_string()),
            created_at: 1_750_000_000,
            reply_syncs: Vec::new(),
            container_bytes: vec![1u8; 64],
            voucher_id: Some(voucher_id.clone()),
        };
        let filler_len = MAX_PENDING_QUEUE_BYTES - bytes.len() + 1;
        let other = FrontendPendingSignRequest {
            msg_id: "msg-other".to_string(),
            sender_did: human_money_core::test_utils::ACTORS.bob.user_id.to_string(),
            sender_name: Some("Bob".to_string()),
            created_at: 1_750_000_000,
            reply_syncs: Vec::new(),
            container_bytes: vec![2u8; filler_len],
            voucher_id: Some("other-voucher".to_string()),
        };

        let envelope = humoco_market::PostEnvelope {
            msg_id: "msg-replacement".to_string(),
            sender_did: creator_id.clone(),
            recipient_did: creator_id.clone(),
            created_at: 1_750_000_060,
            reply_drops: Vec::new(),
            reply_open_token_b64: None,
            container_bytes: bytes,
            sender_sig_b64: String::new(),
        };
        let tag16 = [19u8; 16];
        let ctx = PostEnvelopeContext {
            state: &state,
            session: &session,
            app: None,
            extra_standards: None,
            password: Some(password),
            my_identity: &my_identity,
            my_ed_sk: &my_identity.signing_key,
            own_reply_syncs: &[],
            sender_did: &creator_id,
            envelope: &envelope,
            tag16: &tag16,
            decrypted_bytes: &[],
            now_secs: 1_750_000_060,
        };

        let mut post_state = StoredPostState {
            pending_sign_requests: vec![existing.clone(), other],
            ..Default::default()
        };
        let mut stats = PostDispatchStats::default();
        let outcome = super::handle_voucher_for_signing(&ctx, &mut post_state, &mut stats);
        assert_eq!(outcome, PostDispatchOutcome::RetryLater);
        assert!(
            post_state.pending_sign_requests.iter().any(|r| r.msg_id == "msg-orig"),
            "rejected replacement must NEVER delete existing valid pending signing request"
        );

        // Once queue space exists, replacement succeeds cleanly (even when sender has 3 other vouchers = 4 total)
        post_state.pending_sign_requests.retain(|r| r.msg_id == "msg-orig");
        for i in 0..3 {
            post_state.pending_sign_requests.push(FrontendPendingSignRequest {
                msg_id: format!("msg-extra-{i}"),
                sender_did: creator_id.clone(),
                sender_name: Some("Alice".to_string()),
                created_at: 1_750_000_000,
                reply_syncs: Vec::new(),
                container_bytes: vec![0u8; 8],
                voucher_id: Some(format!("other-v-{i}")),
            });
        }
        let ok_outcome = super::handle_voucher_for_signing(&ctx, &mut post_state, &mut stats);
        assert_eq!(ok_outcome, PostDispatchOutcome::Handled);
        assert_eq!(post_state.pending_sign_requests.len(), 4);
        assert!(post_state.pending_sign_requests.iter().any(|r| r.msg_id == "msg-replacement"));
        assert!(!post_state.pending_sign_requests.iter().any(|r| r.msg_id == "msg-orig"));
    }
}
