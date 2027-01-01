use tauri::State;

use crate::models::{
    FrontendError, FrontendMessageThread, FrontendPostDepositResult, FrontendPostInboxSummary,
    FrontendPostSyncResult, FrontendRotatePostOpenTokenResult, FrontendSyncDescriptor,
    FrontendThreadContext, ReceiveSuccessPayload, RejectDelayedBundleResult,
};
use crate::services::post_service::{
    accept_pending_non_contact_payment_impl, accept_wot_handshake_impl,
    confirm_outgoing_payment_offline_received_impl, confirm_pending_post_payment_impl,
    deposit_transfer_to_post_impl,
    deposit_transfer_to_post_with_hints_impl, dismiss_message_thread_impl,
    dismiss_pending_non_contact_payment_impl, dismiss_pending_post_item_impl,
    get_post_inbox_summary_impl, mark_message_thread_read_impl,
    reply_detached_signature_via_post_impl, return_pending_non_contact_payment_impl,
    rotate_post_open_token_impl, get_sent_sign_requests_impl, get_all_open_sent_sign_requests_impl,
    record_sent_sign_request_impl, delete_sent_sign_request_impl,
    send_payment_request_via_post_impl, send_resolution_endorsement_via_post_impl,
    send_signing_request_via_post_with_tracking_impl,
    send_thread_reply_via_post_impl, start_message_thread_via_post_impl,
    sync_post_channels_with_options_impl, unmute_post_sender_impl,
};
use crate::state::AppState;

#[tauri::command]
pub fn confirm_outgoing_payment_offline_received(
    bundle_id: String,
    password: Option<String>,
    state: State<'_, AppState>,
) -> Result<u64, FrontendError> {
    confirm_outgoing_payment_offline_received_impl(&bundle_id, password.as_deref(), &state)
}

#[tauri::command]
pub async fn deposit_transfer_to_post(
    bundle_id: String,
    recipient_open_token_b64: Option<String>,
    recipient_syncs: Option<Vec<FrontendSyncDescriptor>>,
    password: Option<String>,
    state: State<'_, AppState>,
) -> Result<FrontendPostDepositResult, FrontendError> {
    if recipient_open_token_b64.is_some() || recipient_syncs.is_some() {
        deposit_transfer_to_post_with_hints_impl(
            bundle_id,
            recipient_open_token_b64,
            recipient_syncs.unwrap_or_default(),
            password,
            &state,
        )
        .await
    } else {
        deposit_transfer_to_post_impl(bundle_id, password, &state).await
    }
}

#[tauri::command]
pub async fn send_signing_request_via_post(
    recipient_did: String,
    container_bytes: Vec<u8>,
    voucher_id: Option<String>,
    password: Option<String>,
    state: State<'_, AppState>,
) -> Result<FrontendPostDepositResult, FrontendError> {
    send_signing_request_via_post_with_tracking_impl(
        recipient_did,
        container_bytes,
        voucher_id,
        password,
        &state,
    )
    .await
}

#[tauri::command]
pub fn get_sent_sign_requests(
    voucher_id: String,
    state: State<'_, AppState>,
) -> Result<Vec<crate::models::FrontendSentSignRequestDto>, FrontendError> {
    get_sent_sign_requests_impl(&voucher_id, &state)
}

#[tauri::command]
pub fn get_all_open_sent_sign_requests(
    state: State<'_, AppState>,
) -> Result<Vec<crate::models::FrontendOpenSentSignRequestDto>, FrontendError> {
    get_all_open_sent_sign_requests_impl(&state)
}

#[tauri::command]
pub fn record_sent_sign_request(
    voucher_id: String,
    recipient_did: String,
    channel: String,
    password: Option<String>,
    state: State<'_, AppState>,
) -> Result<(), FrontendError> {
    record_sent_sign_request_impl(&voucher_id, &recipient_did, &channel, password.as_deref(), &state)
}

