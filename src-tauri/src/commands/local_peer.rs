use crate::models::FrontendError;
use crate::services::local_peer::{
    connect_and_exchange_core, discover_lan_peers_core, start_host_session_core,
    DiscoveredLocalPeerDto, LocalPeerExchangeResultDto, LocalPeerHostSessionDto,
    LocalPeerTransferItemDto,
};
use crate::state::RequiredAccess;
use crate::AppState;
use human_money_core::app_service::AppService;
use humoco_market::local_peer::PeerTransferItem;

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
    state: tauri::State<'_, AppState>,
) -> Result<LocalPeerHostSessionDto, FrontendError> {
    let (did, sk, resolved_label) = {
        let service = state.authorize_and_lock(RequiredAccess::Unlocked, None)?;
        extract_unlocked_peer_identity(&service, label.as_deref())?
    };
    let items: Vec<PeerTransferItem> = reply_items
        .unwrap_or_default()
        .into_iter()
        .map(Into::into)
        .collect();

    state.stop_local_peer_host();
    let handle = start_host_session_core(did, sk, resolved_label, items, false)
        .await
        .map_err(FrontendError::from)?;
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
pub async fn connect_local_peer_and_exchange(
    connect_uri: String,
    outgoing_items: Vec<LocalPeerTransferItemDto>,
    state: tauri::State<'_, AppState>,
) -> Result<LocalPeerExchangeResultDto, FrontendError> {
    let (did, sk, label) = {
        let service = state.authorize_and_lock(RequiredAccess::Unlocked, None)?;
        extract_unlocked_peer_identity(&service, None)?
    };
    let items: Vec<PeerTransferItem> = outgoing_items.into_iter().map(Into::into).collect();
    connect_and_exchange_core(&connect_uri, did, sk, label, items, false)
        .await
        .map_err(FrontendError::from)
}
