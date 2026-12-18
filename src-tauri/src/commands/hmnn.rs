use crate::models::FrontendError;
use crate::services::hmnn_service::{self, FrontendHmnnCellSummary};
use crate::state::AppState;

/// Lists all joined HMNN v2+ cells in local `DeviceState`.
#[tauri::command]
pub fn list_hmnn_cells(
    state: tauri::State<AppState>,
) -> Result<Vec<FrontendHmnnCellSummary>, FrontendError> {
    hmnn_service::list_hmnn_cells_impl(&state)
}

/// Joins an HMNN v2+ cell via 1-scan `humoco://cell?...` deep link / QR code.
#[tauri::command]
pub async fn join_hmnn_cell(
    uri: String,
    password: Option<String>,
    state: tauri::State<'_, AppState>,
) -> Result<FrontendHmnnCellSummary, FrontendError> {
    hmnn_service::join_hmnn_cell_impl(uri, password, &state).await
}

/// Refreshes account quota & silently renews server-pinned roaming failover passes.
#[tauri::command]
pub async fn refresh_hmnn_cell(
    network_id_hex: String,
    password: Option<String>,
    state: tauri::State<'_, AppState>,
) -> Result<FrontendHmnnCellSummary, FrontendError> {
    hmnn_service::refresh_hmnn_cell_impl(network_id_hex, password, &state).await
}

/// Switches primary issuer server inside a joined cell ("Anbieter wechseln").
#[tauri::command]
pub fn switch_hmnn_primary_issuer(
    network_id_hex: String,
    new_server_id: u16,
    password: Option<String>,
    state: tauri::State<AppState>,
) -> Result<FrontendHmnnCellSummary, FrontendError> {
    hmnn_service::switch_hmnn_primary_issuer_impl(
        network_id_hex,
        new_server_id,
        password,
        &state,
    )
}

/// Removes a joined HMNN cell profile from local `DeviceState`.
#[tauri::command]
pub fn remove_hmnn_cell(
    network_id_hex: String,
    password: Option<String>,
    state: tauri::State<AppState>,
) -> Result<(), FrontendError> {
    hmnn_service::remove_hmnn_cell_impl(network_id_hex, password, &state)
}