#[tauri::command]
pub fn delete_sent_sign_request(
    voucher_id: String,
    recipient_did: String,
    password: Option<String>,
    state: State<'_, AppState>,
) -> Result<(), FrontendError> {
    delete_sent_sign_request_impl(&voucher_id, &recipient_did, password.as_deref(), &state)
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn send_payment_request_via_post(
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
    state: State<'_, AppState>,
) -> Result<FrontendPostDepositResult, FrontendError> {
    send_payment_request_via_post_impl(
        recipient_did,
        standard_uuid,
        standard_name,
        unit,
        amount,
        note,
        is_test,
        include_geo,
        include_own_wot_list,
        recipient_syncs,
        password,
        &state,
    )
    .await
}

#[tauri::command]
pub async fn send_resolution_endorsement_via_post(
    proof_id: String,
    recipient_did: String,
    password: Option<String>,
    state: State<'_, AppState>,
) -> Result<FrontendPostDepositResult, FrontendError> {
    send_resolution_endorsement_via_post_impl(proof_id, recipient_did, password, &state).await
}

#[tauri::command]
pub async fn reply_detached_signature_via_post(
    request_msg_id: Option<String>,
    recipient_did: String,
    container_bytes: Vec<u8>,
    password: Option<String>,
    state: State<'_, AppState>,
) -> Result<FrontendPostDepositResult, FrontendError> {
    reply_detached_signature_via_post_impl(
        request_msg_id,
        recipient_did,
        container_bytes,
        password,
        &state,
    )
    .await
}

#[tauri::command]
pub async fn accept_wot_handshake(
    msg_id: String,
    trust_level: u8,
    send_return_handshake: bool,
    password: Option<String>,
    state: State<'_, AppState>,
) -> Result<FrontendPostDepositResult, FrontendError> {
    accept_wot_handshake_impl(msg_id, trust_level, send_return_handshake, password, &state).await
}

#[tauri::command]
pub async fn start_message_thread_via_post(
    recipient_did: String,
    context: FrontendThreadContext,
    text: String,
    recipient_syncs: Vec<FrontendSyncDescriptor>,
    password: Option<String>,
    state: State<'_, AppState>,
) -> Result<FrontendMessageThread, FrontendError> {
    start_message_thread_via_post_impl(
        recipient_did,
        context,
        text,
        recipient_syncs,
        password,
        &state,
    )
    .await
}

#[tauri::command]
pub async fn send_thread_reply_via_post(
    thread_id: String,
    text: String,
    password: Option<String>,
    state: State<'_, AppState>,
) -> Result<FrontendMessageThread, FrontendError> {
    send_thread_reply_via_post_impl(thread_id, text, password, &state).await
}

#[tauri::command]
pub fn mark_message_thread_read(
    thread_id: String,
    password: Option<String>,
    state: State<'_, AppState>,
) -> Result<(), FrontendError> {
    mark_message_thread_read_impl(thread_id, password, &state)
}

#[tauri::command]
pub fn dismiss_message_thread(
    thread_id: String,
    password: Option<String>,
    state: State<'_, AppState>,
) -> Result<(), FrontendError> {
    dismiss_message_thread_impl(thread_id, password, &state)
}

#[tauri::command]
pub fn dismiss_pending_post_item(
    item_kind: String,
    id: String,
    password: Option<String>,
    state: State<'_, AppState>,
) -> Result<(), FrontendError> {
    dismiss_pending_post_item_impl(item_kind, id, password, &state)
}

#[tauri::command]
pub async fn confirm_pending_post_payment(
    app: tauri::AppHandle,
    msg_id: String,
    password: Option<String>,
    state: State<'_, AppState>,
) -> Result<ReceiveSuccessPayload, FrontendError> {
    let res = confirm_pending_post_payment_impl(Some(&app), msg_id, password, &state).await?;
    if res.newly_committed.unwrap_or(false) {
        crate::services::backup_service::mark_critical_backup_pending_in_state(&state);
    }
    Ok(res)
}

#[tauri::command]
pub fn get_post_inbox_summary(
    password: Option<String>,
    state: State<'_, AppState>,
) -> Result<FrontendPostInboxSummary, FrontendError> {
    get_post_inbox_summary_impl(password, &state)
}

#[tauri::command]
pub async fn sync_post_channels(
    app: tauri::AppHandle,
    is_wifi: Option<bool>,
    respect_cooldown: Option<bool>,
    password: Option<String>,
    state: State<'_, AppState>,
) -> Result<FrontendPostSyncResult, FrontendError> {
    let res = sync_post_channels_with_options_impl(
        Some(&app),
        is_wifi,
        None,
        respect_cooldown.unwrap_or(false),
        password,
        &state,
    )
    .await?;
    if res.imported_payments > 0
        || res.imported_receipts > 0
        || res.imported_signatures > 0
        || res.new_tolerance_payments > 0
    {
        crate::services::backup_service::mark_critical_backup_pending_in_state(&state);
    }
    Ok(res)
}

#[tauri::command]
pub async fn accept_pending_non_contact_payment(
    app: tauri::AppHandle,
    msg_id: String,
    sender_did: String,
    save_as_contact: bool,
    password: Option<String>,
    state: State<'_, AppState>,
) -> Result<ReceiveSuccessPayload, FrontendError> {
    let res = accept_pending_non_contact_payment_impl(
        Some(&app),
        msg_id,
        sender_did,
        save_as_contact,
        password,
        &state,
    )
    .await?;
    if res.newly_committed.unwrap_or(false) {
        crate::services::backup_service::mark_critical_backup_pending_in_state(&state);
    }
    Ok(res)
}

#[tauri::command]
pub async fn dismiss_pending_non_contact_payment(
    msg_id: String,
    sender_did: String,
    mute_sender: bool,
    password: Option<String>,
    state: State<'_, AppState>,
) -> Result<(), FrontendError> {
    dismiss_pending_non_contact_payment_impl(msg_id, sender_did, mute_sender, password, &state)
        .await
}

#[tauri::command]
pub async fn return_pending_non_contact_payment(
    app: tauri::AppHandle,
    msg_id: String,
    sender_did: String,
    password: Option<String>,
    state: State<'_, AppState>,
) -> Result<RejectDelayedBundleResult, FrontendError> {
    let res =
        return_pending_non_contact_payment_impl(Some(&app), msg_id, sender_did, password, &state)
            .await?;
    if res.return_bundle.is_some() {
        crate::services::backup_service::mark_critical_backup_pending_in_state(&state);
    }
    Ok(res)
}

#[tauri::command]
pub async fn unmute_post_sender(
    sender_did: String,
    password: Option<String>,
    state: State<'_, AppState>,
) -> Result<Vec<String>, FrontendError> {
    unmute_post_sender_impl(sender_did, password, &state).await
}

#[tauri::command]
pub async fn rotate_post_open_token(
    password: Option<String>,
    state: State<'_, AppState>,
) -> Result<FrontendRotatePostOpenTokenResult, FrontendError> {
    rotate_post_open_token_impl(password, &state).await
}
