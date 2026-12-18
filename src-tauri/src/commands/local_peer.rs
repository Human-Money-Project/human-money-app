use std::sync::{Arc, Mutex};

use crate::models::FrontendError;
use crate::services::local_peer::{
    connect_and_exchange_with_builder, start_host_session, HostExchangeHandler, HostSessionMode,
    LocalPeerHostSessionDto, LocalPeerSyncSummaryDto,
};
use crate::services::local_peer_sync::{
    apply_incoming_sync_items_impl, build_sync_items_for_peer_impl, LocalPeerSyncExchangeResultDto,
    LocalPeerSyncOptionsDto,
};
use crate::state::{
    canonicalize_did, load_outgoing_bundles, load_store_or_default, RequiredAccess,
    STORE_TRANSACTION_HISTORY,
};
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

fn load_recipient_bound_transfer_item(
    service: &mut AppService,
    bundle_id: &str,
    pw: Option<&str>,
) -> Result<(String, PeerTransferItem), FrontendError> {
    let bid = bundle_id.trim();
    if bid.is_empty() {
        return Err(FrontendError::from(
            "Transfer bundleId must not be empty".to_string(),
        ));
    }
    let outgoing = load_outgoing_bundles(service, pw)?;
    let stored = outgoing
        .bundles
        .get(bid)
        .ok_or_else(|| FrontendError::from("Outgoing transfer bundle not found".to_string()))?;
    if stored.bundle_bytes.is_empty() {
        return Err(FrontendError::from(
            "Outgoing transfer bundle is empty".to_string(),
        ));
    }
    let mut recipient_raw = stored.recipient_id.trim().to_string();
    if recipient_raw.is_empty() {
        let history = load_store_or_default(service, STORE_TRANSACTION_HISTORY, pw)
            .map_err(FrontendError::from)?;
        if let Some(rec) = history.iter().find(|r| r.bundle_id == bid) {
            recipient_raw = rec.recipient_id.trim().to_string();
        }
    }
    let recipient_can = canonicalize_did(&recipient_raw).map_err(|e| {
        FrontendError::from(format!("Invalid recipient DID for outgoing bundle: {e}"))
    })?;
    let short_id: String = bid
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(8)
        .collect();
    let filename = if short_id.is_empty() {
        "payment.transfer".to_string()
    } else {
        format!("payment_{short_id}.transfer")
    };
    Ok((
        recipient_can,
        PeerTransferItem {
            filename,
            kind: "transfer".to_string(),
            bytes: stored.bundle_bytes.clone(),
        },
    ))
}

#[tauri::command]
pub async fn start_local_peer_session(
    bundle_id: Option<String>,
    label: Option<String>,
    sync_options: Option<LocalPeerSyncOptionsDto>,
    password: Option<String>,
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<LocalPeerHostSessionDto, FrontendError> {
    let (start_gen, (did, sk, resolved_label), resolved_pw, transfer_handover) = {
        let (mut service, resolved_pw) =
            state.authorize_and_lock_secret(RequiredAccess::DailyPay, password.as_deref())?;
        let start_gen = state.current_session_generation();
        let pw = resolved_pw.as_deref().map(String::as_str);
        let identity = extract_unlocked_peer_identity(&service, label.as_deref())?;
        let transfer_handover = match bundle_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(bid) => Some(load_recipient_bound_transfer_item(&mut service, bid, pw)?),
            None => None,
        };
        (start_gen, identity, resolved_pw, transfer_handover)
    };

    state.stop_local_peer_host();
    let mode = if let Some((recipient_can, item)) = transfer_handover {
        HostSessionMode::StaticReply {
            expected_peer_did: Some(recipient_can),
            items: vec![item],
        }
    } else {
        let opts = sync_options.unwrap_or_default();
        let app_handle = app.clone();
        let host_pw = resolved_pw;
        let handler: HostExchangeHandler = Arc::new(move |peer_did, incoming| {
            let state_ref = app_handle.state::<AppState>();
            if !state_ref.is_generation_current(start_gen) {
                return Err("Session changed or locked".to_string());
            }
            let (reply, mut sum) = build_sync_items_for_peer_impl(
                &state_ref,
                peer_did,
                &opts,
                host_pw.as_deref().map(String::as_str),
            )
            .map_err(|e| e.message)?;
            if !state_ref.is_generation_current(start_gen) {
                return Err("Session changed or locked".to_string());
            }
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
        HostSessionMode::SyncHandler(handler)
    };

    let handle = start_host_session(did, sk, resolved_label, mode, false)
        .await
        .map_err(FrontendError::from)?;

    let snapshot = handle.snapshot();
    let mut guard = state
        .local_peer_host
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if !state.is_generation_current(start_gen) {
        handle.stop();
        return Err(FrontendError::from(human_money_core::Error::WalletLocked));
    }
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
pub async fn sync_with_local_peer(
    connect_uri: String,
    sync_options: Option<LocalPeerSyncOptionsDto>,
    password: Option<String>,
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<LocalPeerSyncExchangeResultDto, FrontendError> {
    let (start_gen, (did, sk, label), resolved_pw) = {
        let (service, resolved_pw) =
            state.authorize_and_lock_secret(RequiredAccess::DailyPay, password.as_deref())?;
        let start_gen = state.current_session_generation();
        (
            start_gen,
            extract_unlocked_peer_identity(&service, None)?,
            resolved_pw,
        )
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
            if !state_ref.is_generation_current(start_gen) {
                return Err("Session changed or locked".to_string());
            }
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

    if !state.is_generation_current(start_gen) {
        return Err(FrontendError::from(human_money_core::Error::WalletLocked));
    }

    let seed = summary_slot
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
        .unwrap_or_default();
    let sync_summary = apply_incoming_sync_items_impl(
        &state,
        &exchange.peer_did,
        &exchange.received_items,
        seed,
        resolved_pw.as_deref().map(String::as_str),
    )?;

    Ok(LocalPeerSyncExchangeResultDto {
        exchange,
        sync_summary,
    })
}
