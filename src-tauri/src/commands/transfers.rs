// src-tauri/src/commands/transfers.rs
use crate::{
    models::{
        CreateBundleResult, FrontendError, FrontendSourceTransfer, FrontendSyncDescriptor,
        FrontendTransferPlan, ReceiveCommitMode, ReceiveSuccessPayload, RejectDelayedBundleResult,
        TransactionRecord,
    },
    services::transfer_service::{
        create_transfer_bundle_with_hints_impl, get_transaction_history_impl,
        prepare_transfer_plan_impl, receive_bundle_impl, reject_and_return_delayed_bundle_impl,
    },
    AppState,
};
use std::collections::HashMap;

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn create_transfer_bundle(
    app: tauri::AppHandle,
    recipient_id: String,
    sources: Vec<FrontendSourceTransfer>,
    notes: Option<String>,
    sender_profile_name: Option<String>,
    standard_definitions_toml: HashMap<String, String>,
    use_privacy_mode: Option<bool>,
    send_card_override: Option<bool>,
    deposit_to_post: Option<bool>,
    recipient_open_token_b64: Option<String>,
    recipient_syncs: Option<Vec<FrontendSyncDescriptor>>,
    password: Option<String>,
    state: tauri::State<'_, AppState>,
) -> Result<CreateBundleResult, FrontendError> {
    let res = create_transfer_bundle_with_hints_impl(
        Some(&app),
        recipient_id,
        sources,
        notes,
        sender_profile_name,
        standard_definitions_toml,
        use_privacy_mode,
        send_card_override,
        deposit_to_post,
        recipient_open_token_b64,
        recipient_syncs,
        password,
        &state,
    )
    .await?;
    crate::services::backup_service::mark_critical_backup_pending_in_state(&state);
    Ok(res)
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn receive_bundle(
    app: tauri::AppHandle,
    bundle_data: Vec<u8>,
    standard_definitions_toml: HashMap<String, String>,
    password: Option<String>,
    force_accept_tolerance_bundle: bool,
    commit_mode: Option<ReceiveCommitMode>,
    purchase_id: Option<String>,
    state: tauri::State<'_, AppState>,
) -> Result<ReceiveSuccessPayload, FrontendError> {
    let res = receive_bundle_impl(
        Some(&app),
        bundle_data,
        standard_definitions_toml,
        password,
        force_accept_tolerance_bundle,
        commit_mode,
        purchase_id,
        &state,
    )
    .await?;
    if res.newly_committed.unwrap_or(false) {
        crate::services::backup_service::mark_critical_backup_pending_in_state(&state);
    }
    Ok(res)
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn reject_and_return_delayed_bundle(
    app: tauri::AppHandle,
    bundle_data: Option<Vec<u8>>,
    pending_msg_id: Option<String>,
    standard_definitions_toml: HashMap<String, String>,
    deposit_to_post: Option<bool>,
    password: Option<String>,
    state: tauri::State<'_, AppState>,
) -> Result<RejectDelayedBundleResult, FrontendError> {
    let res = reject_and_return_delayed_bundle_impl(
        Some(&app),
        bundle_data,
        pending_msg_id,
        standard_definitions_toml,
        deposit_to_post,
        password,
        &state,
    )
    .await?;
    if res.return_bundle.is_some() {
        crate::services::backup_service::mark_critical_backup_pending_in_state(&state);
    }
    Ok(res)
}

#[tauri::command]
pub fn get_transaction_history(
    state: tauri::State<AppState>,
) -> Result<Vec<TransactionRecord>, FrontendError> {
    get_transaction_history_impl(&state)
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn prepare_transfer_plan(
    app: tauri::AppHandle,
    target_amount: String,
    standard_uuid_filter: Option<String>,
    recipient_id: String,
    is_test_voucher: Option<bool>,
    recipient_geo: Option<Vec<String>>,
    ephemeral_wot_list: Option<String>,
    standard_definitions_toml: Option<HashMap<String, String>>,
    state: tauri::State<AppState>,
) -> Result<FrontendTransferPlan, FrontendError> {
    prepare_transfer_plan_impl(
        Some(&app),
        target_amount,
        standard_uuid_filter,
        recipient_id,
        is_test_voucher,
        recipient_geo,
        ephemeral_wot_list,
        standard_definitions_toml,
        &state,
    )
}
