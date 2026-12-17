use std::sync::{Arc, Mutex};

use crate::models::FrontendError;
use crate::services::local_peer::{
    connect_and_exchange_with_builder, discover_lan_peers_core, start_host_session_core,
    start_host_session_with_handler, DiscoveredLocalPeerDto, HostExchangeHandler,
    LocalPeerHostSessionDto, LocalPeerSyncSummaryDto, LocalPeerTransferItemDto,
};
use crate::services::local_peer_sync::{
    apply_incoming_sync_items_impl, build_sync_items_for_peer_impl, LocalPeerSyncExchangeResultDto,
    LocalPeerSyncOptionsDto,
};
use crate::state::RequiredAccess;
use crate::AppState;
use human_money_core::app_service::AppService;
use humoco_market::local_peer::PeerTransferItem;
use tauri::Manager;

fn extract_unlocked_peer_identity(
    service: &AppService,
    custom_label: Option<&str>,
) -> Result<(String, ed25519_dalek::SigningKey, String), FrontendError> {
    service
        .with_wallet_and_identity(|wallet, identity| {
            let did = identity.user_id.clone();
            let sk = identity.signing_key.clone();
            let label = custom_label
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
                .unwrap_or_else(|| {
                    let fp = crate::models::FrontendUserProfile::from_user_profile(
                        &wallet.profile,
                        Some(&did),
                    );
                    let full = [fp.first_name.as_deref(), fp.last_name.as_deref()]
                        .into_iter()
                        .flatten()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .collect::<Vec<_>>()
                        .join(" ");
                    if !full.is_empty() {
                        full
                    } else if let Some(org) = fp
                        .organization
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        org.to_string()
                    } else {
                        "HuMoCo".to_string()
                    }
                });
            (did, sk, label)
        })
        .map_err(FrontendError::from)
}

#[tauri::command]
pub async fn start_local_peer_session(
    reply_items: Option<Vec<LocalPeerTransferItemDto>>,
    label: Option<String>,
    sync_options: Option<LocalPeerSyncOptionsDto>,
    password: Option<String>,
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<LocalPeerHostSessionDto, FrontendError> {
    let ((did, sk, resolved_label), resolved_pw) = {
        let (service, resolved_pw) =
            state.authorize_and_lock_secret(RequiredAccess::DailyPay, password.as_deref())?;
        (
            extract_unlocked_peer_identity(&service, label.as_deref())?,
            resolved_pw,
        )
    };

    state.stop_local_peer_host();
    let handle = if let Some(raw_reply) = reply_items {
        let items: Vec<PeerTransferItem> = raw_reply.into_iter().map(Into::into).collect();
        start_host_session_core(did, sk, resolved_label, items, false)
            .await
            .map_err(FrontendError::from)?
    } else {
        let opts = sync_options.unwrap_or_default();
        let app_handle = app.clone();
        let host_pw = resolved_pw;
        let handler: HostExchangeHandler = Arc::new(move |peer_did, incoming| {
            let state_ref = app_handle.state::<AppState>();
            let (reply, mut sum) = build_sync_items_for_peer_impl(
                &state_ref,
                peer_did,
                &opts,
                host_pw.as_deref().map(String::as_str),
            )
            .map_err(|e| e.message)?;
            sum = apply_incoming_sync_items_impl(
                &state_ref,
                peer_did,
                incoming,
                sum,
                host_pw.as_deref().map(String::as_str),
            )
            .map_err(|e| e.message)?;
            Ok((reply, Some(sum)))
        });
        start_host_session_with_handler(did, sk, resolved_label, vec![], false, Some(handler))
            .await
            .map_err(FrontendError::from)?
    };

    let snapshot = handle.snapshot();
    let mut guard = state
        .local_peer_host
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    *guard = Some(handle);
    Ok(snapshot)
}

#[tauri::command]
pub fn stop_local_peer_session(state: tauri::State<'_, AppState>) {
    state.stop_local_peer_host();
}

#[tauri::command]
pub fn get_local_peer_session_status(
    state: tauri::State<'_, AppState>,
) -> Result<Option<LocalPeerHostSessionDto>, FrontendError> {
    state.authorize(RequiredAccess::Unlocked, None)?;
    let guard = state
        .local_peer_host
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    Ok(guard.as_ref().map(|h| h.snapshot()))
}

#[tauri::command]
pub async fn discover_local_peers(
    timeout_ms: Option<u64>,
    state: tauri::State<'_, AppState>,
) -> Result<Vec<DiscoveredLocalPeerDto>, FrontendError> {
    state.authorize(RequiredAccess::Unlocked, None)?;
    let ignore_sid = {
        let guard = state
            .local_peer_host
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard.as_ref().map(|h| h.session_id.clone())
    };
    discover_lan_peers_core(timeout_ms.unwrap_or(1_800), ignore_sid.as_deref())
        .await
        .map_err(FrontendError::from)
}

#[tauri::command]
pub async fn sync_with_local_peer(
    connect_uri: String,
    sync_options: Option<LocalPeerSyncOptionsDto>,
    password: Option<String>,
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<LocalPeerSyncExchangeResultDto, FrontendError> {
    let ((did, sk, label), resolved_pw) = {
        let (service, resolved_pw) =
            state.authorize_and_lock_secret(RequiredAccess::DailyPay, password.as_deref())?;
        (extract_unlocked_peer_identity(&service, None)?, resolved_pw)
    };
    let opts = sync_options.unwrap_or_default();
    let summary_slot: Arc<Mutex<Option<LocalPeerSyncSummaryDto>>> = Arc::new(Mutex::new(None));
    let slot_clone = Arc::clone(&summary_slot);
    let app_handle = app.clone();
    let pw_clone = resolved_pw.clone();

    let exchange = connect_and_exchange_with_builder(
        &connect_uri,
        did,
        sk,
        label,
        move |verified_host_did| {
            let state_ref = app_handle.state::<AppState>();
            let (items, sum) = build_sync_items_for_peer_impl(
                &state_ref,
                verified_host_did,
                &opts,
                pw_clone.as_deref().map(String::as_str),
            )
            .map_err(|e| e.message)?;
            *slot_clone.lock().unwrap_or_else(|e| e.into_inner()) = Some(sum);
            Ok(items)
        },
        false,
    )
    .await
    .map_err(FrontendError::from)?;

    let seed = summary_slot
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
        .unwrap_or_default();
    let reply_items: Vec<PeerTransferItem> = exchange
        .received_items
        .iter()
        .cloned()
        .map(Into::into)
        .collect();
    let sync_summary = apply_incoming_sync_items_impl(
        &state,
        &exchange.peer_did,
        &reply_items,
        seed,
        resolved_pw.as_deref().map(String::as_str),
    )?;

    Ok(LocalPeerSyncExchangeResultDto {
        exchange,
        sync_summary,
    })
}
