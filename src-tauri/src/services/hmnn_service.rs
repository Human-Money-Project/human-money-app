use std::time::Duration;

use chrono::{DateTime, Datelike, Utc};
use ed25519_dalek::SigningKey;
use human_money_core::humoco_proto::hmnn::http_wire::{
    AnchorLocksResponse, BatchLockOutcome, HmnnErrorBody, LockBatchItem, OnboardingResponse,
    RoamingMintRequest, RoamingMintResponse, StampChallengeResponse, StampClaimRequest,
    StampClaimResponse, StampIssueResponse, StampQuotaRequest, StampQuotaResponse,
};
use human_money_core::humoco_proto::hmnn::{
    epoch_month_of_utc_secs, CommitQc, LockBatchRequest, LockBatchResponse, RoamingDebitReceipt,
    StampAttachment, StampAuth, StampPurpose, ROAMING_PURPOSE_BOTH, ROUTE_LOCK_QUORUM,
};
use human_money_core::models::seal::{LocalSealRecord, RemoteSealClassification, SyncStatus};
use human_money_core::services::hmnn_client::{
    build_stamp_challenge_request, finalize_blind_stamp_response, parse_cell_join_uri,
    prepare_blind_stamp_issue_request, verify_and_extract_roaming_passes,
    verify_onboarding_response, HmnnCellAccount, HmnnDeviceState, HmnnIssuerEndpoint,
    OrderedIssuerCandidate, StoredRoamingPass,
};
use human_money_core::services::wallet_state_anchor::{
    build_genesis_state_anchor_entry, build_next_epoch_probe_params, build_next_state_anchor_entry,
    build_state_anchor_params, payload_from_seal, seed_recovery_candidate_anchors,
    select_grid_retain_until_quarter, should_pre_allocate_next_anchor,
    verify_and_classify_anchor_response, ActiveHmnnStateAnchor, HmnnStateAnchorOutcome,
    NextAnchorPointer, WalletStateAnchorState, WALLET_STATE_INITIAL_ALLOWANCE,
};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use tauri::Emitter;
use zeroize::Zeroize;

use crate::models::FrontendError;
use crate::state::{
    load_store_or_default, save_store, AppState, RequiredAccess, STORE_HMNN_CELL_STATE,
    STORE_HMNN_STATE_ANCHOR,
};

const ROUND1_CHALLENGE_TIMEOUT_MS: u64 = 500;
const ROUND2_ISSUE_TIMEOUT_MS: u64 = 4_500;
const LOCK_HEDGE_DELAY_MS: u64 = 400;
const LOCK_REQUEST_TIMEOUT_MS: u64 = 4_500;
const ONBOARDING_HTTP_TIMEOUT_MS: u64 = 4_500;
const MAX_HMNN_RESPONSE_BYTES: usize = 1024 * 1024;
const MAX_HMNN_ERROR_BODY_BYTES: usize = 4 * 1024;

/// Frontend DTO summarizing one authorized Stamp Issuer inside an HMNN cell (`WP-4.2`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FrontendHmnnIssuerOption {
    pub server_id: u16,
    pub issuer_url: String,
    pub topup_url: Option<String>,
    pub register_url: Option<String>,
    pub is_primary: bool,
    pub roaming_remaining_units: u32,
}

/// Frontend DTO summarizing one joined HMNN v2+ cell account (`WP-4.2`).
///
/// Displays overall `"totalAvailableUnits"` ("Verfügbar") as top-level metric while keeping
/// escrowed roaming pass reserves quiet unless the user inspects backup server details.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FrontendHmnnCellSummary {
    pub network_id_hex: String,
    pub cell_name: String,
    pub cell_tier: u8,
    pub primary_server_id: u16,
    pub total_available_units: u64,
    pub initial_granted_units: u64,
    pub escrowed_units: u64,
    pub overdraft_debt_units: u64,
    pub low_balance_warning: bool,
    pub active_roaming_pass_count: usize,
    pub notary_count: usize,
    pub cert_valid_until_month: u16,
    pub primary_topup_url: Option<String>,
    pub primary_register_url: Option<String>,
    pub issuers: Vec<FrontendHmnnIssuerOption>,
    pub last_quota_refresh_utc: u64,
}

/// Result of attempting blind-stamp acquisition with silent `#1 -> #2 -> #3` failover.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HmnnStampFailoverOutcome {
    Acquired {
        attachment: StampAttachment,
        used_server_id: u16,
        via_roaming: bool,
    },
    /// Offline-first degradation: caller may still settle in Offline Yellow without losing coins.
    OfflineYellow { reason: String },
}

/// Result of submitting an HMNN `LockBatchRequest` with `400 ms` parallel notary hedging.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HmnnLockHedgeOutcome {
    Committed {
        response: LockBatchResponse,
        notary_url: String,
    },
    /// All notaries unavailable or timed out: payment degrades cleanly to Offline Yellow.
    OfflineYellow { reason: String },
}

fn load_hmnn_state_with_service(
    service: &mut human_money_core::app_service::AppService,
    password: Option<&str>,
) -> Result<HmnnDeviceState, FrontendError> {
    load_store_or_default(service, STORE_HMNN_CELL_STATE, password).map_err(FrontendError::from)
}

fn save_hmnn_state_with_service(
    service: &mut human_money_core::app_service::AppService,
    state_val: &HmnnDeviceState,
    password: Option<&str>,
) -> Result<(), FrontendError> {
    save_store(service, STORE_HMNN_CELL_STATE, state_val, password).map_err(FrontendError::from)
}

fn summarize_cell(cell: &HmnnCellAccount) -> FrontendHmnnCellSummary {
    let primary_ep = cell.primary_issuer();
    let issuers = cell
        .issuers
        .iter()
        .map(|ep| {
            let roaming_remaining_units = cell
                .roaming_passes
                .iter()
                .filter(|rp| !rp.voided && rp.pass.target_server_id == ep.server_id)
                .map(StoredRoamingPass::remaining_units)
                .sum();
            FrontendHmnnIssuerOption {
                server_id: ep.server_id,
                issuer_url: ep.issuer_url.clone(),
                topup_url: ep.topup_url.clone(),
                register_url: ep.register_url.clone(),
                is_primary: ep.server_id == cell.primary_server_id,
                roaming_remaining_units,
            }
        })
        .collect();
    let active_roaming_pass_count = cell
        .roaming_passes
        .iter()
        .filter(|rp| !rp.voided && rp.remaining_units() > 0)
        .count();
    FrontendHmnnCellSummary {
        network_id_hex: hex::encode(cell.network_id),
        cell_name: cell.cell_name.clone(),
        cell_tier: cell.cell_tier,
        primary_server_id: cell.primary_server_id,
        total_available_units: cell.total_available_units,
        initial_granted_units: cell.initial_granted_units,
        escrowed_units: cell.escrowed_units,
        overdraft_debt_units: cell.overdraft_debt_units,
        low_balance_warning: cell.low_balance_warning(),
        active_roaming_pass_count,
        notary_count: cell.notary_urls.len(),
        cert_valid_until_month: cell.cert_valid_until_month,
        primary_topup_url: primary_ep.and_then(|ep| ep.topup_url.clone()),
        primary_register_url: primary_ep.and_then(|ep| ep.register_url.clone()),
        issuers,
        last_quota_refresh_utc: cell.last_quota_refresh_utc,
    }
}

fn decode_network_id_hex(raw: &str) -> Result<[u8; 32], FrontendError> {
    let bytes = hex::decode(raw.trim())
        .map_err(|e| FrontendError::from(format!("Invalid network_id hex: {e}")))?;
    let arr: [u8; 32] = bytes.try_into().map_err(|_| {
        FrontendError::from("network_id must be 32 bytes (64 hex chars)".to_string())
    })?;
    Ok(arr)
}

struct ZeroizingHolderPairs(Vec<([u8; 32], [u8; 32])>);

impl Drop for ZeroizingHolderPairs {
    fn drop(&mut self) {
        for (sk_bytes, _) in &mut self.0 {
            sk_bytes.zeroize();
        }
    }
}

fn generate_holder_pairs(count: usize) -> (ZeroizingHolderPairs, Vec<[u8; 32]>) {
    let mut pairs = Vec::with_capacity(count);
    let mut pubs = Vec::with_capacity(count);
    for _ in 0..count {
        let (sk_bytes, pk_bytes) = random_holder_key();
        pubs.push(pk_bytes);
        pairs.push((sk_bytes, pk_bytes));
    }
    (ZeroizingHolderPairs(pairs), pubs)
}

fn utc_renew_month(now_utc_secs: u64) -> Result<u16, FrontendError> {
    let cur_month = epoch_month_of_utc_secs(now_utc_secs)
        .map_err(|e| FrontendError::from(format!("Invalid UTC epoch month: {e}")))?;
    let day = DateTime::<Utc>::from_timestamp(now_utc_secs as i64, 0)
        .map(|dt| dt.day())
        .unwrap_or(1);
    Ok(if day >= 25 {
        cur_month.saturating_add(1)
    } else {
        cur_month
    })
}

fn random_holder_key() -> ([u8; 32], [u8; 32]) {
    let mut seed = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut seed);
    let sk = SigningKey::from_bytes(&seed);
    let pk = sk.verifying_key().to_bytes();
    (seed, pk)
}

/// Lists all joined HMNN v2+ cells stored in `DeviceState`.
pub(crate) fn list_hmnn_cells_impl(
    state: &AppState,
) -> Result<Vec<FrontendHmnnCellSummary>, FrontendError> {
    let mut service = state.authorize_and_lock(RequiredAccess::Unlocked, None)?;
    let device_state = load_hmnn_state_with_service(&mut service, None)?;
    Ok(device_state.cells.iter().map(summarize_cell).collect())
}

/// Performs 1-scan/1-paste `humoco://cell?...` onboarding (`GET /v1/onboarding` verified
/// against `network_id` & `root_stamp_pub` + optional `POST /v1/stamp/claim`) and persists to
/// encrypted `STORE_HMNN_CELL_STATE`.
pub(crate) async fn join_hmnn_cell_impl(
    uri: String,
    password: Option<String>,
    state: &AppState,
) -> Result<FrontendHmnnCellSummary, FrontendError> {
    // Enforce Full session and pin its generation before running onboarding I/O.
    let auth = state.authorize_session(RequiredAccess::Full, password.as_deref())?;
    let session = auth.token.clone();

    let normalized_uri = humoco_market::normalize_share_link(&uri)
        .filter(|u| u.to_ascii_lowercase().starts_with("humoco://cell?"))
        .unwrap_or(uri);
    let parsed = parse_cell_join_uri(&normalized_uri).map_err(FrontendError::from)?;
    crate::sync_client::validate_sync_url(&parsed.bootstrap_url)
        .map_err(|e| FrontendError::from(e.to_string()))?;
    let now_utc_secs = Utc::now().timestamp().max(0) as u64;
    let client = crate::sync_client::create_hardened_http_client(Duration::from_millis(
        ONBOARDING_HTTP_TIMEOUT_MS,
    ));

    let onboarding_url = format!("{}/v1/onboarding", parsed.bootstrap_url);
    let resp = client
        .get(&onboarding_url)
        .send()
        .await
        .map_err(|e| FrontendError::from(format!("Onboarding GET failed: {e}")))?;
    if !resp.status().is_success() {
        return Err(FrontendError::from(format!(
            "Onboarding endpoint returned HTTP {}",
            resp.status()
        )));
    }
    let onboarding: OnboardingResponse = crate::sync_client::read_response_json_bounded(
        resp,
        MAX_HMNN_RESPONSE_BYTES,
        "GET /v1/onboarding",
        "Invalid OnboardingResponse JSON",
    )
    .await
    .map_err(|e| FrontendError::from(e.to_string()))?;
    let verified = verify_onboarding_response(&parsed.network_id, &onboarding, now_utc_secs)
        .map_err(FrontendError::from)?;

    let issuers: Vec<HmnnIssuerEndpoint> = verified
        .manifest
        .stamp_issuers
        .iter()
        .map(HmnnIssuerEndpoint::from)
        .collect();
    for ep in &issuers {
        crate::sync_client::validate_sync_url(&ep.issuer_url)
            .map_err(|e| FrontendError::from(format!("Invalid issuer URL: {e}")))?;
    }
    for op in &verified.active_roster.operators {
        crate::sync_client::validate_sync_url(&op.base_url)
            .map_err(|e| FrontendError::from(format!("Invalid notary URL: {e}")))?;
    }
    let primary_server_id = parsed
        .preferred_server_id
        .filter(|sid| issuers.iter().any(|ep| ep.server_id == *sid))
        .unwrap_or_else(|| issuers.first().map(|ep| ep.server_id).unwrap_or(1));
    let primary_issuer_url = issuers
        .iter()
        .find(|ep| ep.server_id == primary_server_id)
        .map(|ep| ep.issuer_url.clone())
        .ok_or_else(|| FrontendError::from("No primary stamp issuer in manifest".to_string()))?;

    let mut auth_token = String::new();
    let mut initial_units = 0u64;
    let mut total_available = 0u64;
    let mut escrowed_units = 0u64;
    let mut roaming_passes: Vec<StoredRoamingPass> = Vec::new();
    let mut cert_valid_until_month = epoch_month_of_utc_secs(now_utc_secs).unwrap_or(0);
    let has_claim_code = parsed
        .claim_code
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty());

    if let Some(claim_code) = parsed
        .claim_code
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        let secondary_targets: Vec<u16> = issuers
            .iter()
            .filter(|ep| ep.server_id != primary_server_id)
            .take(2)
            .map(|ep| ep.server_id)
            .collect();
        let (holder_pairs, holder_pubs) = generate_holder_pairs(secondary_targets.len());

        let claim_url = format!(
            "{}/v1/stamp/claim",
            primary_issuer_url.trim_end_matches('/')
        );
        let claim_resp = client
            .post(&claim_url)
            .json(&StampClaimRequest {
                claim_code: claim_code.trim().to_string(),
                roaming_targets: secondary_targets,
                holder_pubs,
            })
            .send()
            .await
            .map_err(|e| FrontendError::from(format!("Invite claim failed: {e}")))?;
        if !claim_resp.status().is_success() {
            let status = claim_resp.status();
            let err_bytes = crate::sync_client::read_response_bytes_bounded(
                claim_resp,
                MAX_HMNN_ERROR_BODY_BYTES,
                "POST /v1/stamp/claim error",
            )
            .await
            .unwrap_or_default();
            let err_txt = String::from_utf8_lossy(&err_bytes);
            return Err(FrontendError::from(format!(
                "Invite claim rejected (HTTP {status}): {err_txt}"
            )));
        }
        let claimed: StampClaimResponse = crate::sync_client::read_response_json_bounded(
            claim_resp,
            MAX_HMNN_RESPONSE_BYTES,
            "POST /v1/stamp/claim",
            "Invalid StampClaimResponse JSON",
        )
        .await
        .map_err(|e| FrontendError::from(e.to_string()))?;
        auth_token = claimed.auth_token;
        initial_units = claimed.initial_units;
        total_available = claimed.initial_units;
        escrowed_units = claimed.escrowed_units;
        let extracted = verify_and_extract_roaming_passes(
            claimed.origin_roam_cert_hex.as_deref(),
            &claimed.roaming_passes,
            &holder_pairs.0,
            &verified.active_roster.root_stamp_pub,
            verified.active_roster.prev_root_stamp_pub,
            &verified.network_id,
            primary_server_id,
        )
        .map_err(FrontendError::from)?;
        drop(holder_pairs);
        for rp in extracted {
            if rp.pass.valid_until_month > cert_valid_until_month {
                cert_valid_until_month = rp.pass.valid_until_month;
            }
            roaming_passes.push(rp);
        }
    }

    let notary_urls = verified
        .active_roster
        .operators
        .iter()
        .map(|op| op.base_url.clone())
        .collect();
    let cell_name = parsed
        .cell_name_hint
        .or_else(|| {
            if verified.genesis.cell_name.trim().is_empty() {
                None
            } else {
                Some(verified.genesis.cell_name.clone())
            }
        })
        .unwrap_or_else(|| hex::encode(&verified.network_id[..4]));

    let mut account = HmnnCellAccount {
        network_id: verified.network_id,
        cell_name,
        cell_tier: verified.manifest.cell_tier,
        root_stamp_pub: verified.active_roster.root_stamp_pub,
        prev_root_stamp_pub: verified.active_roster.prev_root_stamp_pub,
        notary_urls,
        primary_server_id,
        issuers,
        auth_token,
        initial_granted_units: initial_units,
        total_available_units: total_available,
        escrowed_units,
        overdraft_debt_units: 0,
        cert_valid_until_month,
        roaming_passes,
        pending_retry: None,
        active_roster: Some(verified.active_roster),
        joined_at_utc: now_utc_secs,
        last_quota_refresh_utc: now_utc_secs,
    };

    state.with_session_required(
        &session,
        "Wallet session changed while joining HMNN cell",
        |service| {
            let mut device_state = load_hmnn_state_with_service(service, auth.pw())?;
            if !has_claim_code {
                if let Some(existing) = device_state
                    .cells
                    .iter()
                    .find(|c| c.network_id == account.network_id)
                {
                    if !existing.auth_token.trim().is_empty() {
                        account.auth_token = existing.auth_token.clone();
                        account.initial_granted_units = existing.initial_granted_units;
                        account.total_available_units = existing.total_available_units;
                        account.escrowed_units = existing.escrowed_units;
                        account.overdraft_debt_units = existing.overdraft_debt_units;
                        account.cert_valid_until_month = existing.cert_valid_until_month;
                        account.roaming_passes = existing.roaming_passes.clone();
                        account.joined_at_utc = existing.joined_at_utc;
                        account.last_quota_refresh_utc = existing.last_quota_refresh_utc;
                    }
                }
            }
            let summary = summarize_cell(&account);
            device_state
                .cells
                .retain(|c| c.network_id != account.network_id);
            device_state.cells.push(account);
            save_hmnn_state_with_service(service, &device_state, auth.pw())?;
            Ok(summary)
        },
    )
}

/// Refreshes quota & silently renews server-pinned failover `RoamingPass`es from `POST /v1/stamp/quota`.
pub(crate) async fn refresh_hmnn_cell_impl(
    network_id_hex: String,
    password: Option<String>,
    state: &AppState,
) -> Result<FrontendHmnnCellSummary, FrontendError> {
    let now_utc_secs = Utc::now().timestamp().max(0) as u64;
    refresh_hmnn_cell_at(network_id_hex, password, state, now_utc_secs).await
}

async fn refresh_hmnn_cell_at(
    network_id_hex: String,
    password: Option<String>,
    state: &AppState,
    now_utc_secs: u64,
) -> Result<FrontendHmnnCellSummary, FrontendError> {
    let target_net = decode_network_id_hex(&network_id_hex)?;
    let cur_month = epoch_month_of_utc_secs(now_utc_secs)
        .map_err(|e| FrontendError::from(format!("Invalid UTC epoch month: {e}")))?;
    let renew_month = utc_renew_month(now_utc_secs)?;
    let auth = state.authorize_session(RequiredAccess::Unlocked, password.as_deref())?;
    let session = auth.token.clone();
    let (primary_url, auth_token, secondary_targets) = state.with_session_required(
        &session,
        "Wallet session changed while reading HMNN cell",
        |service| {
            let device_state = load_hmnn_state_with_service(service, auth.pw())?;
            let cell = device_state
                .cells
                .iter()
                .find(|c| c.network_id == target_net)
                .ok_or_else(|| FrontendError::from("HMNN cell not found in wallet".to_string()))?;
            let primary_url = cell
                .primary_issuer()
                .map(|e| e.issuer_url.clone())
                .ok_or_else(|| FrontendError::from("HMNN cell has no stamp issuer".to_string()))?;
            let targets: Vec<u16> = cell
                .issuers
                .iter()
                .filter(|e| e.server_id != cell.primary_server_id)
                .filter(|e| {
                    !cell.roaming_passes.iter().any(|rp| {
                        !rp.voided
                            && rp.pass.target_server_id == e.server_id
                            && rp.pass.valid_from_month <= renew_month
                            && renew_month <= rp.pass.valid_until_month
                            && rp.remaining_units() > 0
                    })
                })
                .take(2)
                .map(|e| e.server_id)
                .collect();
            Ok((primary_url, cell.auth_token.clone(), targets))
        },
    )?;

    if auth_token.trim().is_empty() {
        return state.with_session_required(
            &session,
            "Wallet session changed while reading HMNN cell",
            |service| {
                let device_state = load_hmnn_state_with_service(service, auth.pw())?;
                let cell = device_state
                    .cells
                    .iter()
                    .find(|c| c.network_id == target_net)
                    .ok_or_else(|| {
                        FrontendError::from("HMNN cell not found in wallet".to_string())
                    })?;
                Ok(summarize_cell(cell))
            },
        );
    }

    crate::sync_client::validate_sync_url(&primary_url)
        .map_err(|e| FrontendError::from(format!("Invalid issuer URL: {e}")))?;
    let (holder_pairs, holder_pubs) = generate_holder_pairs(secondary_targets.len());

    let client = crate::sync_client::create_hardened_http_client(Duration::from_millis(
        ONBOARDING_HTTP_TIMEOUT_MS,
    ));
    let url = format!("{}/v1/stamp/quota", primary_url.trim_end_matches('/'));
    let resp = client
        .post(&url)
        .json(&StampQuotaRequest {
            auth_token,
            roaming_targets: secondary_targets,
            holder_pubs,
        })
        .send()
        .await
        .map_err(|e| FrontendError::from(format!("Quota refresh failed: {e}")))?;
    if !resp.status().is_success() {
        return Err(FrontendError::from(format!(
            "Quota refresh returned HTTP {}",
            resp.status()
        )));
    }
    let quota: StampQuotaResponse = crate::sync_client::read_response_json_bounded(
        resp,
        MAX_HMNN_RESPONSE_BYTES,
        "POST /v1/stamp/quota",
        "Invalid StampQuotaResponse JSON",
    )
    .await
    .map_err(|e| FrontendError::from(e.to_string()))?;

    state.with_session_required(
        &session,
        "Wallet session changed while refreshing HMNN cell quota",
        |service| {
            let mut device_state = load_hmnn_state_with_service(service, auth.pw())?;
            let cell = device_state
                .cells
                .iter_mut()
                .find(|c| c.network_id == target_net)
                .ok_or_else(|| FrontendError::from("HMNN cell not found in wallet".to_string()))?;

            let extracted = verify_and_extract_roaming_passes(
                quota.origin_roam_cert_hex.as_deref(),
                &quota.roaming_passes,
                &holder_pairs.0,
                &cell.root_stamp_pub,
                cell.prev_root_stamp_pub,
                &cell.network_id,
                cell.primary_server_id,
            )
            .map_err(FrontendError::from)?;
            drop(holder_pairs);

            cell.total_available_units = quota.total_available_units.max(0) as u64;
            cell.escrowed_units = quota.escrowed_units;
            cell.overdraft_debt_units = quota.overdraft_debt_units;
            cell.cert_valid_until_month = quota.cert_valid_until_month;
            cell.last_quota_refresh_utc = now_utc_secs;
            cell.roaming_passes
                .retain(|p| !p.voided && p.pass.valid_until_month >= cur_month);
            for rp in extracted {
                if !cell
                    .roaming_passes
                    .iter()
                    .any(|p| p.pass.pass_id == rp.pass.pass_id)
                {
                    cell.roaming_passes.push(rp);
                }
            }
            let summary = summarize_cell(cell);
            save_hmnn_state_with_service(service, &device_state, auth.pw())?;
            Ok(summary)
        },
    )
}

/// Switches primary issuer server cleanly when provider `#1` exits permanently (`WP-4.2`).
pub(crate) fn switch_hmnn_primary_issuer_impl(
    network_id_hex: String,
    new_server_id: u16,
    password: Option<String>,
    state: &AppState,
) -> Result<FrontendHmnnCellSummary, FrontendError> {
    let target_net = decode_network_id_hex(&network_id_hex)?;
    let mut service = state.authorize_and_lock(RequiredAccess::Full, password.as_deref())?;
    let mut device_state = load_hmnn_state_with_service(&mut service, password.as_deref())?;
    let cell = device_state
        .cells
        .iter_mut()
        .find(|c| c.network_id == target_net)
        .ok_or_else(|| FrontendError::from("HMNN cell not found in wallet".to_string()))?;
    cell.switch_primary_issuer(new_server_id)
        .map_err(FrontendError::from)?;
    let summary = summarize_cell(cell);
    save_hmnn_state_with_service(&mut service, &device_state, password.as_deref())?;
    Ok(summary)
}

/// Removes one joined HMNN cell profile from local `DeviceState`.
pub(crate) fn remove_hmnn_cell_impl(
    network_id_hex: String,
    password: Option<String>,
    state: &AppState,
) -> Result<(), FrontendError> {
    let target_net = decode_network_id_hex(&network_id_hex)?;
    let mut service = state.authorize_and_lock(RequiredAccess::Full, password.as_deref())?;
    let mut device_state = load_hmnn_state_with_service(&mut service, password.as_deref())?;
    device_state.cells.retain(|c| c.network_id != target_net);
    save_hmnn_state_with_service(&mut service, &device_state, password.as_deref())?;
    Ok(())
}

/// Acquires one blind `StampAttachment` across `ordered_issuer_candidates` (`#1 -> #2 -> #3`):
/// - Round 1 (`/challenge`): tight `500 ms` timeout so unreachable servers fail over quietly.
/// - `DelegationCert` is verified against `root_stamp_pub` BEFORE Round 2 debits quota.
/// - Round 2 (`/issue`): generous `4.5 s` timeout + `1x` idempotent `session_id` retry via
///   `PendingStampRetry`.
/// - On `409 roaming_seq_mismatch`: syncs local `last_debit_seq` / `last_cumulative_spent` and
///   retries cleanly with the authoritative next sequence number!
/// - If all issuers fail: degrades cleanly to [`HmnnStampFailoverOutcome::OfflineYellow`].
#[allow(clippy::too_many_arguments)]
pub(crate) async fn acquire_hmnn_stamp_with_failover_http(
    cell: &mut HmnnCellAccount,
    target_cell_id: &[u8; 32],
    bundle_root: &[u8; 32],
    purpose: StampPurpose,
    weight_class: u16,
    now_utc_secs: u64,
    r1_timeout: Duration,
    r2_timeout: Duration,
) -> HmnnStampFailoverOutcome {
    let epoch_month = match epoch_month_of_utc_secs(now_utc_secs) {
        Ok(m) => m,
        Err(e) => {
            return HmnnStampFailoverOutcome::OfflineYellow {
                reason: format!("invalid UTC epoch month: {e}"),
            };
        }
    };
    let candidates = cell.ordered_issuer_candidates(epoch_month, purpose, u32::from(weight_class));
    if candidates.is_empty() {
        return HmnnStampFailoverOutcome::OfflineYellow {
            reason: "no active HMNN issuer or roaming pass available".to_string(),
        };
    }

    let r1_client = crate::sync_client::create_hardened_http_client(r1_timeout);
    let r2_client = crate::sync_client::create_hardened_http_client(r2_timeout);

    let mut last_reason = String::from("all issuer candidates failed");
    for cand in candidates {
        let (server_id, base_url, pass_idx_opt, via_roaming) = match cand {
            OrderedIssuerCandidate::Primary {
                server_id,
                issuer_url,
            } => {
                if cell.auth_token.trim().is_empty() {
                    last_reason = "primary issuer missing auth token".to_string();
                    continue;
                }
                (server_id, issuer_url, None, false)
            }
            OrderedIssuerCandidate::Roaming {
                pass_index,
                server_id,
                issuer_url,
            } => (server_id, issuer_url, Some(pass_index), true),
        };

        let auth = match pass_idx_opt {
            None => StampAuth::AccountToken {
                auth_token: cell.auth_token.clone(),
            },
            Some(idx) => {
                let sp = &cell.roaming_passes[idx];
                StampAuth::RoamingPass {
                    origin_roam_cert_hex: sp.origin_roam_cert_hex.clone(),
                    pass: Box::new(sp.pass.clone()),
                    debit: None,
                }
            }
        };

        if crate::sync_client::validate_sync_url(&base_url).is_err() {
            last_reason = format!("issuer #{server_id} rejected by URL policy");
            continue;
        }
        let chal_req = build_stamp_challenge_request(auth, purpose, epoch_month, weight_class);
        let chal_url = format!("{}/v1/stamp/challenge", base_url.trim_end_matches('/'));
        let chal_res = match r1_client.post(&chal_url).json(&chal_req).send().await {
            Ok(r) => r,
            Err(e) => {
                last_reason = format!("issuer #{server_id} challenge unreachable: {e}");
                continue;
            }
        };
        if !chal_res.status().is_success() {
            last_reason = format!("issuer #{server_id} challenge HTTP {}", chal_res.status());
            continue;
        }
        let chal: StampChallengeResponse = match crate::sync_client::read_response_json_bounded(
            chal_res,
            MAX_HMNN_RESPONSE_BYTES,
            "POST /v1/stamp/challenge",
            "malformed challenge JSON",
        )
        .await
        {
            Ok(c) => c,
            Err(e) => {
                last_reason = format!("issuer #{server_id} malformed challenge JSON: {e}");
                continue;
            }
        };

        let (mut roam_next_seq, mut roam_next_cum) = if let Some(idx) = pass_idx_opt {
            let sp = &cell.roaming_passes[idx];
            (
                sp.last_debit_seq.saturating_add(1),
                sp.last_cumulative_spent
                    .saturating_add(u32::from(weight_class)),
            )
        } else {
            (0, 0)
        };

        let roaming_ctx =
            pass_idx_opt.map(|idx| (&cell.roaming_passes[idx], roam_next_seq, roam_next_cum));
        let auth_tok_opt = if pass_idx_opt.is_none() {
            Some(cell.auth_token.as_str())
        } else {
            None
        };
        let (mut issue_req, unblind) = match prepare_blind_stamp_issue_request(
            &chal,
            &cell.root_stamp_pub,
            cell.prev_root_stamp_pub,
            &cell.network_id,
            target_cell_id,
            bundle_root,
            purpose,
            epoch_month,
            weight_class,
            now_utc_secs,
            roaming_ctx,
            auth_tok_opt,
        ) {
            Ok(pair) => pair,
            Err(e) => {
                last_reason = format!("issuer #{server_id} pre-Round-2 verification failed: {e}");
                continue;
            }
        };

        let issue_url = format!("{}/v1/stamp/issue", base_url.trim_end_matches('/'));
        // Execute Round 2 + at most 1 verified 409 resync reusing the active Round-1 session_id.
        let mut resynced = false;
        let issue_res_opt = loop {
            let mut r2_resp_opt = None;
            for _r2_try in 0..2 {
                match r2_client.post(&issue_url).json(&issue_req).send().await {
                    Ok(resp) => {
                        r2_resp_opt = Some(resp);
                        break;
                    }
                    Err(e) => {
                        last_reason = format!("issuer #{server_id} issue transport retry: {e}");
                    }
                }
            }
            let Some(resp) = r2_resp_opt else {
                break None;
            };
            if resp.status() == reqwest::StatusCode::CONFLICT && !resynced {
                let err_parsed = crate::sync_client::read_response_json_bounded::<HmnnErrorBody>(
                    resp,
                    MAX_HMNN_ERROR_BODY_BYTES,
                    "POST /v1/stamp/issue 409",
                    "invalid error body",
                )
                .await;
                if let (Some(idx), Ok(err_body)) = (pass_idx_opt, err_parsed) {
                    if err_body.error == "roaming_seq_mismatch" {
                        let pass_id = cell.roaming_passes[idx].pass.pass_id;
                        match cell.apply_roaming_seq_resync(&pass_id, &err_body, weight_class) {
                            Ok(()) => {
                                resynced = true;
                                let sp = &cell.roaming_passes[idx];
                                roam_next_seq = sp.last_debit_seq.saturating_add(1);
                                roam_next_cum = sp
                                    .last_cumulative_spent
                                    .saturating_add(u32::from(weight_class));
                                let holder_sk = SigningKey::from_bytes(&sp.holder_sk_bytes);
                                let new_debit = RoamingDebitReceipt::create_signed(
                                    sp.pass.pass_id,
                                    sp.pass.target_server_id,
                                    roam_next_seq,
                                    roam_next_cum,
                                    unblind.session_id,
                                    &holder_sk,
                                );
                                issue_req.auth = StampAuth::RoamingPass {
                                    origin_roam_cert_hex: sp.origin_roam_cert_hex.clone(),
                                    pass: Box::new(sp.pass.clone()),
                                    debit: Some(Box::new(new_debit)),
                                };
                                last_reason = format!(
                                    "roaming pass resynced to seq={}, cumulative={}",
                                    sp.last_debit_seq, sp.last_cumulative_spent
                                );
                                continue;
                            }
                            Err(e) => {
                                last_reason =
                                    format!("issuer #{server_id} rejected 409 resync: {e}");
                                break None;
                            }
                        }
                    }
                    last_reason = format!("issuer #{server_id} 409 conflict: {}", err_body.error);
                } else {
                    last_reason = format!("issuer #{server_id} 409 conflict");
                }
                break None;
            }
            break Some(resp);
        };
        let Some(issue_res) = issue_res_opt else {
            continue;
        };
        if !issue_res.status().is_success() {
            last_reason = format!("issuer #{server_id} issue HTTP {}", issue_res.status());
            continue;
        }
        let issue_parsed: StampIssueResponse = match crate::sync_client::read_response_json_bounded(
            issue_res,
            MAX_HMNN_RESPONSE_BYTES,
            "POST /v1/stamp/issue",
            "malformed issue JSON",
        )
        .await
        {
            Ok(ok) => ok,
            Err(e) => {
                last_reason = format!("issuer #{server_id} malformed issue JSON: {e}");
                continue;
            }
        };
        match finalize_blind_stamp_response(&unblind, &issue_parsed) {
            Ok(attachment) => {
                if let Some(idx) = pass_idx_opt {
                    let sp = &mut cell.roaming_passes[idx];
                    sp.last_debit_seq = roam_next_seq;
                    sp.last_cumulative_spent = roam_next_cum;
                } else {
                    cell.total_available_units = cell
                        .total_available_units
                        .saturating_sub(u64::from(weight_class));
                }
                cell.pending_retry = None;
                return HmnnStampFailoverOutcome::Acquired {
                    attachment,
                    used_server_id: server_id,
                    via_roaming,
                };
            }
            Err(e) => {
                cell.pending_retry = None;
                last_reason = format!("issuer #{server_id} unblind failed: {e}");
                continue;
            }
        }
    }

    HmnnStampFailoverOutcome::OfflineYellow {
        reason: last_reason,
    }
}

/// Submits one `LockBatchRequest` with `400 ms` parallel hedging (`#1 -> +#2 -> +#3`), never
/// aborting an in-flight slow primary relay until a valid `LockBatchResponse` arrives or
/// all relays fail/timeout (degrading cleanly to `OfflineYellow`).
pub(crate) async fn submit_hmnn_lock_with_hedging_http(
    notary_urls: &[String],
    req: &LockBatchRequest,
    hedge_delay: Duration,
    request_timeout: Duration,
) -> HmnnLockHedgeOutcome {
    if notary_urls.is_empty() {
        return HmnnLockHedgeOutcome::OfflineYellow {
            reason: "no notary URLs configured".to_string(),
        };
    }
    let payload = match req.to_bytes() {
        Ok(b) => b.to_vec(),
        Err(e) => {
            return HmnnLockHedgeOutcome::OfflineYellow {
                reason: format!("failed to serialize LockBatchRequest: {e}"),
            };
        }
    };
    let client = crate::sync_client::create_hardened_http_client(request_timeout);

    let (tx, mut rx) = tokio::sync::mpsc::channel::<(String, Result<LockBatchResponse, String>)>(
        notary_urls.len(),
    );
    let mut next_idx = 0usize;
    let spawn_one =
        |url: String,
         payload_ref: &[u8],
         c: reqwest::Client,
         sender: tokio::sync::mpsc::Sender<(String, Result<LockBatchResponse, String>)>| {
            let body = payload_ref.to_vec();
            tokio::spawn(async move {
                let post_url = format!("{}{ROUTE_LOCK_QUORUM}", url.trim_end_matches('/'));
                let outcome = if crate::sync_client::validate_sync_url(&url).is_err() {
                    Err("notary URL rejected by policy".to_string())
                } else {
                    match c
                        .post(&post_url)
                        .header("content-type", "application/octet-stream")
                        .body(body)
                        .send()
                        .await
                    {
                        Ok(r) if r.status().is_success() => {
                            match crate::sync_client::read_response_bytes_bounded(
                                r,
                                MAX_HMNN_RESPONSE_BYTES,
                                "POST /v1/lock/quorum",
                            )
                            .await
                            {
                                Ok(bytes) => LockBatchResponse::from_bytes(&bytes)
                                    .map_err(|e| format!("invalid LockBatchResponse: {e}")),
                                Err(e) => Err(format!("response read error: {e}")),
                            }
                        }
                        Ok(r) => Err(format!("HTTP {}", r.status())),
                        Err(e) => Err(format!("network error: {e}")),
                    }
                };
                let _ = sender.send((url, outcome)).await;
            });
        };

    spawn_one(
        notary_urls[next_idx].clone(),
        &payload,
        client.clone(),
        tx.clone(),
    );
    next_idx += 1;
    let mut in_flight = 1usize;
    let mut last_err = String::from("notary lock failed");

    while in_flight > 0 {
        if next_idx < notary_urls.len() {
            tokio::select! {
                msg = rx.recv() => {
                    in_flight -= 1;
                    if let Some((url, Ok(parsed))) = msg {
                        return HmnnLockHedgeOutcome::Committed { response: parsed, notary_url: url };
                    }
                    if let Some((_url, Err(e))) = msg {
                        last_err = e;
                    }
                    if in_flight == 0 && next_idx < notary_urls.len() {
                        spawn_one(notary_urls[next_idx].clone(), &payload, client.clone(), tx.clone());
                        next_idx += 1;
                        in_flight += 1;
                    }
                }
                () = tokio::time::sleep(hedge_delay) => {
                    spawn_one(notary_urls[next_idx].clone(), &payload, client.clone(), tx.clone());
                    next_idx += 1;
                    in_flight += 1;
                }
            }
        } else {
            match rx.recv().await {
                Some((url, Ok(parsed))) => {
                    return HmnnLockHedgeOutcome::Committed {
                        response: parsed,
                        notary_url: url,
                    };
                }
                Some((_url, Err(e))) => {
                    in_flight -= 1;
                    last_err = e;
                }
                None => break,
            }
        }
    }

    HmnnLockHedgeOutcome::OfflineYellow {
        reason: last_reason_or(last_err),
    }
}

fn last_reason_or(s: String) -> String {
    if s.is_empty() {
        "all notaries unavailable".to_string()
    } else {
        s
    }
}

/// Convenience helper for acquiring a cell stamp using normative client timeouts (`500ms` R1 / `4.5s` R2).
#[allow(dead_code)]
pub(crate) async fn acquire_hmnn_stamp_default_timeouts(
    cell: &mut HmnnCellAccount,
    target_cell_id: &[u8; 32],
    bundle_root: &[u8; 32],
    purpose: StampPurpose,
    weight_class: u16,
    now_utc_secs: u64,
) -> HmnnStampFailoverOutcome {
    acquire_hmnn_stamp_with_failover_http(
        cell,
        target_cell_id,
        bundle_root,
        purpose,
        weight_class,
        now_utc_secs,
        Duration::from_millis(ROUND1_CHALLENGE_TIMEOUT_MS),
        Duration::from_millis(ROUND2_ISSUE_TIMEOUT_MS),
    )
    .await
}

/// Convenience helper for lock submission using normative `400ms` hedge / `4.5s` timeout.
#[allow(dead_code)]
pub(crate) async fn submit_hmnn_lock_default_timeouts(
    notary_urls: &[String],
    req: &LockBatchRequest,
) -> HmnnLockHedgeOutcome {
    submit_hmnn_lock_with_hedging_http(
        notary_urls,
        req,
        Duration::from_millis(LOCK_HEDGE_DELAY_MS),
        Duration::from_millis(LOCK_REQUEST_TIMEOUT_MS),
    )
    .await
}

#[allow(dead_code)]
pub(crate) fn mint_roaming_request_body(
    auth_token: &str,
    target_server_id: u16,
    max_units: u32,
    epoch_month: Option<u16>,
) -> (RoamingMintRequest, [u8; 32]) {
    let (sk_bytes, pk_bytes) = random_holder_key();
    (
        RoamingMintRequest {
            auth_token: auth_token.to_string(),
            target_server_id,
            max_units,
            allowed_purpose_mask: ROAMING_PURPOSE_BOTH,
            holder_pub: pk_bytes,
            epoch_month,
        },
        sk_bytes,
    )
}

#[allow(dead_code)]
fn _assert_roaming_mint_response_used(_r: RoamingMintResponse) {}

// =============================================================================
// Stage 3: HMNN Virtual-Voucher Wallet State Anchor
// =============================================================================

const MAX_STATE_ANCHOR_FOLLOW_HOPS: usize = 8;
const STATE_ANCHOR_CREATE_WEIGHT_CLASS: u16 = 256;
const STATE_ANCHOR_FORCE_ROTATE_DEPTH: u32 = 254;

/// Summary returned by one HMNN virtual-voucher wallet state anchor sync pass.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HmnnStateAnchorSyncResult {
    pub checked: bool,
    pub submitted_hop: bool,
    pub pre_allocated_next: bool,
    pub rotated: bool,
    pub locked_down: bool,
    pub stale_backup_detected: bool,
    pub expired_needs_reconciliation: bool,
    pub errors: Vec<String>,
}

#[derive(Debug)]
enum StateAnchorSubmitOutcome {
    Committed(CommitQc),
    Conflict409,
    CellDraining410,
    Unavailable(String),
}

/// Fetches verified lock slots for one HMNN anchor (`GET /v1/lock/{anchor_id}?min_depth=...`)
/// with fast failover across up to 2 cell notaries.
pub(crate) async fn fetch_hmnn_anchor_locks(
    notary_urls: &[String],
    anchor_id: &[u8; 32],
    min_depth: Option<u32>,
    request_timeout: Duration,
) -> Result<AnchorLocksResponse, String> {
    if notary_urls.is_empty() {
        return Err("no notary URLs configured".to_string());
    }
    let client = crate::sync_client::create_hardened_http_client(request_timeout);
    let anchor_hex = hex::encode(anchor_id);
    let query = min_depth
        .map(|d| format!("?min_depth={d}"))
        .unwrap_or_default();

    let targets = &notary_urls[..notary_urls.len().min(2)];
    let (tx, mut rx) =
        tokio::sync::mpsc::channel::<Result<AnchorLocksResponse, String>>(targets.len());
    let mut spawned = 0usize;
    for url in targets {
        if crate::sync_client::validate_sync_url(url).is_err() {
            continue;
        }
        let c = client.clone();
        let req_url = format!("{}/v1/lock/{anchor_hex}{query}", url.trim_end_matches('/'));
        let sender = tx.clone();
        spawned += 1;
        tokio::spawn(async move {
            let res = match c.get(&req_url).send().await {
                Ok(r) if r.status().is_success() => {
                    match crate::sync_client::read_response_bytes_bounded(
                        r,
                        MAX_HMNN_RESPONSE_BYTES,
                        "GET /v1/lock",
                    )
                    .await
                    {
                        Ok(bytes) => AnchorLocksResponse::from_bytes(&bytes)
                            .map_err(|e| format!("invalid AnchorLocksResponse: {e}")),
                        Err(e) => Err(format!("response read error: {e}")),
                    }
                }
                Ok(r) => Err(format!("HTTP {}", r.status())),
                Err(e) => Err(format!("network error: {e}")),
            };
            let _ = sender.send(res).await;
        });
    }
    drop(tx);

    let mut last_err = String::from("all notaries unavailable");
    for _ in 0..spawned {
        match rx.recv().await {
            Some(Ok(resp)) => return Ok(resp),
            Some(Err(e)) => last_err = e,
            None => break,
        }
    }
    Err(last_err)
}

async fn submit_hmnn_state_lock(
    notary_urls: &[String],
    req: &LockBatchRequest,
    roster: &human_money_core::humoco_proto::hmnn::RosterCheckpoint,
    request_timeout: Duration,
) -> StateAnchorSubmitOutcome {
    if notary_urls.is_empty() {
        return StateAnchorSubmitOutcome::Unavailable("no notary URLs configured".to_string());
    }
    let body = match req.to_bytes() {
        Ok(b) => b,
        Err(e) => {
            return StateAnchorSubmitOutcome::Unavailable(format!(
                "failed to serialize LockBatchRequest: {e}"
            ));
        }
    };
    let client = crate::sync_client::create_hardened_http_client(request_timeout);
    let expected_slot = req.items[0].lock_entry.slot;
    let expected_entry_hash = match req.items[0].lock_entry.entry_hash() {
        Ok(h) => h,
        Err(e) => {
            return StateAnchorSubmitOutcome::Unavailable(format!("entry_hash error: {e}"));
        }
    };

    let mut last_err = String::from("all notaries unavailable");
    for url in notary_urls {
        if crate::sync_client::validate_sync_url(url).is_err() {
            last_err = "notary URL rejected by policy".to_string();
            continue;
        }
        let post_url = format!("{}{ROUTE_LOCK_QUORUM}", url.trim_end_matches('/'));
        match client
            .post(&post_url)
            .header("content-type", "application/octet-stream")
            .body(body.clone())
            .send()
            .await
        {
            Ok(r) if r.status().as_u16() == 409 => {
                return StateAnchorSubmitOutcome::Conflict409;
            }
            Ok(r) if r.status().as_u16() == 410 => {
                return StateAnchorSubmitOutcome::CellDraining410;
            }
            Ok(r) if r.status().is_success() => {
                match crate::sync_client::read_response_bytes_bounded(
                    r,
                    MAX_HMNN_RESPONSE_BYTES,
                    "POST /v1/lock/quorum",
                )
                .await
                {
                    Ok(bytes) => match LockBatchResponse::from_bytes(&bytes) {
                        Ok(parsed) => match parsed.results.into_iter().next() {
                            Some(BatchLockOutcome::CommitQc(qc)) => {
                                if qc.network_id != roster.network_id
                                    || qc.slot != expected_slot
                                    || qc.entry_hash != expected_entry_hash
                                {
                                    last_err = "CommitQc binding mismatch".to_string();
                                    continue;
                                }
                                if let Err(e) = qc.verify_against_roster(roster, &[]) {
                                    last_err = format!("invalid CommitQc signature: {e}");
                                    continue;
                                }
                                return StateAnchorSubmitOutcome::Committed(qc);
                            }
                            _ => last_err = "expected CommitQc in quorum response".to_string(),
                        },
                        Err(e) => last_err = format!("invalid LockBatchResponse: {e}"),
                    },
                    Err(e) => last_err = format!("response read error: {e}"),
                }
            }
            Ok(r) => last_err = format!("HTTP {}", r.status()),
            Err(e) => last_err = format!("network error: {e}"),
        }
    }
    StateAnchorSubmitOutcome::Unavailable(last_err)
}

fn find_cell_index(cells: &[HmnnCellAccount], network_id: &[u8; 32]) -> Option<usize> {
    cells.iter().position(|c| {
        &c.network_id == network_id && c.active_roster.is_some() && !c.notary_urls.is_empty()
    })
}

fn find_replacement_cell_index(
    cells: &[HmnnCellAccount],
    exclude_network_id: &[u8; 32],
) -> Option<usize> {
    cells.iter().position(|c| {
        &c.network_id != exclude_network_id
            && c.active_roster.is_some()
            && !c.notary_urls.is_empty()
    })
}

fn is_seal_older_than_two_years(seal_timestamp: &str, now_utc_secs: u64) -> bool {
    let Ok(dt) = chrono::DateTime::parse_from_rfc3339(seal_timestamp) else {
        return false;
    };
    let seal_secs = dt.timestamp().max(0) as u64;
    now_utc_secs.saturating_sub(seal_secs) >= 2 * 365 * 86_400
}

fn record_anchor_expired_alert(
    state: &AppState,
    app: Option<&tauri::AppHandle>,
    session: &crate::session::SessionToken,
    pw: Option<&str>,
    local_epoch: u32,
    local_tx_nonce: u64,
    network_id_hex: &str,
) -> Result<(), FrontendError> {
    let alert = crate::settings::WalletSyncAlert {
        kind: "anchor_expired".to_string(),
        mirror_write_url: format!("hmnn:{network_id_hex}"),
        remote_epoch: None,
        remote_tx_nonce: None,
        local_epoch,
        local_tx_nonce,
        detected_at: Utc::now().to_rfc3339(),
        has_signed_ack_proof: false,
    };
    state.mutate_internal_lifecycle_for_session(session, pw, |lc| {
        lc.pending_restore_l2_reconciliation = true;
        crate::services::seal_sync::record_wallet_sync_alert_preserving_higher(lc, alert)
    })?;
    if let Some(app_handle) = app {
        let _ = app_handle.emit("humoco://backup-updated", serde_json::Value::Null);
    }
    Ok(())
}

async fn probe_next_epoch_handover(
    cell: &HmnnCellAccount,
    identity: &human_money_core::models::profile::UserIdentity,
    local_record: &LocalSealRecord,
    local_instance_id: &str,
    now_utc_secs: u64,
    lock_timeout: Duration,
) -> Option<RemoteSealClassification> {
    let roster = cell.active_roster.as_ref()?;
    let candidates = build_next_epoch_probe_params(
        &identity.signing_key,
        cell.network_id,
        local_record.seal.payload.epoch,
        now_utc_secs,
    )
    .ok()?;
    for params in candidates {
        let anchor_id = params.anchor_id();
        let Ok(resp) =
            fetch_hmnn_anchor_locks(&cell.notary_urls, &anchor_id, None, lock_timeout).await
        else {
            continue;
        };
        if resp.slots.is_empty() {
            continue;
        }
        let temp = ActiveHmnnStateAnchor {
            params,
            seal_epoch: local_record.seal.payload.epoch.saturating_add(1),
            chain_gen: 0,
            last_confirmed_depth: None,
            last_confirmed_seal_hash: None,
            last_commit_qc: None,
        };
        if let Ok(HmnnStateAnchorOutcome::SupersededByHandover {
            target_epoch,
            is_seed_recovery,
        }) = verify_and_classify_anchor_response(
            identity,
            local_record,
            local_instance_id,
            &temp,
            &resp.slots,
            roster,
            now_utc_secs,
        ) {
            return Some(RemoteSealClassification::SupersededByHandover {
                target_epoch,
                is_seed_recovery,
            });
        }
    }
    None
}

enum GenesisSubmitOutcome {
    Minted(Box<ActiveHmnnStateAnchor>),
    Conflict409,
    CellDraining410,
    Unavailable(String),
}

#[allow(clippy::too_many_arguments)]
async fn handle_anchor_conflict_409(
    state: &AppState,
    app: Option<&tauri::AppHandle>,
    session: &crate::session::SessionToken,
    pw: Option<&str>,
    cell: &HmnnCellAccount,
    active: &ActiveHmnnStateAnchor,
    identity: &human_money_core::models::profile::UserIdentity,
    local_record: &LocalSealRecord,
    local_instance_id: &str,
    local_epoch: u32,
    local_tx_nonce: u64,
    now_utc_secs: u64,
    lock_timeout: Duration,
    result: &mut HmnnStateAnchorSyncResult,
) -> Result<(), FrontendError> {
    let mut cls_opt: Option<RemoteSealClassification> = None;
    if let Some(roster) = cell.active_roster.as_ref() {
        if let Ok(resp) = fetch_hmnn_anchor_locks(
            &cell.notary_urls,
            &active.params.anchor_id(),
            None,
            lock_timeout,
        )
        .await
        {
            if let Ok(outcome) = verify_and_classify_anchor_response(
                identity,
                local_record,
                local_instance_id,
                active,
                &resp.slots,
                roster,
                now_utc_secs,
            ) {
                match outcome {
                    HmnnStateAnchorOutcome::StaleLocalBackup {
                        remote_epoch,
                        remote_tx_nonce,
                        ..
                    } => {
                        let cls = RemoteSealClassification::StaleLocalBackup {
                            remote_epoch,
                            remote_tx_nonce,
                        };
                        let _ = crate::services::seal_sync::apply_remote_seal_classification(
                            state,
                            app,
                            session,
                            pw,
                            &cls,
                            &format!("hmnn:{}", hex::encode(active.params.network_id)),
                            Some(remote_epoch),
                            Some(remote_tx_nonce),
                            local_epoch,
                            local_tx_nonce,
                            true,
                        )?;
                        result.stale_backup_detected = true;
                        return Ok(());
                    }
                    HmnnStateAnchorOutcome::SupersededByHandover {
                        target_epoch,
                        is_seed_recovery,
                    } => {
                        cls_opt = Some(RemoteSealClassification::SupersededByHandover {
                            target_epoch,
                            is_seed_recovery,
                        });
                    }
                    HmnnStateAnchorOutcome::ConcurrentCloneDetected => {
                        cls_opt = Some(RemoteSealClassification::ConcurrentCloneDetected);
                    }
                    HmnnStateAnchorOutcome::ForkDetected => {
                        cls_opt = Some(RemoteSealClassification::ForkDetected);
                    }
                    HmnnStateAnchorOutcome::Synchronized {
                        highest_depth: Some(_),
                    }
                    | HmnnStateAnchorOutcome::FollowRotation(_) => {
                        return Ok(());
                    }
                    _ => {}
                }
            }
        }
    }

    let cls = if matches!(
        cls_opt,
        Some(RemoteSealClassification::SupersededByHandover { .. })
    ) {
        cls_opt.unwrap()
    } else if let Some(upgraded) = probe_next_epoch_handover(
        cell,
        identity,
        local_record,
        local_instance_id,
        now_utc_secs,
        lock_timeout,
    )
    .await
    {
        upgraded
    } else {
        cls_opt.unwrap_or(RemoteSealClassification::ConcurrentCloneDetected)
    };

    let locked = crate::services::seal_sync::apply_remote_seal_classification(
        state,
        app,
        session,
        pw,
        &cls,
        &format!("hmnn:{}", hex::encode(active.params.network_id)),
        None,
        None,
        local_epoch,
        local_tx_nonce,
        true,
    )?;
    result.locked_down = locked;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn submit_genesis_state_anchor(
    cell: &mut HmnnCellAccount,
    notary_subset: &[String],
    identity: &human_money_core::models::profile::UserIdentity,
    local_record: &LocalSealRecord,
    local_seal_hash: &str,
    local_instance_id: &str,
    is_seed_recovery: bool,
    seal_epoch: u32,
    chain_gen: u32,
    retain_until_quarter: u16,
    now_utc_secs: u64,
    lock_timeout: Duration,
    stamp_r1_timeout: Duration,
    stamp_r2_timeout: Duration,
    stamp_acquired: &mut bool,
) -> Result<GenesisSubmitOutcome, String> {
    let roster = cell
        .active_roster
        .clone()
        .ok_or_else(|| "HMNN cell has no active_roster".to_string())?;
    let cell_network_id = cell.network_id;
    let params = build_state_anchor_params(
        &identity.signing_key,
        cell_network_id,
        seal_epoch,
        chain_gen,
        retain_until_quarter,
    )
    .map_err(|e| e.to_string())?;
    let payload = payload_from_seal(
        &local_record.seal,
        local_instance_id,
        is_seed_recovery,
        None,
    );
    let entry =
        build_genesis_state_anchor_entry(identity, &params, seal_epoch, chain_gen, &payload)
            .map_err(|e| e.to_string())?;
    let mut req = LockBatchRequest {
        version: 1,
        items: vec![LockBatchItem {
            anchor_params: params.clone(),
            lock_entry: entry,
            initial_allowance: WALLET_STATE_INITIAL_ALLOWANCE,
            qc_hint: None,
        }],
        stamp_attachment: None,
    };
    let bundle_root = req.bundle_root().map_err(|e| e.to_string())?;
    let stamp = match acquire_hmnn_stamp_with_failover_http(
        cell,
        &cell_network_id,
        &bundle_root,
        StampPurpose::Create,
        STATE_ANCHOR_CREATE_WEIGHT_CLASS,
        now_utc_secs,
        stamp_r1_timeout,
        stamp_r2_timeout,
    )
    .await
    {
        HmnnStampFailoverOutcome::Acquired { attachment, .. } => {
            *stamp_acquired = true;
            attachment
        }
        HmnnStampFailoverOutcome::OfflineYellow { reason } => {
            return Ok(GenesisSubmitOutcome::Unavailable(reason));
        }
    };
    req.stamp_attachment = Some(stamp);
    match submit_hmnn_state_lock(notary_subset, &req, &roster, lock_timeout).await {
        StateAnchorSubmitOutcome::Committed(qc) => Ok(GenesisSubmitOutcome::Minted(Box::new(
            ActiveHmnnStateAnchor {
                params,
                seal_epoch,
                chain_gen,
                last_confirmed_depth: Some(0),
                last_confirmed_seal_hash: Some(local_seal_hash.to_string()),
                last_commit_qc: Some(qc),
            },
        ))),
        StateAnchorSubmitOutcome::Conflict409 => Ok(GenesisSubmitOutcome::Conflict409),
        StateAnchorSubmitOutcome::CellDraining410 => Ok(GenesisSubmitOutcome::CellDraining410),
        StateAnchorSubmitOutcome::Unavailable(reason) => {
            Ok(GenesisSubmitOutcome::Unavailable(reason))
        }
    }
}

/// Synchronizes the HMNN virtual-voucher wallet state anchor using the existing blind
/// `701B LockEntry` + `POST /v1/lock/quorum` + `GET /v1/lock/{anchor_id}` endpoints.
///
/// Persists anchor metadata strictly in `StorageTier::DeviceState` (`STORE_HMNN_STATE_ANCHOR`)
/// so anchor updates never advance `WalletSeal.tx_nonce` or trigger `SyncStatus::PendingUpload`.
pub(crate) async fn sync_hmnn_wallet_state_anchor_impl(
    state: &AppState,
    app: Option<&tauri::AppHandle>,
    password: Option<String>,
) -> Result<HmnnStateAnchorSyncResult, FrontendError> {
    let now_utc_secs = Utc::now().timestamp().max(0) as u64;
    sync_hmnn_wallet_state_anchor_with_options(
        state,
        app,
        password,
        now_utc_secs,
        Duration::from_millis(LOCK_REQUEST_TIMEOUT_MS),
        Duration::from_millis(ROUND1_CHALLENGE_TIMEOUT_MS),
        Duration::from_millis(ROUND2_ISSUE_TIMEOUT_MS),
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn sync_hmnn_wallet_state_anchor_with_options(
    state: &AppState,
    app: Option<&tauri::AppHandle>,
    password: Option<String>,
    now_utc_secs: u64,
    lock_timeout: Duration,
    stamp_r1_timeout: Duration,
    stamp_r2_timeout: Duration,
) -> Result<HmnnStateAnchorSyncResult, FrontendError> {
    let (session, resolved_pw) =
        state.authorize_and_begin_session_secret(RequiredAccess::Unlocked, password.as_deref())?;
    let pw = resolved_pw.as_deref().map(String::as_str);

    let prep = state.with_session_required(
        &session,
        "Active wallet session changed before HMNN state anchor sync",
        |service| {
            let device_state = load_hmnn_state_with_service(service, pw)?;
            let usable = device_state
                .cells
                .iter()
                .any(|c| c.active_roster.is_some() && !c.notary_urls.is_empty());
            if !usable {
                return Ok(None);
            }
            if service
                .get_seal_lock_reason(pw)
                .map_err(FrontendError::from)?
                .is_some()
            {
                return Ok(None);
            }
            let Some(local_seal) = service.get_current_seal().map_err(FrontendError::from)? else {
                return Ok(None);
            };
            let local_seal_hash = local_seal
                .compute_hash()
                .map_err(|e| FrontendError::from(e.to_string()))?;
            let (identity, local_instance_id) = service
                .with_wallet_and_identity(|w, id| (id.clone(), w.local_instance_id.clone()))
                .map_err(FrontendError::from)?;
            let local_is_seed_recovery = service
                .is_current_epoch_seed_recovery(pw)
                .map_err(FrontendError::from)?;
            let anchor_state: WalletStateAnchorState =
                load_store_or_default(service, STORE_HMNN_STATE_ANCHOR, pw)
                    .map_err(FrontendError::from)?;
            Ok(Some((
                device_state,
                anchor_state,
                local_seal,
                local_seal_hash,
                identity,
                local_instance_id,
                local_is_seed_recovery,
            )))
        },
    )?;

    let Some((
        mut device_state,
        mut anchor_state,
        local_seal,
        local_seal_hash,
        identity,
        local_instance_id,
        local_is_seed_recovery,
    )) = prep
    else {
        return Ok(HmnnStateAnchorSyncResult::default());
    };

    let local_epoch = local_seal.payload.epoch;
    let local_tx_nonce = local_seal.payload.tx_nonce;
    let local_record = LocalSealRecord {
        seal: local_seal,
        sync_status: SyncStatus::Synced,
        lock_reason: None,
        recent_seals: Vec::new(),
        pinned_backup_hashes: Vec::new(),
        pending_clock_advance: None,
    };
    let mut result = HmnnStateAnchorSyncResult {
        checked: true,
        ..Default::default()
    };
    let mut anchor_dirty = false;
    let mut cell_state_dirty = false;

    let Some(first_cell_idx) = device_state
        .cells
        .iter()
        .position(|c| c.active_roster.is_some() && !c.notary_urls.is_empty())
    else {
        return Ok(HmnnStateAnchorSyncResult::default());
    };

    // If the wallet advanced to a higher seal_epoch (e.g. handover/recovery on a new device that
    // inherited DeviceState), abandon the old epoch's chain and start fresh at (local_epoch, gen=0).
    if anchor_state
        .active
        .as_ref()
        .is_some_and(|a| a.seal_epoch < local_epoch)
    {
        anchor_state.active = None;
        anchor_state.pending_next = None;
        anchor_dirty = true;
    }

    // Seed discovery when DeviceState has no active anchor yet (e.g. fresh restore).
    if anchor_state.active.is_none() {
        let cell = &device_state.cells[first_cell_idx];
        let candidates = seed_recovery_candidate_anchors(
            &identity.signing_key,
            cell.network_id,
            local_epoch,
            now_utc_secs,
        )
        .map_err(|e| FrontendError::from(e.to_string()))?;
        let mut discovered: Option<ActiveHmnnStateAnchor> = None;
        let mut any_query_ok = false;
        for params in candidates {
            let anchor_id = params.anchor_id();
            match fetch_hmnn_anchor_locks(&cell.notary_urls, &anchor_id, None, lock_timeout).await {
                Ok(resp) => {
                    any_query_ok = true;
                    if !resp.slots.is_empty() {
                        discovered = Some(ActiveHmnnStateAnchor {
                            params,
                            seal_epoch: local_epoch,
                            chain_gen: 0,
                            last_confirmed_depth: None,
                            last_confirmed_seal_hash: None,
                            last_commit_qc: None,
                        });
                        break;
                    }
                }
                Err(e) => result.errors.push(e),
            }
        }
        if let Some(active) = discovered {
            anchor_state.active = Some(active);
            anchor_dirty = true;
        } else if any_query_ok
            && is_seal_older_than_two_years(&local_record.seal.payload.timestamp, now_utc_secs)
        {
            record_anchor_expired_alert(
                state,
                app,
                &session,
                pw,
                local_epoch,
                local_tx_nonce,
                &hex::encode(cell.network_id),
            )?;
            result.expired_needs_reconciliation = true;
            return Ok(result);
        } else {
            let q = select_grid_retain_until_quarter(now_utc_secs)
                .map_err(|e| FrontendError::from(e.to_string()))?;
            let params = build_state_anchor_params(
                &identity.signing_key,
                cell.network_id,
                local_epoch,
                0,
                q,
            )
            .map_err(|e| FrontendError::from(e.to_string()))?;
            anchor_state.active = Some(ActiveHmnnStateAnchor {
                params,
                seal_epoch: local_epoch,
                chain_gen: 0,
                last_confirmed_depth: None,
                last_confirmed_seal_hash: None,
                last_commit_qc: None,
            });
            anchor_dirty = true;
        }
    }

    // Read-first verification and baton-pointer following (capped at MAX_STATE_ANCHOR_FOLLOW_HOPS).
    let mut hit_hop_cap = true;
    for _hop in 0..MAX_STATE_ANCHOR_FOLLOW_HOPS {
        let active = anchor_state.active.clone().expect("active initialized");
        let Some(cell_idx) = find_cell_index(&device_state.cells, &active.params.network_id) else {
            result.errors.push(format!(
                "No joined HMNN cell found for state anchor network {}",
                hex::encode(active.params.network_id)
            ));
            break;
        };
        let cell = &device_state.cells[cell_idx];
        let roster = cell.active_roster.as_ref().expect("checked");
        let anchor_id = active.params.anchor_id();
        let resp = match fetch_hmnn_anchor_locks(
            &cell.notary_urls,
            &anchor_id,
            active.last_confirmed_depth,
            lock_timeout,
        )
        .await
        {
            Ok(r) => r,
            Err(e) => {
                result.errors.push(e);
                if anchor_dirty {
                    let _ = state.with_session(&session, |service| {
                        save_store(service, STORE_HMNN_STATE_ANCHOR, &anchor_state, pw)
                            .map_err(FrontendError::from)
                    })?;
                }
                return Ok(result);
            }
        };

        let outcome = verify_and_classify_anchor_response(
            &identity,
            &local_record,
            &local_instance_id,
            &active,
            &resp.slots,
            roster,
            now_utc_secs,
        )
        .map_err(|e| FrontendError::from(e.to_string()))?;

        match outcome {
            HmnnStateAnchorOutcome::FollowRotation(ptr) => {
                let Some(next_cell_idx) =
                    find_cell_index(&device_state.cells, &ptr.next_network_id)
                else {
                    result.errors.push(format!(
                        "Cannot follow rotation to unjoined cell {}",
                        hex::encode(ptr.next_network_id)
                    ));
                    return Ok(result);
                };
                let next_params = build_state_anchor_params(
                    &identity.signing_key,
                    device_state.cells[next_cell_idx].network_id,
                    ptr.next_epoch,
                    ptr.next_gen,
                    ptr.next_retain_until_quarter,
                )
                .map_err(|e| FrontendError::from(e.to_string()))?;
                anchor_state.active = Some(ActiveHmnnStateAnchor {
                    params: next_params,
                    seal_epoch: ptr.next_epoch,
                    chain_gen: ptr.next_gen,
                    last_confirmed_depth: None,
                    last_confirmed_seal_hash: None,
                    last_commit_qc: None,
                });
                anchor_dirty = true;
                result.rotated = true;
                continue;
            }
            HmnnStateAnchorOutcome::SupersededByHandover {
                target_epoch,
                is_seed_recovery,
            } => {
                let cls = RemoteSealClassification::SupersededByHandover {
                    target_epoch,
                    is_seed_recovery,
                };
                let locked = crate::services::seal_sync::apply_remote_seal_classification(
                    state,
                    app,
                    &session,
                    pw,
                    &cls,
                    &format!("hmnn:{}", hex::encode(active.params.network_id)),
                    Some(target_epoch),
                    None,
                    local_epoch,
                    local_tx_nonce,
                    true,
                )?;
                result.locked_down = locked;
                return Ok(result);
            }
            HmnnStateAnchorOutcome::ConcurrentCloneDetected
            | HmnnStateAnchorOutcome::ForkDetected => {
                let mut cls = if matches!(outcome, HmnnStateAnchorOutcome::ConcurrentCloneDetected)
                {
                    RemoteSealClassification::ConcurrentCloneDetected
                } else {
                    RemoteSealClassification::ForkDetected
                };
                if let Some(upgraded) = probe_next_epoch_handover(
                    cell,
                    &identity,
                    &local_record,
                    &local_instance_id,
                    now_utc_secs,
                    lock_timeout,
                )
                .await
                {
                    cls = upgraded;
                }
                let locked = crate::services::seal_sync::apply_remote_seal_classification(
                    state,
                    app,
                    &session,
                    pw,
                    &cls,
                    &format!("hmnn:{}", hex::encode(active.params.network_id)),
                    None,
                    None,
                    local_epoch,
                    local_tx_nonce,
                    true,
                )?;
                result.locked_down = locked;
                return Ok(result);
            }
            HmnnStateAnchorOutcome::StaleLocalBackup {
                remote_epoch,
                remote_tx_nonce,
                ..
            } => {
                let cls = RemoteSealClassification::StaleLocalBackup {
                    remote_epoch,
                    remote_tx_nonce,
                };
                let _ = crate::services::seal_sync::apply_remote_seal_classification(
                    state,
                    app,
                    &session,
                    pw,
                    &cls,
                    &format!("hmnn:{}", hex::encode(active.params.network_id)),
                    Some(remote_epoch),
                    Some(remote_tx_nonce),
                    local_epoch,
                    local_tx_nonce,
                    true,
                )?;
                result.stale_backup_detected = true;
                return Ok(result);
            }
            HmnnStateAnchorOutcome::AnchorExpiredNeedsReconciliation => {
                record_anchor_expired_alert(
                    state,
                    app,
                    &session,
                    pw,
                    local_epoch,
                    local_tx_nonce,
                    &hex::encode(active.params.network_id),
                )?;
                result.expired_needs_reconciliation = true;
                return Ok(result);
            }
            HmnnStateAnchorOutcome::Synchronized { highest_depth } => {
                if let Some(d) = highest_depth {
                    if let Some(ref mut a) = anchor_state.active {
                        if a.last_confirmed_depth.is_none_or(|prev| d > prev) {
                            a.last_confirmed_depth = Some(d);
                            anchor_dirty = true;
                        }
                        if a.last_confirmed_seal_hash.as_deref() != Some(local_seal_hash.as_str()) {
                            a.last_confirmed_seal_hash = Some(local_seal_hash.clone());
                            anchor_dirty = true;
                        }
                    }
                }
                // Proactive (epoch + 1, gen = 0) probe so an idle old device detects a handover
                // or seed recovery on the HMNN quorum even with zero Postbox configured.
                if let Some(cls) = probe_next_epoch_handover(
                    cell,
                    &identity,
                    &local_record,
                    &local_instance_id,
                    now_utc_secs,
                    lock_timeout,
                )
                .await
                {
                    let locked = crate::services::seal_sync::apply_remote_seal_classification(
                        state,
                        app,
                        &session,
                        pw,
                        &cls,
                        &format!("hmnn:{}", hex::encode(active.params.network_id)),
                        None,
                        None,
                        local_epoch,
                        local_tx_nonce,
                        true,
                    )?;
                    result.locked_down = locked;
                    return Ok(result);
                }
                hit_hop_cap = false;
                break;
            }
            HmnnStateAnchorOutcome::LocalIsNewer { highest_depth } => {
                if let Some(d) = highest_depth {
                    if let Some(ref mut a) = anchor_state.active {
                        if a.last_confirmed_depth.is_none_or(|prev| d > prev) {
                            a.last_confirmed_depth = Some(d);
                            anchor_dirty = true;
                        }
                    }
                }
                if let Some(cls) = probe_next_epoch_handover(
                    cell,
                    &identity,
                    &local_record,
                    &local_instance_id,
                    now_utc_secs,
                    lock_timeout,
                )
                .await
                {
                    let locked = crate::services::seal_sync::apply_remote_seal_classification(
                        state,
                        app,
                        &session,
                        pw,
                        &cls,
                        &format!("hmnn:{}", hex::encode(active.params.network_id)),
                        None,
                        None,
                        local_epoch,
                        local_tx_nonce,
                        true,
                    )?;
                    result.locked_down = locked;
                    return Ok(result);
                }
                hit_hop_cap = false;
                break;
            }
        }
    }

    if hit_hop_cap {
        if anchor_dirty {
            let _ = state.with_session(&session, |service| {
                save_store(service, STORE_HMNN_STATE_ANCHOR, &anchor_state, pw)
                    .map_err(FrontendError::from)
            })?;
        }
        result
            .errors
            .push("HMNN state anchor rotation exceeded max follow hops".to_string());
        return Ok(result);
    }

    // Write phase & crash-/privacy-safe 2-step rotation
    let active = anchor_state.active.clone().expect("active initialized");
    let Some(cell_idx) = find_cell_index(&device_state.cells, &active.params.network_id) else {
        return Ok(result);
    };

    // Genesis creation if active anchor has not been minted on the quorum yet.
    if active.last_confirmed_depth.is_none() {
        let notaries = device_state.cells[cell_idx].notary_urls.clone();
        match submit_genesis_state_anchor(
            &mut device_state.cells[cell_idx],
            &notaries,
            &identity,
            &local_record,
            &local_seal_hash,
            &local_instance_id,
            local_is_seed_recovery,
            active.seal_epoch,
            active.chain_gen,
            active.params.retain_until_quarter,
            now_utc_secs,
            lock_timeout,
            stamp_r1_timeout,
            stamp_r2_timeout,
            &mut cell_state_dirty,
        )
        .await
        {
            Ok(GenesisSubmitOutcome::Minted(minted)) => {
                cell_state_dirty = true;
                anchor_state.active = Some(*minted);
                anchor_dirty = true;
                result.submitted_hop = true;
            }
            Ok(GenesisSubmitOutcome::Conflict409) => {
                handle_anchor_conflict_409(
                    state,
                    app,
                    &session,
                    pw,
                    &device_state.cells[cell_idx],
                    &active,
                    &identity,
                    &local_record,
                    &local_instance_id,
                    local_epoch,
                    local_tx_nonce,
                    now_utc_secs,
                    lock_timeout,
                    &mut result,
                )
                .await?;
                if !result.locked_down && (anchor_dirty || cell_state_dirty) {
                    let _ = state.with_session(&session, |service| {
                        if anchor_dirty {
                            save_store(service, STORE_HMNN_STATE_ANCHOR, &anchor_state, pw)?;
                        }
                        if cell_state_dirty {
                            save_hmnn_state_with_service(service, &device_state, pw)?;
                        }
                        Ok(())
                    });
                }
                return Ok(result);
            }
            Ok(GenesisSubmitOutcome::CellDraining410) => {
                if let Some(repl_idx) =
                    find_replacement_cell_index(&device_state.cells, &active.params.network_id)
                {
                    let q = select_grid_retain_until_quarter(now_utc_secs)
                        .map_err(|e| FrontendError::from(e.to_string()))?;
                    let repl_notaries = device_state.cells[repl_idx].notary_urls.clone();
                    if let Ok(GenesisSubmitOutcome::Minted(minted)) = submit_genesis_state_anchor(
                        &mut device_state.cells[repl_idx],
                        &repl_notaries,
                        &identity,
                        &local_record,
                        &local_seal_hash,
                        &local_instance_id,
                        local_is_seed_recovery,
                        local_epoch,
                        0,
                        q,
                        now_utc_secs,
                        lock_timeout,
                        stamp_r1_timeout,
                        stamp_r2_timeout,
                        &mut cell_state_dirty,
                    )
                    .await
                    {
                        cell_state_dirty = true;
                        anchor_state.active = Some(*minted);
                        anchor_dirty = true;
                        result.submitted_hop = true;
                        result.rotated = true;
                    }
                } else {
                    result.errors.push(
                        "HMNN cell draining (HTTP 410) and no replacement cell joined".to_string(),
                    );
                }
            }
            Ok(GenesisSubmitOutcome::Unavailable(reason)) => {
                result.errors.push(reason);
            }
            Err(err) => result.errors.push(err),
        }
    } else {
        let local_changed =
            active.last_confirmed_seal_hash.as_deref() != Some(local_seal_hash.as_str());
        let depth = active.last_confirmed_depth.unwrap_or(0);

        // Step 1 of 2-step rotation: pre-allocate `gen + 1` on Relay A when approaching limits.
        if should_pre_allocate_next_anchor(&active, now_utc_secs)
            && anchor_state.pending_next.is_none()
        {
            let next_gen = active.chain_gen.saturating_add(1);
            let next_q = select_grid_retain_until_quarter(now_utc_secs)
                .map_err(|e| FrontendError::from(e.to_string()))?;
            let relay_a = device_state.cells[cell_idx].notary_urls.clone();
            match submit_genesis_state_anchor(
                &mut device_state.cells[cell_idx],
                &relay_a,
                &identity,
                &local_record,
                &local_seal_hash,
                &local_instance_id,
                local_is_seed_recovery,
                active.seal_epoch,
                next_gen,
                next_q,
                now_utc_secs,
                lock_timeout,
                stamp_r1_timeout,
                stamp_r2_timeout,
                &mut cell_state_dirty,
            )
            .await
            {
                Ok(GenesisSubmitOutcome::Minted(next_anchor)) => {
                    cell_state_dirty = true;
                    anchor_state.pending_next = Some(*next_anchor);
                    anchor_dirty = true;
                    result.pre_allocated_next = true;
                }
                Ok(GenesisSubmitOutcome::CellDraining410) => {
                    if let Some(repl_idx) =
                        find_replacement_cell_index(&device_state.cells, &active.params.network_id)
                    {
                        let relay_a_repl = device_state.cells[repl_idx].notary_urls.clone();
                        if let Ok(GenesisSubmitOutcome::Minted(next_anchor)) =
                            submit_genesis_state_anchor(
                                &mut device_state.cells[repl_idx],
                                &relay_a_repl,
                                &identity,
                                &local_record,
                                &local_seal_hash,
                                &local_instance_id,
                                local_is_seed_recovery,
                                active.seal_epoch,
                                0,
                                next_q,
                                now_utc_secs,
                                lock_timeout,
                                stamp_r1_timeout,
                                stamp_r2_timeout,
                                &mut cell_state_dirty,
                            )
                            .await
                        {
                            cell_state_dirty = true;
                            anchor_state.pending_next = Some(*next_anchor);
                            anchor_dirty = true;
                            result.pre_allocated_next = true;
                        }
                    }
                }
                Ok(GenesisSubmitOutcome::Conflict409) => {
                    result
                        .errors
                        .push("pre-allocate gen+1 returned 409 Conflict".to_string());
                }
                Ok(GenesisSubmitOutcome::Unavailable(reason)) => {
                    result.errors.push(reason);
                }
                Err(err) => result.errors.push(err),
            }
        }

        let finish_rotation_now = anchor_state.pending_next.is_some()
            && (!result.pre_allocated_next || depth >= STATE_ANCHOR_FORCE_ROTATE_DEPTH)
            && (local_changed || depth >= STATE_ANCHOR_FORCE_ROTATE_DEPTH);

        if finish_rotation_now {
            // Step 2: emit baton hop on Relay B pointing to pre-allocated `pending_next` (0 stamp!).
            let next_anchor = anchor_state.pending_next.clone().expect("checked");
            let ptr = NextAnchorPointer {
                next_network_id: next_anchor.params.network_id,
                next_epoch: next_anchor.seal_epoch,
                next_gen: next_anchor.chain_gen,
                next_retain_until_quarter: next_anchor.params.retain_until_quarter,
            };
            let payload = payload_from_seal(
                &local_record.seal,
                &local_instance_id,
                local_is_seed_recovery,
                Some(ptr),
            );
            let entry = build_next_state_anchor_entry(
                &identity,
                &active.params,
                active.seal_epoch,
                active.chain_gen,
                depth,
                &payload,
            )
            .map_err(|e| FrontendError::from(e.to_string()))?;
            let cell = &device_state.cells[cell_idx];
            let roster = cell.active_roster.as_ref().expect("checked");
            let mut relay_b = cell.notary_urls.clone();
            if relay_b.len() > 1 {
                relay_b.rotate_left(1);
            }
            let req = LockBatchRequest {
                version: 1,
                items: vec![LockBatchItem {
                    anchor_params: active.params.clone(),
                    lock_entry: entry,
                    initial_allowance: 0,
                    qc_hint: None,
                }],
                stamp_attachment: None,
            };
            match submit_hmnn_state_lock(&relay_b, &req, roster, lock_timeout).await {
                StateAnchorSubmitOutcome::Committed(_) => {
                    anchor_state.active = anchor_state.pending_next.take();
                    anchor_dirty = true;
                    result.submitted_hop = true;
                    result.rotated = true;
                }
                StateAnchorSubmitOutcome::Conflict409 => {
                    handle_anchor_conflict_409(
                        state,
                        app,
                        &session,
                        pw,
                        cell,
                        &active,
                        &identity,
                        &local_record,
                        &local_instance_id,
                        local_epoch,
                        local_tx_nonce,
                        now_utc_secs,
                        lock_timeout,
                        &mut result,
                    )
                    .await?;
                    return Ok(result);
                }
                StateAnchorSubmitOutcome::CellDraining410 => {
                    // Promote directly to replacement `pending_next` when old cell refuses writes.
                    if next_anchor.params.network_id != active.params.network_id {
                        anchor_state.active = anchor_state.pending_next.take();
                        anchor_dirty = true;
                        result.rotated = true;
                    }
                }
                StateAnchorSubmitOutcome::Unavailable(reason) => {
                    result.errors.push(reason);
                }
            }
        } else if local_changed && depth < 255 {
            // Normal 0-stamp linear hop (`has_change = 0`, `pow_nonce = 0`).
            let payload = payload_from_seal(
                &local_record.seal,
                &local_instance_id,
                local_is_seed_recovery,
                None,
            );
            let entry = build_next_state_anchor_entry(
                &identity,
                &active.params,
                active.seal_epoch,
                active.chain_gen,
                depth,
                &payload,
            )
            .map_err(|e| FrontendError::from(e.to_string()))?;
            let cell = &device_state.cells[cell_idx];
            let roster = cell.active_roster.as_ref().expect("checked");
            let req = LockBatchRequest {
                version: 1,
                items: vec![LockBatchItem {
                    anchor_params: active.params.clone(),
                    lock_entry: entry,
                    initial_allowance: 0,
                    qc_hint: None,
                }],
                stamp_attachment: None,
            };
            match submit_hmnn_state_lock(&cell.notary_urls, &req, roster, lock_timeout).await {
                StateAnchorSubmitOutcome::Committed(qc) => {
                    if let Some(ref mut a) = anchor_state.active {
                        a.last_confirmed_depth = Some(depth + 1);
                        a.last_confirmed_seal_hash = Some(local_seal_hash.clone());
                        a.last_commit_qc = Some(qc);
                        anchor_dirty = true;
                    }
                    result.submitted_hop = true;
                }
                StateAnchorSubmitOutcome::Conflict409 => {
                    handle_anchor_conflict_409(
                        state,
                        app,
                        &session,
                        pw,
                        cell,
                        &active,
                        &identity,
                        &local_record,
                        &local_instance_id,
                        local_epoch,
                        local_tx_nonce,
                        now_utc_secs,
                        lock_timeout,
                        &mut result,
                    )
                    .await?;
                    return Ok(result);
                }
                StateAnchorSubmitOutcome::CellDraining410 => {
                    if let Some(repl_idx) =
                        find_replacement_cell_index(&device_state.cells, &active.params.network_id)
                    {
                        let q = select_grid_retain_until_quarter(now_utc_secs)
                            .map_err(|e| FrontendError::from(e.to_string()))?;
                        let repl_notaries = device_state.cells[repl_idx].notary_urls.clone();
                        if let Ok(GenesisSubmitOutcome::Minted(migrated)) =
                            submit_genesis_state_anchor(
                                &mut device_state.cells[repl_idx],
                                &repl_notaries,
                                &identity,
                                &local_record,
                                &local_seal_hash,
                                &local_instance_id,
                                local_is_seed_recovery,
                                active.seal_epoch,
                                0,
                                q,
                                now_utc_secs,
                                lock_timeout,
                                stamp_r1_timeout,
                                stamp_r2_timeout,
                                &mut cell_state_dirty,
                            )
                            .await
                        {
                            cell_state_dirty = true;
                            anchor_state.pending_next = Some(*migrated);
                            anchor_dirty = true;
                            result.pre_allocated_next = true;
                            // Best-effort baton hop on draining cell if it still accepts terminal writes.
                            let next_anchor = anchor_state.pending_next.clone().expect("set above");
                            let ptr = NextAnchorPointer {
                                next_network_id: next_anchor.params.network_id,
                                next_epoch: next_anchor.seal_epoch,
                                next_gen: next_anchor.chain_gen,
                                next_retain_until_quarter: next_anchor.params.retain_until_quarter,
                            };
                            let baton_payload = payload_from_seal(
                                &local_record.seal,
                                &local_instance_id,
                                local_is_seed_recovery,
                                Some(ptr),
                            );
                            if let Ok(baton_entry) = build_next_state_anchor_entry(
                                &identity,
                                &active.params,
                                active.seal_epoch,
                                active.chain_gen,
                                depth,
                                &baton_payload,
                            ) {
                                let draining_cell = &device_state.cells[cell_idx];
                                let draining_roster =
                                    draining_cell.active_roster.as_ref().expect("checked");
                                let baton_req = LockBatchRequest {
                                    version: 1,
                                    items: vec![LockBatchItem {
                                        anchor_params: active.params.clone(),
                                        lock_entry: baton_entry,
                                        initial_allowance: 0,
                                        qc_hint: None,
                                    }],
                                    stamp_attachment: None,
                                };
                                let _ = submit_hmnn_state_lock(
                                    &draining_cell.notary_urls,
                                    &baton_req,
                                    draining_roster,
                                    lock_timeout,
                                )
                                .await;
                            }
                            anchor_state.active = anchor_state.pending_next.take();
                            result.rotated = true;
                        }
                    } else {
                        result.errors.push(
                            "HMNN cell draining (HTTP 410) and no replacement cell joined"
                                .to_string(),
                        );
                    }
                }
                StateAnchorSubmitOutcome::Unavailable(reason) => {
                    result.errors.push(reason);
                }
            }
        }
    }

    if anchor_dirty || cell_state_dirty {
        let _ = state.with_session(&session, |service| {
            if anchor_dirty {
                save_store(service, STORE_HMNN_STATE_ANCHOR, &anchor_state, pw)?;
            }
            if cell_state_dirty {
                save_hmnn_state_with_service(service, &device_state, pw)?;
            }
            Ok(())
        })?;
    }

    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use curve25519_dalek::{constants::RISTRETTO_BASEPOINT_POINT, scalar::Scalar};
    use ed25519_dalek::SigningKey;
    use human_money_core::humoco_proto::causal::{LockEntry, HOP_ENCRYPTED_PAYLOAD_LEN};
    use human_money_core::humoco_proto::hmnn::http_wire::{
        StampChallengeRequest, StampIssueRequest,
    };
    use human_money_core::humoco_proto::hmnn::{
        compute_stamp_message, derive_tweaked_pubkey, derive_tweaked_secret,
        issuer_sign_blinded_clause, issuer_start_blind_session, verify_cell_stamp,
        BatchLockOutcome, BlindedClauseRequest, CellGenesis, CellMode, CommitQc, DelegationCert,
        HmnnAnchorParams, IssuerSessionNonces, OnboardingIssuerEntry, OnboardingManifest,
        OperatorEntry, QuorumSigBundle, RoamingDebitReceipt, RoamingIssuerCert, RoamingPass,
        RosterCheckpoint, StampPurpose, ROAMING_PURPOSE_BOTH,
    };
    use human_money_core::services::hmnn_client::StoredRoamingPass;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex as StdMutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use crate::services::fs_helpers::TempDirGuard;

    fn now_oct_2026() -> u64 {
        1_795_000_000
    }

    async fn spawn_one_shot_http_server(
        responder: impl Fn(String, Vec<u8>) -> (u16, &'static str, Vec<u8>) + Send + Sync + 'static,
    ) -> (String, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let responder = Arc::new(responder);
        let handle = tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let rsp_fn = Arc::clone(&responder);
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 65_536];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    let raw = &buf[..n];
                    let header_end = raw
                        .windows(4)
                        .position(|w| w == b"\r\n\r\n")
                        .unwrap_or(raw.len());
                    let head = String::from_utf8_lossy(&raw[..header_end]);
                    let path = head
                        .lines()
                        .next()
                        .and_then(|l| l.split_whitespace().nth(1))
                        .unwrap_or("/")
                        .to_string();
                    let content_len: usize = head
                        .lines()
                        .find_map(|l| {
                            let lower = l.to_ascii_lowercase();
                            lower
                                .strip_prefix("content-length:")
                                .and_then(|v| v.trim().parse().ok())
                        })
                        .unwrap_or(0);
                    let mut body = if header_end + 4 <= raw.len() {
                        raw[header_end + 4..].to_vec()
                    } else {
                        Vec::new()
                    };
                    while body.len() < content_len {
                        let mut tmp = vec![0u8; 4096];
                        let k = sock.read(&mut tmp).await.unwrap_or(0);
                        if k == 0 {
                            break;
                        }
                        body.extend_from_slice(&tmp[..k]);
                    }
                    let (code, ctype, resp_body) = rsp_fn(path, body);
                    let header = format!(
                        "HTTP/1.1 {code} OK\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        resp_body.len()
                    );
                    let _ = sock.write_all(header.as_bytes()).await;
                    let _ = sock.write_all(&resp_body).await;
                });
            }
        });
        (format!("http://{addr}"), handle)
    }

    fn make_signed_onboarding(now: u64) -> ([u8; 32], SigningKey, OnboardingResponse) {
        let gov_sk = SigningKey::from_bytes(&[10; 32]);
        let lock_sk = SigningKey::from_bytes(&[11; 32]);
        let root_sk = SigningKey::from_bytes(&[12; 32]);
        let r0 = RosterCheckpoint {
            network_id: [0u8; 32],
            epoch_id: 0,
            prev_roster_hash: [0u8; 32],
            protocol_version: 1,
            key_suite: 1,
            cell_mode: CellMode::Active,
            drain_until_quarter: 0,
            issued_at: now,
            roster_valid_until: (Utc::now().timestamp().max(0) as u64) + 30 * 86_400,
            notice_published_at: 0,
            root_stamp_pub: root_sk.verifying_key().to_bytes(),
            prev_root_stamp_pub: None,
            min_cert_seq: 1,
            max_retention_quarters: 44,
            cell_daily_own_cap: 10_000,
            cell_global_foreign_cap: 8_192,
            custom_partner_caps: Vec::new(),
            revoked_servers: Vec::new(),
            revoked_roaming_origins: Vec::new(),
            snapshot_root: [0u8; 32],
            operators: vec![OperatorEntry {
                gov_pub: gov_sk.verifying_key().to_bytes(),
                lock_pub: lock_sk.verifying_key().to_bytes(),
                base_url: "http://127.0.0.1:9999".to_string(),
            }],
            gov_quorum_sigs: QuorumSigBundle {
                signer_bitmap: 0,
                sigs: Vec::new(),
            },
        };
        let genesis =
            CellGenesis::create_signed(now, [7; 32], "Test-Zelle".to_string(), r0, &[&gov_sk])
                .unwrap();
        let net_id = genesis.verify().unwrap();
        let active_roster = genesis.initial_roster.clone();

        let manifest = OnboardingManifest::create_signed(
            net_id,
            1,
            now,
            0,
            "Test-Zelle".to_string(),
            vec![OnboardingIssuerEntry {
                server_id: 1,
                issuer_url: "http://127.0.0.1:1".to_string(),
                topup_url: Some("https://topup.example/cell".to_string()),
                register_url: Some("https://reg.example/cell".to_string()),
            }],
            &root_sk,
        )
        .unwrap();

        (
            net_id,
            root_sk,
            OnboardingResponse {
                genesis,
                active_roster,
                roster_chain: Vec::new(),
                latest_heartbeat: None,
                manifest: Some(manifest),
            },
        )
    }

    #[tokio::test]
    async fn wp42_onboarding_joins_persists_device_state_and_blocks_phishing_network_id() {
        let dir = TempDirGuard(crate::test_support::temp_test_dir("wp42_join_cell"));
        let pw = "pw-join";
        let mut svc = crate::test_support::setup_test_app(
            &dir.0,
            "Alice",
            crate::test_support::ALICE_PHRASE,
            pw,
        );
        svc.unlock_session(pw, 600).unwrap();
        let state = crate::test_support::create_test_state(svc);
        let now = now_oct_2026();
        let (net_id, _root_sk, onb) = make_signed_onboarding(now);

        let (url, srv) = spawn_one_shot_http_server(move |path, _| {
            assert_eq!(path, "/v1/onboarding");
            (200, "application/json", serde_json::to_vec(&onb).unwrap())
        })
        .await;

        let wrong_net = [0xFFu8; 32];
        let phish_uri = format!("humoco://cell?net={}&url={url}", hex::encode(wrong_net));
        let phish_err = join_hmnn_cell_impl(phish_uri, Some(pw.to_string()), &state)
            .await
            .unwrap_err();
        assert!(
            phish_err.message.contains("does not match"),
            "unexpected phish error: {phish_err:?}"
        );
        assert!(list_hmnn_cells_impl(&state).unwrap().is_empty());

        let good_uri = format!("humoco://cell?net={}&url={url}", hex::encode(net_id));
        let joined = join_hmnn_cell_impl(good_uri, Some(pw.to_string()), &state)
            .await
            .unwrap();
        assert_eq!(joined.network_id_hex, hex::encode(net_id));
        assert_eq!(joined.cell_name, "Test-Zelle");
        assert_eq!(list_hmnn_cells_impl(&state).unwrap().len(), 1);
        srv.abort();
    }

    async fn build_roaming_failover_fixture(
        now: u64,
        sign_409_receipt: bool,
    ) -> (
        [u8; 32],
        u16,
        [u8; 32],
        HmnnCellAccount,
        Arc<AtomicUsize>,
        tokio::task::JoinHandle<()>,
    ) {
        let month = epoch_month_of_utc_secs(now).unwrap();
        let root_sk = SigningKey::from_bytes(&[20; 32]);
        let root_pub = root_sk.verifying_key().to_bytes();
        let roam_sk = SigningKey::from_bytes(&[21; 32]);
        let base_sk = Scalar::from(7_777u64);
        let base_pub = (base_sk * RISTRETTO_BASEPOINT_POINT).compress().to_bytes();
        let net_id = [0x33u8; 32];

        let cert2 = DelegationCert::create_signed(
            net_id,
            2,
            1,
            month,
            month + 2,
            2_500,
            base_pub,
            &root_sk,
        )
        .unwrap();
        let cert2_hex = hex::encode(cert2.to_bytes().unwrap());

        let origin_roam = RoamingIssuerCert::create_signed(
            net_id,
            1,
            1,
            month,
            month + 2,
            25_000,
            roam_sk.verifying_key().to_bytes(),
            &root_sk,
        )
        .unwrap();
        let origin_roam_hex = hex::encode(origin_roam.to_bytes().unwrap());
        let holder_sk = SigningKey::from_bytes(&[23; 32]);
        let pass = RoamingPass::create_signed(
            net_id,
            1,
            2,
            1,
            [0x44; 16],
            512,
            ROAMING_PURPOSE_BOTH,
            month,
            month + 1,
            holder_sk.verifying_key().to_bytes(),
            &roam_sk,
        )
        .unwrap();

        let seq_state = Arc::new(StdMutex::new(0u32));
        let challenge_calls = Arc::new(AtomicUsize::new(0));
        let challenge_calls_srv = Arc::clone(&challenge_calls);
        let sessions = Arc::new(StdMutex::new(std::collections::HashMap::<
            [u8; 16],
            IssuerSessionNonces,
        >::new()));
        let cert_for_srv = cert2_hex.clone();
        let pass_for_srv = pass.clone();
        let holder_sk_for_srv = holder_sk.clone();
        let (s2_url, srv2) = spawn_one_shot_http_server(move |path, body| {
            if path == "/v1/stamp/challenge" {
                challenge_calls_srv.fetch_add(1, Ordering::SeqCst);
                let req: StampChallengeRequest = serde_json::from_slice(&body).unwrap();
                let p = StampPurpose::from_u8(req.purpose).unwrap();
                let mut rng = rand::thread_rng();
                let (cset, nonces) =
                    issuer_start_blind_session(&mut rng, p, req.epoch_month, req.weight_class);
                sessions.lock().unwrap().insert(cset.session_id, nonces);
                let chal = StampChallengeResponse {
                    session_id: hex::encode(cset.session_id),
                    commitments: cset.commitments.map(hex::encode),
                    delegation_cert: cert_for_srv.clone(),
                };
                return (200, "application/json", serde_json::to_vec(&chal).unwrap());
            }
            let ireq: StampIssueRequest = serde_json::from_slice(&body).unwrap();
            let mut cur_seq = seq_state.lock().unwrap();
            if *cur_seq == 0 {
                *cur_seq = 1;
                let last_debit_receipt = if sign_409_receipt {
                    Some(RoamingDebitReceipt::create_signed(
                        pass_for_srv.pass_id,
                        2,
                        1,
                        16,
                        [0x99; 16],
                        &holder_sk_for_srv,
                    ))
                } else {
                    None
                };
                let err_b = HmnnErrorBody {
                    error: "roaming_seq_mismatch".to_string(),
                    message: "seq ahead".to_string(),
                    retry_after: None,
                    min_entry_hex: None,
                    max_entry_hex: None,
                    last_debit_seq: Some(1),
                    last_cumulative_spent: Some(16),
                    remaining_units: Some(496),
                    last_debit_receipt,
                };
                return (409, "application/json", serde_json::to_vec(&err_b).unwrap());
            }
            let b_bytes = hex::decode(&ireq.blinded_msg).unwrap();
            let blinded = BlindedClauseRequest::from_bytes(&b_bytes).unwrap();
            let issuer_nonces = sessions
                .lock()
                .unwrap()
                .remove(&blinded.session_id)
                .unwrap();
            let purpose = StampPurpose::from_u8(ireq.purpose).unwrap();
            let x_attr =
                derive_tweaked_secret(&base_sk, purpose, ireq.epoch_month, ireq.weight_class);
            let mut rng = rand::thread_rng();
            let sig =
                issuer_sign_blinded_clause(&mut rng, issuer_nonces, &x_attr, &blinded).unwrap();
            let resp = StampIssueResponse {
                delegation_cert: cert_for_srv.clone(),
                blind_sig: hex::encode(sig.to_bytes()),
            };
            (200, "application/json", serde_json::to_vec(&resp).unwrap())
        })
        .await;

        let cell = HmnnCellAccount {
            network_id: net_id,
            cell_name: "Failover".to_string(),
            cell_tier: 1,
            root_stamp_pub: root_pub,
            prev_root_stamp_pub: None,
            notary_urls: Vec::new(),
            primary_server_id: 1,
            issuers: vec![
                HmnnIssuerEndpoint {
                    server_id: 1,
                    issuer_url: "http://127.0.0.1:1".to_string(),
                    topup_url: None,
                    register_url: None,
                },
                HmnnIssuerEndpoint {
                    server_id: 2,
                    issuer_url: s2_url,
                    topup_url: None,
                    register_url: None,
                },
            ],
            auth_token: "tok1".to_string(),
            initial_granted_units: 512,
            total_available_units: 512,
            escrowed_units: 512,
            overdraft_debt_units: 0,
            cert_valid_until_month: month + 2,
            roaming_passes: vec![StoredRoamingPass {
                origin_roam_cert_hex: origin_roam_hex,
                pass,
                holder_sk_bytes: [23; 32],
                last_debit_seq: 0,
                last_cumulative_spent: 0,
                voided: false,
            }],
            pending_retry: None,
            active_roster: None,
            joined_at_utc: now,
            last_quota_refresh_utc: now,
        };
        (net_id, month, base_pub, cell, challenge_calls, srv2)
    }

    #[tokio::test]
    async fn wp42_roaming_failover_and_409_seq_resync_succeeds() {
        let now = now_oct_2026();
        let (net_id, month, base_pub, mut cell, challenge_calls, srv2) =
            build_roaming_failover_fixture(now, true).await;
        let out = acquire_hmnn_stamp_with_failover_http(
            &mut cell,
            &net_id,
            &[0x55; 32],
            StampPurpose::Postage,
            16,
            now,
            Duration::from_millis(450),
            Duration::from_millis(2_000),
        )
        .await;
        match out {
            HmnnStampFailoverOutcome::Acquired {
                used_server_id,
                via_roaming,
                attachment,
            } => {
                assert_eq!(used_server_id, 2);
                assert!(via_roaming);
                assert_eq!(challenge_calls.load(Ordering::SeqCst), 1);
                assert_eq!(cell.roaming_passes[0].last_debit_seq, 2);
                assert_eq!(cell.roaming_passes[0].last_cumulative_spent, 32);
                let p_attr =
                    derive_tweaked_pubkey(&base_pub, StampPurpose::Postage, month, 16).unwrap();
                let msg_h =
                    compute_stamp_message(&net_id, &[0x55; 32], StampPurpose::Postage, month, 16);
                assert!(verify_cell_stamp(p_attr, &msg_h, &attachment.cell_stamp).is_ok());
            }
            HmnnStampFailoverOutcome::OfflineYellow { reason } => {
                panic!("expected roaming failover success, got OfflineYellow: {reason}")
            }
        }
        srv2.abort();
    }

    #[tokio::test]
    async fn wp42_roaming_unsigned_409_rejected_without_advancing_counters() {
        let now = now_oct_2026();
        let (net_id, _month, _base_pub, mut cell, challenge_calls, srv2) =
            build_roaming_failover_fixture(now, false).await;
        let out = acquire_hmnn_stamp_with_failover_http(
            &mut cell,
            &net_id,
            &[0x55; 32],
            StampPurpose::Postage,
            16,
            now,
            Duration::from_millis(450),
            Duration::from_millis(2_000),
        )
        .await;
        match out {
            HmnnStampFailoverOutcome::OfflineYellow { reason } => {
                assert!(
                    reason.contains("rejected 409 resync"),
                    "unexpected unsigned 409 reason: {reason}"
                );
            }
            other => panic!("expected OfflineYellow on unsigned 409, got {other:?}"),
        }
        assert_eq!(challenge_calls.load(Ordering::SeqCst), 1);
        assert_eq!(cell.roaming_passes[0].last_debit_seq, 0);
        assert_eq!(cell.roaming_passes[0].last_cumulative_spent, 0);
        srv2.abort();
    }

    #[tokio::test]
    async fn wp42_offline_yellow_when_all_issuers_unreachable() {
        let now = now_oct_2026();
        let (net_id, _month, _base_pub, mut cell, _calls, srv2) =
            build_roaming_failover_fixture(now, true).await;
        srv2.abort();
        let off = acquire_hmnn_stamp_with_failover_http(
            &mut cell,
            &net_id,
            &[0x55; 32],
            StampPurpose::Postage,
            16,
            now,
            Duration::from_millis(150),
            Duration::from_millis(500),
        )
        .await;
        assert!(matches!(
            off,
            HmnnStampFailoverOutcome::OfflineYellow { .. }
        ));
    }

    #[tokio::test]
    async fn wp42_notary_lock_hedging_submits_to_lock_quorum_with_item() {
        let net_id = [0x41u8; 32];
        let slot = [0x11u8; 32];
        let item =
            human_money_core::humoco_proto::hmnn::http_wire::LockBatchItem {
                anchor_params: HmnnAnchorParams {
                    network_id: net_id,
                    creator_root_pub: [0x22; 32],
                    retain_until_quarter:
                        human_money_core::humoco_proto::retention::encode_quarter(2028, 4).unwrap(),
                },
                lock_entry: LockEntry {
                    slot,
                    parent_slot: [0u8; 32],
                    output_branch: 0,
                    depth: 0,
                    child_lock: [0x33; 32],
                    sender_pubkey: [0x44; 32],
                    receiver_pubkey_hash: [0x55; 32],
                    change_pubkey_hash: None,
                    causal_sig: [0x66; 64],
                    root_mig_sig: Some([0x77; 64]),
                    encrypted_payload: [0x88; HOP_ENCRYPTED_PAYLOAD_LEN],
                    pow_nonce: 0,
                },
                initial_allowance: 127,
                qc_hint: None,
            };
        let req = LockBatchRequest {
            version: 1,
            items: vec![item.clone()],
            stamp_attachment: None,
        };
        let seen_paths = Arc::new(StdMutex::new(Vec::<String>::new()));
        let seen_paths_srv = Arc::clone(&seen_paths);
        let entry_hash = item.lock_entry.entry_hash().unwrap();
        let mock_resp = LockBatchResponse {
            version: 1,
            epoch_id: 2,
            results: vec![BatchLockOutcome::CommitQc(CommitQc {
                network_id: net_id,
                epoch_id: 2,
                slot,
                entry_hash,
                quorum_sigs: QuorumSigBundle {
                    signer_bitmap: 1,
                    sigs: vec![[0xAA; 64]],
                },
            })],
        };
        let mock_bytes = mock_resp.to_bytes().unwrap();
        let (url, srv) = spawn_one_shot_http_server(move |path, body| {
            seen_paths_srv.lock().unwrap().push(path.clone());
            assert_eq!(path, ROUTE_LOCK_QUORUM);
            let parsed = LockBatchRequest::from_bytes(&body).unwrap();
            assert_eq!(parsed.items.len(), 1);
            (200, "application/octet-stream", mock_bytes.clone())
        })
        .await;

        let out = submit_hmnn_lock_with_hedging_http(
            std::slice::from_ref(&url),
            &req,
            Duration::from_millis(50),
            Duration::from_millis(1_000),
        )
        .await;
        match out {
            HmnnLockHedgeOutcome::Committed {
                response,
                notary_url,
            } => {
                assert_eq!(notary_url, url);
                assert_eq!(response, mock_resp);
            }
            HmnnLockHedgeOutcome::OfflineYellow { reason } => {
                panic!("expected Committed on {ROUTE_LOCK_QUORUM}, got OfflineYellow: {reason}");
            }
        }
        assert_eq!(seen_paths.lock().unwrap().as_slice(), &[ROUTE_LOCK_QUORUM]);
        srv.abort();
    }

    fn build_two_issuer_manifest(
        net_id: [u8; 32],
        now: u64,
        primary_url: String,
        root_sk: &SigningKey,
    ) -> OnboardingManifest {
        OnboardingManifest::create_signed(
            net_id,
            2,
            now,
            0,
            "Test-Zelle".to_string(),
            vec![
                OnboardingIssuerEntry {
                    server_id: 1,
                    issuer_url: primary_url,
                    topup_url: None,
                    register_url: None,
                },
                OnboardingIssuerEntry {
                    server_id: 2,
                    issuer_url: "http://127.0.0.1:2".to_string(),
                    topup_url: None,
                    register_url: None,
                },
            ],
            root_sk,
        )
        .unwrap()
    }

    #[tokio::test]
    async fn wp42_claim_verifies_passes_sets_escrow_and_rejects_forged_sig() {
        let dir = TempDirGuard(crate::test_support::temp_test_dir("wp42_claim_verify"));
        let pw = "pw-claim-verify";
        let mut svc = crate::test_support::setup_test_app(
            &dir.0,
            "Alice",
            crate::test_support::ALICE_PHRASE,
            pw,
        );
        svc.unlock_session(pw, 600).unwrap();
        let state = crate::test_support::create_test_state(svc);
        let now = Utc::now().timestamp().max(0) as u64;
        let month = epoch_month_of_utc_secs(now).unwrap();
        let (net_id, root_sk, mut onb) = make_signed_onboarding(now);
        let roam_sk = SigningKey::from_bytes(&[31; 32]);
        let origin_roam = RoamingIssuerCert::create_signed(
            net_id,
            1,
            1,
            month,
            month + 2,
            50_000,
            roam_sk.verifying_key().to_bytes(),
            &root_sk,
        )
        .unwrap();
        let origin_hex = hex::encode(origin_roam.to_bytes().unwrap());

        let origin_bad = origin_hex.clone();
        let (bad_claim_url, bad_claim_srv) = spawn_one_shot_http_server(move |path, body| {
            assert_eq!(path, "/v1/stamp/claim");
            let req: StampClaimRequest = serde_json::from_slice(&body).unwrap();
            let bad_sk = SigningKey::from_bytes(&[99; 32]);
            let bad_pass = RoamingPass::create_signed(
                net_id,
                1,
                req.roaming_targets[0],
                1,
                [0x55; 16],
                100,
                ROAMING_PURPOSE_BOTH,
                month,
                month + 1,
                req.holder_pubs[0],
                &bad_sk,
            )
            .unwrap();
            let resp = StampClaimResponse {
                auth_token: "tok".to_string(),
                initial_units: 500,
                escrowed_units: 100,
                topup_url: None,
                origin_roam_cert_hex: Some(origin_bad.clone()),
                roaming_passes: vec![bad_pass],
            };
            (200, "application/json", serde_json::to_vec(&resp).unwrap())
        })
        .await;
        onb.manifest = Some(build_two_issuer_manifest(
            net_id,
            now,
            bad_claim_url,
            &root_sk,
        ));
        let onb_bad = onb.clone();
        let (bad_onb_url, bad_onb_srv) = spawn_one_shot_http_server(move |path, _| {
            assert_eq!(path, "/v1/onboarding");
            (
                200,
                "application/json",
                serde_json::to_vec(&onb_bad).unwrap(),
            )
        })
        .await;
        let bad_uri = format!(
            "humoco://cell?net={}&url={bad_onb_url}&claim=BAD",
            hex::encode(net_id)
        );
        let forged_err = join_hmnn_cell_impl(bad_uri, Some(pw.to_string()), &state)
            .await
            .unwrap_err();
        assert!(
            forged_err.message.contains("Invalid") || forged_err.message.contains("signature"),
            "expected forged roaming pass rejection, got {forged_err:?}"
        );
        bad_onb_srv.abort();
        bad_claim_srv.abort();

        let roam_sk_srv = roam_sk.clone();
        let origin_good = origin_hex.clone();
        let (good_claim_url, good_claim_srv) = spawn_one_shot_http_server(move |path, body| {
            assert_eq!(path, "/v1/stamp/claim");
            let req: StampClaimRequest = serde_json::from_slice(&body).unwrap();
            let pass = RoamingPass::create_signed(
                net_id,
                1,
                req.roaming_targets[0],
                1,
                [0x66; 16],
                240,
                ROAMING_PURPOSE_BOTH,
                month,
                month + 2,
                req.holder_pubs[0],
                &roam_sk_srv,
            )
            .unwrap();
            let resp = StampClaimResponse {
                auth_token: "claim-tok".to_string(),
                initial_units: 1_000,
                escrowed_units: 240,
                topup_url: None,
                origin_roam_cert_hex: Some(origin_good.clone()),
                roaming_passes: vec![pass],
            };
            (200, "application/json", serde_json::to_vec(&resp).unwrap())
        })
        .await;
        onb.manifest = Some(build_two_issuer_manifest(
            net_id,
            now,
            good_claim_url,
            &root_sk,
        ));
        let onb_good = onb;
        let (onb_url, onb_srv) = spawn_one_shot_http_server(move |path, _| {
            assert_eq!(path, "/v1/onboarding");
            (
                200,
                "application/json",
                serde_json::to_vec(&onb_good).unwrap(),
            )
        })
        .await;
        let good_uri = format!(
            "humoco://cell?net={}&url={onb_url}&claim=INV1",
            hex::encode(net_id)
        );
        let summary = join_hmnn_cell_impl(good_uri, Some(pw.to_string()), &state)
            .await
            .unwrap();
        assert_eq!(summary.escrowed_units, 240);
        assert_eq!(summary.active_roaming_pass_count, 1);
        onb_srv.abort();
        good_claim_srv.abort();
    }

    #[allow(clippy::too_many_arguments)]
    fn seed_cell_with_roaming_passes(
        state: &AppState,
        pw: &str,
        net_id: [u8; 32],
        root_pub: [u8; 32],
        p1_url: String,
        month: u16,
        now: u64,
        passes: Vec<StoredRoamingPass>,
    ) {
        let mut s = state
            .authorize_and_lock(RequiredAccess::Unlocked, Some(pw))
            .unwrap();
        let mut dev = load_hmnn_state_with_service(&mut s, Some(pw)).unwrap();
        dev.cells.push(HmnnCellAccount {
            network_id: net_id,
            cell_name: "SelectiveQuota".to_string(),
            cell_tier: 1,
            root_stamp_pub: root_pub,
            prev_root_stamp_pub: None,
            notary_urls: Vec::new(),
            primary_server_id: 1,
            issuers: vec![
                HmnnIssuerEndpoint {
                    server_id: 1,
                    issuer_url: p1_url,
                    topup_url: None,
                    register_url: None,
                },
                HmnnIssuerEndpoint {
                    server_id: 2,
                    issuer_url: "http://127.0.0.1:2".to_string(),
                    topup_url: None,
                    register_url: None,
                },
                HmnnIssuerEndpoint {
                    server_id: 3,
                    issuer_url: "http://127.0.0.1:3".to_string(),
                    topup_url: None,
                    register_url: None,
                },
            ],
            auth_token: "tok".to_string(),
            initial_granted_units: 1_000,
            total_available_units: 1_000,
            escrowed_units: 120,
            overdraft_debt_units: 0,
            cert_valid_until_month: month + 2,
            roaming_passes: passes,
            pending_retry: None,
            active_roster: None,
            joined_at_utc: now,
            last_quota_refresh_utc: now,
        });
        save_hmnn_state_with_service(&mut s, &dev, Some(pw)).unwrap();
    }

    #[tokio::test]
    async fn wp42_quota_skips_covered_targets_and_prunes_expired_passes() {
        let dir = TempDirGuard(crate::test_support::temp_test_dir("wp42_quota_prune"));
        let pw = "pw-quota-prune";
        let mut svc = crate::test_support::setup_test_app(
            &dir.0,
            "Alice",
            crate::test_support::ALICE_PHRASE,
            pw,
        );
        svc.unlock_session(pw, 600).unwrap();
        let state = crate::test_support::create_test_state(svc);
        let now = now_oct_2026();
        let month = epoch_month_of_utc_secs(now).unwrap();
        let (net_id, root_sk, _onb) = make_signed_onboarding(now);
        let roam_sk = SigningKey::from_bytes(&[32; 32]);
        let origin_roam = RoamingIssuerCert::create_signed(
            net_id,
            1,
            1,
            month,
            month + 2,
            50_000,
            roam_sk.verifying_key().to_bytes(),
            &root_sk,
        )
        .unwrap();
        let origin_hex = hex::encode(origin_roam.to_bytes().unwrap());
        let h2_sk = SigningKey::from_bytes(&[33; 32]);
        let h3_sk = SigningKey::from_bytes(&[34; 32]);
        let covered_p2 = RoamingPass::create_signed(
            net_id,
            1,
            2,
            1,
            [0x22; 16],
            120,
            ROAMING_PURPOSE_BOTH,
            month,
            month + 2,
            h2_sk.verifying_key().to_bytes(),
            &roam_sk,
        )
        .unwrap();
        let expired_p3 = RoamingPass::create_signed(
            net_id,
            1,
            3,
            1,
            [0x33; 16],
            120,
            ROAMING_PURPOSE_BOTH,
            month - 2,
            month - 1,
            h3_sk.verifying_key().to_bytes(),
            &roam_sk,
        )
        .unwrap();

        let quota_targets = Arc::new(StdMutex::new(Vec::<Vec<u16>>::new()));
        let quota_targets_srv = Arc::clone(&quota_targets);
        let roam_sk_srv = roam_sk.clone();
        let origin_srv = origin_hex.clone();
        let (p1_url, p1_srv) = spawn_one_shot_http_server(move |path, body| {
            assert_eq!(path, "/v1/stamp/quota");
            let req: StampQuotaRequest = serde_json::from_slice(&body).unwrap();
            quota_targets_srv
                .lock()
                .unwrap()
                .push(req.roaming_targets.clone());
            let new_p3 = RoamingPass::create_signed(
                net_id,
                1,
                req.roaming_targets[0],
                1,
                [0x44; 16],
                120,
                ROAMING_PURPOSE_BOTH,
                month,
                month + 2,
                req.holder_pubs[0],
                &roam_sk_srv,
            )
            .unwrap();
            let resp = StampQuotaResponse {
                total_available_units: 760,
                escrowed_units: 240,
                overdraft_debt_units: 0,
                cert_valid_until_month: month + 2,
                next_cert_valid_until_month: None,
                topup_url: None,
                origin_roam_cert_hex: Some(origin_srv.clone()),
                roaming_passes: vec![new_p3],
            };
            (200, "application/json", serde_json::to_vec(&resp).unwrap())
        })
        .await;

        seed_cell_with_roaming_passes(
            &state,
            pw,
            net_id,
            root_sk.verifying_key().to_bytes(),
            p1_url,
            month,
            now,
            vec![
                StoredRoamingPass {
                    origin_roam_cert_hex: origin_hex.clone(),
                    pass: covered_p2,
                    holder_sk_bytes: h2_sk.to_bytes(),
                    last_debit_seq: 0,
                    last_cumulative_spent: 0,
                    voided: false,
                },
                StoredRoamingPass {
                    origin_roam_cert_hex: origin_hex,
                    pass: expired_p3,
                    holder_sk_bytes: h3_sk.to_bytes(),
                    last_debit_seq: 0,
                    last_cumulative_spent: 0,
                    voided: false,
                },
            ],
        );

        let summary = refresh_hmnn_cell_at(hex::encode(net_id), Some(pw.to_string()), &state, now)
            .await
            .unwrap();
        assert_eq!(quota_targets.lock().unwrap().as_slice(), &[vec![3]]);
        assert_eq!(summary.escrowed_units, 240);
        assert_eq!(summary.active_roaming_pass_count, 2);
        p1_srv.abort();
    }

    #[tokio::test]
    async fn wp42_notary_lock_hedging_falls_back_cleanly_to_offline_yellow() {
        let req = LockBatchRequest {
            version: 1,
            items: Vec::new(),
            stamp_attachment: None,
        };
        let out = submit_hmnn_lock_with_hedging_http(
            &[
                "http://127.0.0.1:1".to_string(),
                "http://127.0.0.1:2".to_string(),
            ],
            &req,
            Duration::from_millis(50),
            Duration::from_millis(150),
        )
        .await;
        assert!(matches!(out, HmnnLockHedgeOutcome::OfflineYellow { .. }));
    }

    // =========================================================================
    // Stage 3 Mandatory HMNN N=7 Real-Roster HTTP Loopback Tests (5–8)
    // =========================================================================

    fn make_n7_roster_and_keys(
        network_id: [u8; 32],
        root_stamp_pub: [u8; 32],
        now: u64,
    ) -> (
        Vec<SigningKey>,
        human_money_core::humoco_proto::hmnn::RosterCheckpoint,
    ) {
        use human_money_core::humoco_proto::hmnn::{
            CellMode, OperatorEntry, QuorumSigBundle, RosterCheckpoint,
        };
        let mut pairs: Vec<(OperatorEntry, SigningKey)> = (0..7u8)
            .map(|i| {
                let gov_sk = SigningKey::from_bytes(&[0x10 + i; 32]);
                let lock_sk = SigningKey::from_bytes(&[0x30 + i; 32]);
                (
                    OperatorEntry {
                        gov_pub: gov_sk.verifying_key().to_bytes(),
                        lock_pub: lock_sk.verifying_key().to_bytes(),
                        base_url: format!("https://n{i}.example.org"),
                    },
                    lock_sk,
                )
            })
            .collect();
        pairs.sort_by_key(|(o, _)| o.gov_pub);
        let (ops, lock_sks): (Vec<OperatorEntry>, Vec<SigningKey>) = pairs.into_iter().unzip();
        let roster = RosterCheckpoint {
            network_id,
            epoch_id: 1,
            prev_roster_hash: [0u8; 32],
            protocol_version: 1,
            key_suite: 1,
            cell_mode: CellMode::Active,
            drain_until_quarter: 0,
            issued_at: now,
            roster_valid_until: now + 180 * 86_400,
            notice_published_at: 0,
            root_stamp_pub,
            prev_root_stamp_pub: None,
            min_cert_seq: 1,
            max_retention_quarters: 44,
            snapshot_root: [0u8; 32],
            cell_daily_own_cap: 50_000,
            cell_global_foreign_cap: 50_000,
            custom_partner_caps: vec![],
            revoked_servers: vec![],
            revoked_roaming_origins: vec![],
            operators: ops,
            gov_quorum_sigs: QuorumSigBundle {
                signer_bitmap: 0,
                sigs: vec![],
            },
        };
        (lock_sks, roster)
    }

    fn sign_n7_commit_qc(
        lock_sks: &[SigningKey],
        roster: &human_money_core::humoco_proto::hmnn::RosterCheckpoint,
        entry: &LockEntry,
        now: u64,
    ) -> CommitQc {
        use human_money_core::humoco_proto::hmnn::HmnnShardReceipt;
        let entry_hash = entry.entry_hash().unwrap();
        let lock_pubs: Vec<[u8; 32]> = roster.operators.iter().map(|o| o.lock_pub).collect();
        let receipts: Vec<HmnnShardReceipt> = (0..5u16)
            .map(|idx| {
                HmnnShardReceipt::sign(
                    roster.network_id,
                    roster.epoch_id,
                    entry.slot,
                    entry_hash,
                    now,
                    idx,
                    &lock_sks[usize::from(idx)],
                )
            })
            .collect();
        CommitQc::from_receipts(&lock_pubs, &receipts).unwrap()
    }

    fn make_n7_finalized_slot_view(
        lock_sks: &[SigningKey],
        roster: &human_money_core::humoco_proto::hmnn::RosterCheckpoint,
        entry: LockEntry,
        now: u64,
    ) -> human_money_core::humoco_proto::hmnn::http_wire::AnchorLockSlotView {
        use human_money_core::humoco_proto::hmnn::http_wire::{
            AnchorLockSlotView, WireSlotStateTag,
        };
        let qc = sign_n7_commit_qc(lock_sks, roster, &entry, now);
        AnchorLockSlotView {
            state: WireSlotStateTag::Finalized,
            entry_a: entry,
            entry_b: None,
            commit_qc: Some(qc),
            branch_allowance: 255,
        }
    }

    #[derive(Default)]
    struct MockN7QuorumState {
        slots_by_anchor_hex: std::collections::HashMap<
            String,
            Vec<human_money_core::humoco_proto::hmnn::http_wire::AnchorLockSlotView>,
        >,
        posted_items: Vec<(String, LockEntry, String)>,
        force_lock_http_status: Option<u16>,
        on_lock_409_insert: Option<(
            String,
            Vec<human_money_core::humoco_proto::hmnn::http_wire::AnchorLockSlotView>,
        )>,
        post_409_hits: usize,
    }

    async fn read_full_http_req(
        stream: &mut tokio::net::TcpStream,
    ) -> Option<(String, String, Vec<u8>)> {
        use tokio::io::AsyncReadExt;
        let mut buf = Vec::with_capacity(4096);
        let mut tmp = [0u8; 4096];
        let hdr_end = loop {
            let n = stream.read(&mut tmp).await.ok()?;
            if n == 0 {
                return None;
            }
            buf.extend_from_slice(&tmp[..n]);
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos + 4;
            }
        };
        let hdr_str = String::from_utf8_lossy(&buf[..hdr_end]).to_string();
        let mut lines = hdr_str.split("\r\n");
        let req_line = lines.next()?;
        let mut parts = req_line.split_whitespace();
        let method = parts.next()?.to_string();
        let path = parts.next()?.to_string();
        let content_len = lines
            .find_map(|l| {
                let (k, v) = l.split_once(':')?;
                k.trim()
                    .eq_ignore_ascii_case("content-length")
                    .then(|| v.trim().parse::<usize>().ok())
                    .flatten()
            })
            .unwrap_or(0);
        let mut body = buf[hdr_end..].to_vec();
        while body.len() < content_len {
            let n = stream.read(&mut tmp).await.ok()?;
            if n == 0 {
                break;
            }
            body.extend_from_slice(&tmp[..n]);
        }
        body.truncate(content_len);
        Some((method, path, body))
    }

    async fn spawn_mock_n7_node(
        label: &'static str,
        shared: Arc<StdMutex<MockN7QuorumState>>,
        lock_sks: Vec<SigningKey>,
        roster: human_money_core::humoco_proto::hmnn::RosterCheckpoint,
        root_sk: SigningKey,
        now: u64,
    ) -> (String, tokio::task::JoinHandle<()>) {
        use tokio::io::AsyncWriteExt;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let base_sk = Scalar::from_bytes_mod_order([0x51u8; 32]);
        let base_pub = (base_sk * RISTRETTO_BASEPOINT_POINT).compress().to_bytes();
        let month = epoch_month_of_utc_secs(now).unwrap();
        let del_cert = DelegationCert::create_signed(
            roster.network_id,
            1,
            1,
            month,
            month + 2,
            2_000,
            base_pub,
            &root_sk,
        )
        .unwrap();
        let del_hex = hex::encode(del_cert.to_bytes().unwrap());
        let sessions = Arc::new(StdMutex::new(std::collections::HashMap::<
            [u8; 16],
            IssuerSessionNonces,
        >::new()));

        let handle = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let st = Arc::clone(&shared);
                let lsks = lock_sks.clone();
                let r = roster.clone();
                let dhex = del_hex.clone();
                let sess_map = Arc::clone(&sessions);
                tokio::spawn(async move {
                    let Some((method, path, body)) = read_full_http_req(&mut stream).await else {
                        return;
                    };
                    let path_only = path.split('?').next().unwrap_or(&path);
                    let (status, ctype, resp_body) = match (method.as_str(), path_only) {
                        ("POST", "/v1/stamp/challenge") => {
                            let req: StampChallengeRequest = serde_json::from_slice(&body).unwrap();
                            let p = StampPurpose::from_u8(req.purpose).unwrap();
                            let mut rng = rand::thread_rng();
                            let (cset, nonces) = issuer_start_blind_session(
                                &mut rng,
                                p,
                                req.epoch_month,
                                req.weight_class,
                            );
                            sess_map.lock().unwrap().insert(cset.session_id, nonces);
                            let resp = StampChallengeResponse {
                                session_id: hex::encode(cset.session_id),
                                commitments: cset.commitments.map(hex::encode),
                                delegation_cert: dhex.clone(),
                            };
                            (200, "application/json", serde_json::to_vec(&resp).unwrap())
                        }
                        ("POST", "/v1/stamp/issue") => {
                            let ireq: StampIssueRequest = serde_json::from_slice(&body).unwrap();
                            let b_bytes = hex::decode(&ireq.blinded_msg).unwrap();
                            let blinded = BlindedClauseRequest::from_bytes(&b_bytes).unwrap();
                            let issuer_nonces = sess_map
                                .lock()
                                .unwrap()
                                .remove(&blinded.session_id)
                                .unwrap();
                            let purpose = StampPurpose::from_u8(ireq.purpose).unwrap();
                            let x_attr = derive_tweaked_secret(
                                &base_sk,
                                purpose,
                                ireq.epoch_month,
                                ireq.weight_class,
                            );
                            let mut rng = rand::thread_rng();
                            let sig = issuer_sign_blinded_clause(
                                &mut rng,
                                issuer_nonces,
                                &x_attr,
                                &blinded,
                            )
                            .unwrap();
                            let resp = StampIssueResponse {
                                delegation_cert: dhex.clone(),
                                blind_sig: hex::encode(sig.to_bytes()),
                            };
                            (200, "application/json", serde_json::to_vec(&resp).unwrap())
                        }
                        ("POST", p) if p == ROUTE_LOCK_QUORUM => {
                            let forced = {
                                let mut g = st.lock().unwrap();
                                let code = g.force_lock_http_status;
                                if code == Some(409) {
                                    g.post_409_hits += 1;
                                    if let Some((k, v)) = g.on_lock_409_insert.take() {
                                        g.slots_by_anchor_hex.insert(k, v);
                                    }
                                }
                                code
                            };
                            if let Some(code) = forced {
                                (code, "application/json", b"{\"error\":\"forced\"}".to_vec())
                            } else {
                                let req = LockBatchRequest::from_bytes(&body).unwrap();
                                let item = &req.items[0];
                                let invalid_stamp = if item.lock_entry.depth == 0 {
                                    let stamp = req.stamp_attachment.as_ref().expect(
                                        "depth 0 genesis anchor requires blind CREATE stamp",
                                    );
                                    assert_eq!(stamp.purpose, StampPurpose::Create);
                                    assert_eq!(stamp.weight_class, 256);
                                    let bundle_root = req.bundle_root().unwrap();
                                    let p_attr = derive_tweaked_pubkey(
                                        &base_pub,
                                        stamp.purpose,
                                        stamp.epoch_month,
                                        stamp.weight_class,
                                    )
                                    .unwrap();
                                    let msg_h = compute_stamp_message(
                                        &r.network_id,
                                        &bundle_root,
                                        stamp.purpose,
                                        stamp.epoch_month,
                                        stamp.weight_class,
                                    );
                                    verify_cell_stamp(p_attr, &msg_h, &stamp.cell_stamp).is_err()
                                } else {
                                    false
                                };
                                if invalid_stamp {
                                    (
                                        400,
                                        "application/json",
                                        b"{\"error\":\"invalid_stamp\"}".to_vec(),
                                    )
                                } else {
                                    let anchor_hex = hex::encode(item.anchor_params.anchor_id());
                                    let view = make_n7_finalized_slot_view(
                                        &lsks,
                                        &r,
                                        item.lock_entry.clone(),
                                        now,
                                    );
                                    let qc = view.commit_qc.clone().unwrap();
                                    {
                                        let mut g = st.lock().unwrap();
                                        g.posted_items.push((
                                            label.to_string(),
                                            item.lock_entry.clone(),
                                            anchor_hex.clone(),
                                        ));
                                        g.slots_by_anchor_hex
                                            .entry(anchor_hex)
                                            .or_default()
                                            .push(view);
                                    }
                                    let resp = LockBatchResponse {
                                        version: 1,
                                        epoch_id: r.epoch_id,
                                        results: vec![BatchLockOutcome::CommitQc(qc)],
                                    };
                                    (200, "application/octet-stream", resp.to_bytes().unwrap())
                                }
                            }
                        }
                        ("GET", p) if p.starts_with("/v1/lock/") => {
                            let anchor_hex = p.trim_start_matches("/v1/lock/");
                            let slots = st
                                .lock()
                                .unwrap()
                                .slots_by_anchor_hex
                                .get(anchor_hex)
                                .cloned()
                                .unwrap_or_default();
                            let resp = AnchorLocksResponse {
                                version: 1,
                                epoch_id: r.epoch_id,
                                slots,
                            };
                            (200, "application/octet-stream", resp.to_bytes().unwrap())
                        }
                        _ => (404, "text/plain", b"not found".to_vec()),
                    };
                    let head = format!(
                        "HTTP/1.1 {status} OK\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        resp_body.len()
                    );
                    let _ = stream.write_all(head.as_bytes()).await;
                    let _ = stream.write_all(&resp_body).await;
                    let _ = stream.flush().await;
                });
            }
        });
        (url, handle)
    }

    fn make_n7_cell_account(
        roster: human_money_core::humoco_proto::hmnn::RosterCheckpoint,
        root_pub: [u8; 32],
        notary_urls: Vec<String>,
        issuer_url: String,
        now: u64,
    ) -> HmnnCellAccount {
        let month = epoch_month_of_utc_secs(now).unwrap();
        HmnnCellAccount {
            network_id: roster.network_id,
            root_stamp_pub: root_pub,
            prev_root_stamp_pub: None,
            cell_name: "Test-N7".to_string(),
            cell_tier: 1,
            issuers: vec![HmnnIssuerEndpoint {
                server_id: 1,
                issuer_url,
                topup_url: None,
                register_url: None,
            }],
            notary_urls,
            primary_server_id: 1,
            auth_token: "tok-n7".to_string(),
            initial_granted_units: 1000,
            total_available_units: 1000,
            escrowed_units: 0,
            overdraft_debt_units: 0,
            cert_valid_until_month: month + 2,
            roaming_passes: vec![],
            pending_retry: None,
            active_roster: Some(roster),
            joined_at_utc: now,
            last_quota_refresh_utc: now,
        }
    }

    fn copy_dir_recursive(src: &std::path::Path, dst: &std::path::Path) {
        std::fs::create_dir_all(dst).unwrap();
        for entry in std::fs::read_dir(src).unwrap() {
            let entry = entry.unwrap();
            let to = dst.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                copy_dir_recursive(&entry.path(), &to);
            } else {
                std::fs::copy(entry.path(), to).unwrap();
            }
        }
    }

    #[tokio::test]
    async fn hmnn_n7_live_handover_locks_down_without_postbox() {
        let dir_a = TempDirGuard(crate::test_support::temp_test_dir("hmnn_n7_ho_a"));
        let dir_b = TempDirGuard(crate::test_support::temp_test_dir("hmnn_n7_ho_b"));
        let pw = "pw-n7-ho";
        let now = now_oct_2026();
        let net_id = [0xA1u8; 32];
        let root_sk = SigningKey::from_bytes(&[0xB1u8; 32]);
        let (lock_sks, roster) =
            make_n7_roster_and_keys(net_id, root_sk.verifying_key().to_bytes(), now);
        let shared = Arc::new(StdMutex::new(MockN7QuorumState::default()));
        let (n1_url, n1_srv) = spawn_mock_n7_node(
            "n1",
            Arc::clone(&shared),
            lock_sks.clone(),
            roster.clone(),
            root_sk.clone(),
            now,
        )
        .await;
        let (n2_url, n2_srv) = spawn_mock_n7_node(
            "n2",
            Arc::clone(&shared),
            lock_sks.clone(),
            roster.clone(),
            root_sk.clone(),
            now,
        )
        .await;

        let mut svc_a = crate::test_support::setup_test_app(
            &dir_a.0,
            "Alice",
            crate::test_support::ALICE_PHRASE,
            pw,
        );
        let folder = svc_a.active_profile_folder_name().unwrap();
        svc_a.unlock_session(pw, 600).unwrap();
        let state_a = crate::test_support::create_test_state(svc_a);
        {
            let mut s = state_a.lock_service().unwrap();
            let dev = HmnnDeviceState {
                cells: vec![make_n7_cell_account(
                    roster.clone(),
                    root_sk.verifying_key().to_bytes(),
                    vec![n1_url.clone(), n2_url.clone()],
                    n1_url.clone(),
                    now,
                )],
            };
            save_hmnn_state_with_service(&mut s, &dev, Some(pw)).unwrap();
        }

        // Device A anchors (epoch = 0, gen = 0) with zero Postbox configured.
        let res_a0 = sync_hmnn_wallet_state_anchor_with_options(
            &state_a,
            None,
            Some(pw.to_string()),
            now,
            Duration::from_millis(1_000),
            Duration::from_millis(500),
            Duration::from_millis(1_000),
        )
        .await
        .unwrap();
        assert!(res_a0.submitted_hop);
        assert!(!res_a0.locked_down);

        // Device B performs handover (epoch = 1, foreign instance_id) and anchors on the same N=7 quorum.
        copy_dir_recursive(&dir_a.0, &dir_b.0);
        let mut svc_b = human_money_core::app_service::AppService::new(&dir_b.0).unwrap();
        svc_b
            .handover_to_this_device(&folder, pw, "hmnn-device-b".to_string())
            .unwrap();
        svc_b.unlock_session(pw, 600).unwrap();
        let state_b = crate::test_support::create_test_state(svc_b);
        let res_b = sync_hmnn_wallet_state_anchor_with_options(
            &state_b,
            None,
            Some(pw.to_string()),
            now + 10,
            Duration::from_millis(1_000),
            Duration::from_millis(500),
            Duration::from_millis(1_000),
        )
        .await
        .unwrap();
        assert!(res_b.submitted_hop);
        assert!(!res_b.locked_down);

        // Device A polls HMNN quorum with zero Postbox -> proactively probes (epoch+1, gen=0) -> locks down!
        let res_a1 = sync_hmnn_wallet_state_anchor_with_options(
            &state_a,
            None,
            Some(pw.to_string()),
            now + 20,
            Duration::from_millis(1_000),
            Duration::from_millis(500),
            Duration::from_millis(1_000),
        )
        .await
        .unwrap();
        assert!(res_a1.locked_down);
        assert!(!state_a.lock_service().unwrap().is_wallet_unlocked());
        let fs_a = human_money_core::storage::FileStorage::new(dir_a.0.join(&folder));
        let rec_a = fs_a
            .load_seal(&human_money_core::AuthMethod::Password(pw))
            .unwrap()
            .unwrap();
        assert!(matches!(
            rec_a.lock_reason,
            Some(
                human_money_core::models::seal::SealLockReason::SupersededByHandover {
                    target_epoch: 1,
                    ..
                }
            )
        ));
        n1_srv.abort();
        n2_srv.abort();
    }

    #[tokio::test]
    async fn hmnn_n7_stale_backup_detected_despite_postbox_rollback() {
        let dir = TempDirGuard(crate::test_support::temp_test_dir("hmnn_n7_stale"));
        let pw = "pw-n7-stale";
        let now = now_oct_2026();
        let net_id = [0xA2u8; 32];
        let root_sk = SigningKey::from_bytes(&[0xB2u8; 32]);
        let (lock_sks, roster) =
            make_n7_roster_and_keys(net_id, root_sk.verifying_key().to_bytes(), now);
        let shared = Arc::new(StdMutex::new(MockN7QuorumState::default()));
        let (n1_url, n1_srv) = spawn_mock_n7_node(
            "n1",
            Arc::clone(&shared),
            lock_sks.clone(),
            roster.clone(),
            root_sk.clone(),
            now,
        )
        .await;

        let mut svc = crate::test_support::setup_test_app(
            &dir.0,
            "Alice",
            crate::test_support::ALICE_PHRASE,
            pw,
        );
        svc.unlock_session(pw, 600).unwrap();
        let state = crate::test_support::create_test_state(svc);
        let (identity, local_seal, local_instance_id) = {
            let mut s = state.lock_service().unwrap();
            let dev = HmnnDeviceState {
                cells: vec![make_n7_cell_account(
                    roster.clone(),
                    root_sk.verifying_key().to_bytes(),
                    vec![n1_url.clone()],
                    n1_url.clone(),
                    now,
                )],
            };
            save_hmnn_state_with_service(&mut s, &dev, Some(pw)).unwrap();
            let seal = s.get_current_seal().unwrap().unwrap();
            let (id, inst) = s
                .with_wallet_and_identity(|w, id| (id.clone(), w.local_instance_id.clone()))
                .unwrap();
            (id, seal, inst)
        };

        // Pre-seed a newer same-device hop (tx_nonce + 5) committed by the N=7 quorum.
        let q = select_grid_retain_until_quarter(now).unwrap();
        let params = build_state_anchor_params(
            &identity.signing_key,
            net_id,
            local_seal.payload.epoch,
            0,
            q,
        )
        .unwrap();
        let mut newer_seal = local_seal.clone();
        newer_seal.payload.tx_nonce += 5;
        let newer_payload = payload_from_seal(&newer_seal, &local_instance_id, false, None);
        let genesis = build_genesis_state_anchor_entry(
            &identity,
            &params,
            local_seal.payload.epoch,
            0,
            &newer_payload,
        )
        .unwrap();
        let view = make_n7_finalized_slot_view(&lock_sks, &roster, genesis, now);
        shared
            .lock()
            .unwrap()
            .slots_by_anchor_hex
            .insert(hex::encode(params.anchor_id()), vec![view]);

        let res = sync_hmnn_wallet_state_anchor_with_options(
            &state,
            None,
            Some(pw.to_string()),
            now,
            Duration::from_millis(1_000),
            Duration::from_millis(500),
            Duration::from_millis(1_000),
        )
        .await
        .unwrap();
        assert!(res.stale_backup_detected);
        assert!(!res.locked_down);
        assert!(!res.submitted_hop);
        assert!(shared.lock().unwrap().posted_items.is_empty());

        let mut s = state.lock_service().unwrap();
        assert!(s.is_wallet_unlocked());
        let lc = state
            .get_or_load_internal_lifecycle(&mut s, Some(pw))
            .unwrap();
        assert!(lc.pending_restore_l2_reconciliation);
        assert_eq!(
            lc.wallet_sync_alert.as_ref().map(|a| a.kind.as_str()),
            Some("stale_local_backup")
        );
        n1_srv.abort();
    }

    #[tokio::test]
    async fn hmnn_n7_two_step_rotation_crash_recovery_and_410_cell_switch() {
        let dir = TempDirGuard(crate::test_support::temp_test_dir("hmnn_n7_rot"));
        let pw = "pw-n7-rot";
        let now = now_oct_2026();
        let net1 = [0xA3u8; 32];
        let net2 = [0xA4u8; 32];
        let root_sk = SigningKey::from_bytes(&[0xB3u8; 32]);
        let (lsks1, roster1) =
            make_n7_roster_and_keys(net1, root_sk.verifying_key().to_bytes(), now);
        let (lsks2, roster2) =
            make_n7_roster_and_keys(net2, root_sk.verifying_key().to_bytes(), now);
        let st1 = Arc::new(StdMutex::new(MockN7QuorumState::default()));
        let st2 = Arc::new(StdMutex::new(MockN7QuorumState::default()));
        let (relay_a_url, srv_a) = spawn_mock_n7_node(
            "relay-a",
            Arc::clone(&st1),
            lsks1.clone(),
            roster1.clone(),
            root_sk.clone(),
            now,
        )
        .await;
        let (relay_b_url, srv_b) = spawn_mock_n7_node(
            "relay-b",
            Arc::clone(&st1),
            lsks1.clone(),
            roster1.clone(),
            root_sk.clone(),
            now,
        )
        .await;
        let (cell2_url, srv_c2) = spawn_mock_n7_node(
            "cell2",
            Arc::clone(&st2),
            lsks2.clone(),
            roster2.clone(),
            root_sk.clone(),
            now,
        )
        .await;

        let mut svc = crate::test_support::setup_test_app(
            &dir.0,
            "Alice",
            crate::test_support::ALICE_PHRASE,
            pw,
        );
        svc.unlock_session(pw, 600).unwrap();
        let state = crate::test_support::create_test_state(svc);
        let q = select_grid_retain_until_quarter(now).unwrap();
        {
            let mut s = state.lock_service().unwrap();
            let dev = HmnnDeviceState {
                cells: vec![
                    make_n7_cell_account(
                        roster1.clone(),
                        root_sk.verifying_key().to_bytes(),
                        vec![relay_a_url.clone(), relay_b_url.clone()],
                        relay_a_url.clone(),
                        now,
                    ),
                    make_n7_cell_account(
                        roster2.clone(),
                        root_sk.verifying_key().to_bytes(),
                        vec![cell2_url.clone()],
                        cell2_url.clone(),
                        now,
                    ),
                ],
            };
            save_hmnn_state_with_service(&mut s, &dev, Some(pw)).unwrap();
            let id = s.with_wallet_and_identity(|_, id| id.clone()).unwrap();
            let seal = s.get_current_seal().unwrap().unwrap();
            let seal_hash = seal.compute_hash().unwrap();
            let params0 = build_state_anchor_params(&id.signing_key, net1, 0, 0, q).unwrap();
            let active0 = ActiveHmnnStateAnchor {
                params: params0,
                seal_epoch: 0,
                chain_gen: 0,
                last_confirmed_depth: Some(240),
                last_confirmed_seal_hash: Some(seal_hash),
                last_commit_qc: None,
            };
            save_store(
                &mut s,
                STORE_HMNN_STATE_ANCHOR,
                &WalletStateAnchorState {
                    active: Some(active0),
                    pending_next: None,
                },
                Some(pw),
            )
            .unwrap();
        }

        // Part A1: At depth 240, Step 1 pre-allocates gen=1 on Relay A without emitting a baton hop yet.
        let r1 = sync_hmnn_wallet_state_anchor_with_options(
            &state,
            None,
            Some(pw.to_string()),
            now,
            Duration::from_millis(1_000),
            Duration::from_millis(500),
            Duration::from_millis(1_000),
        )
        .await
        .unwrap();
        assert!(r1.pre_allocated_next);
        assert!(!r1.rotated);
        assert_eq!(st1.lock().unwrap().posted_items[0].0, "relay-a");

        // Part A2: Simulate crash + restart with a new local state -> Step 2 emits baton hop on Relay B.
        {
            let mut s = state.lock_service().unwrap();
            let stored: WalletStateAnchorState =
                load_store_or_default(&mut s, STORE_HMNN_STATE_ANCHOR, Some(pw)).unwrap();
            assert_eq!(stored.pending_next.as_ref().unwrap().chain_gen, 1);
            let mut prefs = state.get_or_load_ui_preferences(&mut s, Some(pw)).unwrap();
            prefs.market_show_unknown = !prefs.market_show_unknown;
            state.save_ui_preferences(&mut s, prefs, Some(pw)).unwrap();
        }
        let r2 = sync_hmnn_wallet_state_anchor_with_options(
            &state,
            None,
            Some(pw.to_string()),
            now + 60,
            Duration::from_millis(1_000),
            Duration::from_millis(500),
            Duration::from_millis(1_000),
        )
        .await
        .unwrap();
        assert!(r2.rotated);
        assert!(r2.submitted_hop);
        assert_eq!(st1.lock().unwrap().posted_items[1].0, "relay-b");
        {
            let mut s = state.lock_service().unwrap();
            let stored: WalletStateAnchorState =
                load_store_or_default(&mut s, STORE_HMNN_STATE_ANCHOR, Some(pw)).unwrap();
            assert_eq!(stored.active.as_ref().unwrap().chain_gen, 1);
            assert!(stored.pending_next.is_none());
        }

        // Part B: Cell 1 returns HTTP 410 cell_draining on next state change -> migrates to Cell 2!
        {
            st1.lock().unwrap().force_lock_http_status = Some(410);
            let mut s = state.lock_service().unwrap();
            let mut prefs = state.get_or_load_ui_preferences(&mut s, Some(pw)).unwrap();
            prefs.market_show_unknown = !prefs.market_show_unknown;
            state.save_ui_preferences(&mut s, prefs, Some(pw)).unwrap();
        }
        let r3 = sync_hmnn_wallet_state_anchor_with_options(
            &state,
            None,
            Some(pw.to_string()),
            now + 120,
            Duration::from_millis(1_000),
            Duration::from_millis(500),
            Duration::from_millis(1_000),
        )
        .await
        .unwrap();
        assert!(r3.rotated, "expected migration to cell 2, got: {r3:?}");
        {
            let mut s = state.lock_service().unwrap();
            let stored: WalletStateAnchorState =
                load_store_or_default(&mut s, STORE_HMNN_STATE_ANCHOR, Some(pw)).unwrap();
            assert_eq!(stored.active.as_ref().unwrap().params.network_id, net2);
        }

        srv_a.abort();
        srv_b.abort();
        srv_c2.abort();
    }

    #[tokio::test]
    async fn hmnn_n7_conflict_409_probes_next_epoch_and_expired_anchor_fails_closed() {
        let dir = TempDirGuard(crate::test_support::temp_test_dir("hmnn_n7_409_exp"));
        let pw = "pw-n7-409";
        let now = now_oct_2026();
        let net_id = [0xA5u8; 32];
        let root_sk = SigningKey::from_bytes(&[0xB5u8; 32]);
        let (lock_sks, roster) =
            make_n7_roster_and_keys(net_id, root_sk.verifying_key().to_bytes(), now);
        let shared = Arc::new(StdMutex::new(MockN7QuorumState::default()));
        let (n1_url, n1_srv) = spawn_mock_n7_node(
            "n1",
            Arc::clone(&shared),
            lock_sks.clone(),
            roster.clone(),
            root_sk.clone(),
            now,
        )
        .await;

        // Part B first: expired anchor (>3 years old) with empty notary response MUST fail closed.
        let mut svc_exp = crate::test_support::setup_test_app(
            &dir.0,
            "Alice",
            crate::test_support::ALICE_PHRASE,
            pw,
        );
        svc_exp.unlock_session(pw, 600).unwrap();
        let state_exp = crate::test_support::create_test_state(svc_exp);
        let old_q = human_money_core::humoco_proto::retention::encode_quarter(2023, 4).unwrap();
        let (identity, local_seal) = {
            let mut s = state_exp.lock_service().unwrap();
            let dev = HmnnDeviceState {
                cells: vec![make_n7_cell_account(
                    roster.clone(),
                    root_sk.verifying_key().to_bytes(),
                    vec![n1_url.clone()],
                    n1_url.clone(),
                    now,
                )],
            };
            save_hmnn_state_with_service(&mut s, &dev, Some(pw)).unwrap();
            let id = s.with_wallet_and_identity(|_, id| id.clone()).unwrap();
            let seal = s.get_current_seal().unwrap().unwrap();
            let params_old =
                build_state_anchor_params(&id.signing_key, net_id, 0, 0, old_q).unwrap();
            save_store(
                &mut s,
                STORE_HMNN_STATE_ANCHOR,
                &WalletStateAnchorState {
                    active: Some(ActiveHmnnStateAnchor {
                        params: params_old,
                        seal_epoch: 0,
                        chain_gen: 0,
                        last_confirmed_depth: None,
                        last_confirmed_seal_hash: None,
                        last_commit_qc: None,
                    }),
                    pending_next: None,
                },
                Some(pw),
            )
            .unwrap();
            (id, seal)
        };
        let res_exp = sync_hmnn_wallet_state_anchor_with_options(
            &state_exp,
            None,
            Some(pw.to_string()),
            now,
            Duration::from_millis(1_000),
            Duration::from_millis(500),
            Duration::from_millis(1_000),
        )
        .await
        .unwrap();
        assert!(res_exp.expired_needs_reconciliation);
        assert!(!res_exp.submitted_hop);
        {
            let mut s = state_exp.lock_service().unwrap();
            let lc = state_exp
                .get_or_load_internal_lifecycle(&mut s, Some(pw))
                .unwrap();
            assert!(lc.pending_restore_l2_reconciliation);
            assert_eq!(
                lc.wallet_sync_alert.as_ref().map(|a| a.kind.as_str()),
                Some("anchor_expired")
            );
        }

        // Part A: 409 Conflict on active anchor submission probes (epoch+1, gen=0) -> SupersededByHandover!
        let cur_q = select_grid_retain_until_quarter(now).unwrap();
        let params_cur =
            build_state_anchor_params(&identity.signing_key, net_id, 0, 0, cur_q).unwrap();
        let params_next =
            build_state_anchor_params(&identity.signing_key, net_id, 1, 0, cur_q).unwrap();
        let mut remote_seal = local_seal.clone();
        remote_seal.payload.epoch = 1;
        let remote_payload = payload_from_seal(&remote_seal, "other-device-409", false, None);
        let remote_genesis =
            build_genesis_state_anchor_entry(&identity, &params_next, 1, 0, &remote_payload)
                .unwrap();
        let remote_view = make_n7_finalized_slot_view(&lock_sks, &roster, remote_genesis, now);
        {
            let mut g = shared.lock().unwrap();
            g.force_lock_http_status = Some(409);
            g.post_409_hits = 0;
            g.on_lock_409_insert = Some((hex::encode(params_next.anchor_id()), vec![remote_view]));
        }
        {
            let mut s = state_exp.lock_service().unwrap();
            save_store(
                &mut s,
                STORE_HMNN_STATE_ANCHOR,
                &WalletStateAnchorState {
                    active: Some(ActiveHmnnStateAnchor {
                        params: params_cur,
                        seal_epoch: 0,
                        chain_gen: 0,
                        last_confirmed_depth: None,
                        last_confirmed_seal_hash: None,
                        last_commit_qc: None,
                    }),
                    pending_next: None,
                },
                Some(pw),
            )
            .unwrap();
        }
        let res_409 = sync_hmnn_wallet_state_anchor_with_options(
            &state_exp,
            None,
            Some(pw.to_string()),
            now,
            Duration::from_millis(1_000),
            Duration::from_millis(500),
            Duration::from_millis(1_000),
        )
        .await
        .unwrap();
        assert_eq!(
            shared.lock().unwrap().post_409_hits,
            1,
            "POST /v1/lock/quorum 409 path must actually execute handle_anchor_conflict_409"
        );
        assert!(res_409.locked_down);
        assert!(!state_exp.lock_service().unwrap().is_wallet_unlocked());
        let fs_exp = human_money_core::storage::FileStorage::new(
            dir.0.join(
                std::fs::read_dir(&dir.0)
                    .unwrap()
                    .filter_map(|e| e.ok())
                    .find(|e| e.path().is_dir())
                    .unwrap()
                    .file_name(),
            ),
        );
        let rec_exp = fs_exp
            .load_seal(&human_money_core::AuthMethod::Password(pw))
            .unwrap()
            .unwrap();
        assert!(matches!(
            rec_exp.lock_reason,
            Some(
                human_money_core::models::seal::SealLockReason::SupersededByHandover {
                    target_epoch: 1,
                    ..
                }
            )
        ));
        n1_srv.abort();
    }

    #[tokio::test]
    async fn hmnn_409_conflict_synchronized_refetch_does_not_lock_down() {
        let dir = TempDirGuard(crate::test_support::temp_test_dir("hmnn_409_sync_ok"));
        let pw = "pw-n7-409-sync";
        let now = now_oct_2026();
        let net_id = [0xA6u8; 32];
        let root_sk = SigningKey::from_bytes(&[0xB6u8; 32]);
        let (lock_sks, roster) =
            make_n7_roster_and_keys(net_id, root_sk.verifying_key().to_bytes(), now);
        let shared = Arc::new(StdMutex::new(MockN7QuorumState::default()));
        let (n1_url, n1_srv) = spawn_mock_n7_node(
            "n1",
            Arc::clone(&shared),
            lock_sks.clone(),
            roster.clone(),
            root_sk.clone(),
            now,
        )
        .await;
        let mut svc = crate::test_support::setup_test_app(
            &dir.0,
            "Alice",
            crate::test_support::ALICE_PHRASE,
            pw,
        );
        svc.unlock_session(pw, 600).unwrap();
        let state = crate::test_support::create_test_state(svc);
        let q = select_grid_retain_until_quarter(now).unwrap();
        let (identity, local_record, local_instance_id, session, cell, active) = {
            let s = state.lock_service().unwrap();
            let cell = make_n7_cell_account(
                roster.clone(),
                root_sk.verifying_key().to_bytes(),
                vec![n1_url.clone()],
                n1_url,
                now,
            );
            let (id, inst) = s
                .with_wallet_and_identity(|w, id| (id.clone(), w.local_instance_id.clone()))
                .unwrap();
            let seal = s.get_current_seal().unwrap().unwrap();
            let rec = LocalSealRecord {
                seal,
                sync_status: SyncStatus::Synced,
                lock_reason: None,
                recent_seals: Vec::new(),
                pinned_backup_hashes: Vec::new(),
                pending_clock_advance: None,
            };
            let params = build_state_anchor_params(&id.signing_key, net_id, 0, 0, q).unwrap();
            let payload = payload_from_seal(&rec.seal, &inst, false, None);
            let genesis = build_genesis_state_anchor_entry(&id, &params, 0, 0, &payload).unwrap();
            let view = make_n7_finalized_slot_view(&lock_sks, &roster, genesis, now);
            shared
                .lock()
                .unwrap()
                .slots_by_anchor_hex
                .insert(hex::encode(params.anchor_id()), vec![view]);
            let active = ActiveHmnnStateAnchor {
                params,
                seal_epoch: 0,
                chain_gen: 0,
                last_confirmed_depth: Some(0),
                last_confirmed_seal_hash: None,
                last_commit_qc: None,
            };
            let sess = state.session_token_for_service(&s).unwrap();
            (id, rec, inst, sess, cell, active)
        };
        let mut res = HmnnStateAnchorSyncResult::default();
        handle_anchor_conflict_409(
            &state,
            None,
            &session,
            Some(pw),
            &cell,
            &active,
            &identity,
            &local_record,
            &local_instance_id,
            local_record.seal.payload.epoch,
            local_record.seal.payload.tx_nonce,
            now,
            Duration::from_millis(1_000),
            &mut res,
        )
        .await
        .unwrap();
        assert!(
            !res.locked_down,
            "Synchronized 409 refetch must not lock down"
        );
        assert!(state.lock_service().unwrap().is_wallet_unlocked());
        n1_srv.abort();
    }

    #[tokio::test]
    async fn hmnn_follow_rotation_hop_cap_persists_dirty_anchor_without_genesis_or_lockdown() {
        let dir = TempDirGuard(crate::test_support::temp_test_dir("hmnn_hop_cap"));
        let pw = "pw-hop-cap";
        let now = now_oct_2026();
        let net_id = [0xA7u8; 32];
        let root_sk = SigningKey::from_bytes(&[0xB7u8; 32]);
        let (lock_sks, roster) =
            make_n7_roster_and_keys(net_id, root_sk.verifying_key().to_bytes(), now);
        let shared = Arc::new(StdMutex::new(MockN7QuorumState::default()));
        let (n1_url, n1_srv) = spawn_mock_n7_node(
            "n1",
            Arc::clone(&shared),
            lock_sks.clone(),
            roster.clone(),
            root_sk.clone(),
            now,
        )
        .await;
        let mut svc = crate::test_support::setup_test_app(
            &dir.0,
            "Alice",
            crate::test_support::ALICE_PHRASE,
            pw,
        );
        svc.unlock_session(pw, 600).unwrap();
        let state = crate::test_support::create_test_state(svc);
        let q = select_grid_retain_until_quarter(now).unwrap();
        {
            let mut s = state.lock_service().unwrap();
            let dev = HmnnDeviceState {
                cells: vec![make_n7_cell_account(
                    roster.clone(),
                    root_sk.verifying_key().to_bytes(),
                    vec![n1_url.clone()],
                    n1_url,
                    now,
                )],
            };
            save_hmnn_state_with_service(&mut s, &dev, Some(pw)).unwrap();
            let (id, local_inst) = s
                .with_wallet_and_identity(|w, id| (id.clone(), w.local_instance_id.clone()))
                .unwrap();
            let seal = s.get_current_seal().unwrap().unwrap();
            let mut g = shared.lock().unwrap();
            for gen in 0..MAX_STATE_ANCHOR_FOLLOW_HOPS as u32 {
                let p = build_state_anchor_params(&id.signing_key, net_id, 0, gen, q).unwrap();
                let next_ptr = NextAnchorPointer {
                    next_network_id: net_id,
                    next_epoch: 0,
                    next_gen: gen + 1,
                    next_retain_until_quarter: q,
                };
                let payload = payload_from_seal(&seal, &local_inst, false, Some(next_ptr));
                let entry = build_genesis_state_anchor_entry(&id, &p, 0, gen, &payload).unwrap();
                let view = make_n7_finalized_slot_view(&lock_sks, &roster, entry, now);
                g.slots_by_anchor_hex
                    .insert(hex::encode(p.anchor_id()), vec![view]);
            }
            drop(g);
            let p0 = build_state_anchor_params(&id.signing_key, net_id, 0, 0, q).unwrap();
            save_store(
                &mut s,
                STORE_HMNN_STATE_ANCHOR,
                &WalletStateAnchorState {
                    active: Some(ActiveHmnnStateAnchor {
                        params: p0,
                        seal_epoch: 0,
                        chain_gen: 0,
                        last_confirmed_depth: None,
                        last_confirmed_seal_hash: None,
                        last_commit_qc: None,
                    }),
                    pending_next: None,
                },
                Some(pw),
            )
            .unwrap();
        }
        let res = sync_hmnn_wallet_state_anchor_with_options(
            &state,
            None,
            Some(pw.to_string()),
            now,
            Duration::from_millis(1_000),
            Duration::from_millis(500),
            Duration::from_millis(1_000),
        )
        .await
        .unwrap();
        assert!(!res.locked_down);
        assert!(!res.submitted_hop);
        assert!(
            res.errors
                .iter()
                .any(|e| e.contains("exceeded max follow hops")),
            "expected hop-cap error, got: {:?}",
            res.errors
        );
        assert!(
            shared.lock().unwrap().posted_items.is_empty(),
            "hop-cap exhaustion must never fall through to genesis submit"
        );
        let mut s = state.lock_service().unwrap();
        let stored: WalletStateAnchorState =
            load_store_or_default(&mut s, STORE_HMNN_STATE_ANCHOR, Some(pw)).unwrap();
        assert_eq!(
            stored.active.as_ref().unwrap().chain_gen,
            MAX_STATE_ANCHOR_FOLLOW_HOPS as u32
        );
        n1_srv.abort();
    }

    #[tokio::test]
    async fn hmnn_submit_state_lock_rejects_commit_qc_with_mismatched_epoch_id() {
        let now = now_oct_2026();
        let net_id = [0xA8u8; 32];
        let root_sk = SigningKey::from_bytes(&[0xB8u8; 32]);
        let (lock_sks, roster) =
            make_n7_roster_and_keys(net_id, root_sk.verifying_key().to_bytes(), now);
        let id_sk = SigningKey::from_bytes(&[0xC8u8; 32]);
        let q = select_grid_retain_until_quarter(now).unwrap();
        let params = build_state_anchor_params(&id_sk, net_id, 0, 0, q).unwrap();
        let entry = LockEntry {
            slot: [0x11; 32],
            parent_slot: [0u8; 32],
            output_branch: 0,
            depth: 0,
            child_lock: [0x33; 32],
            sender_pubkey: [0x44; 32],
            receiver_pubkey_hash: [0x55; 32],
            change_pubkey_hash: None,
            causal_sig: [0x66; 64],
            root_mig_sig: Some([0x77; 64]),
            encrypted_payload: [0x88; HOP_ENCRYPTED_PAYLOAD_LEN],
            pow_nonce: 0,
        };
        let mut wrong_epoch_roster = roster.clone();
        wrong_epoch_roster.epoch_id = roster.epoch_id + 1;
        let bad_qc = sign_n7_commit_qc(&lock_sks, &wrong_epoch_roster, &entry, now);
        let resp_bytes = LockBatchResponse {
            version: 1,
            epoch_id: roster.epoch_id,
            results: vec![BatchLockOutcome::CommitQc(bad_qc)],
        }
        .to_bytes()
        .unwrap();
        let (url, srv) = spawn_one_shot_http_server(move |path, _| {
            assert_eq!(path, ROUTE_LOCK_QUORUM);
            (200, "application/octet-stream", resp_bytes.clone())
        })
        .await;
        let req = LockBatchRequest {
            version: 1,
            items: vec![LockBatchItem {
                anchor_params: params,
                lock_entry: entry,
                initial_allowance: WALLET_STATE_INITIAL_ALLOWANCE,
                qc_hint: None,
            }],
            stamp_attachment: None,
        };
        let out = submit_hmnn_state_lock(&[url], &req, &roster, Duration::from_millis(1_000)).await;
        match out {
            StateAnchorSubmitOutcome::Unavailable(msg) => {
                assert!(
                    msg.contains("invalid CommitQc signature"),
                    "expected CommitQc epoch mismatch rejection, got: {msg}"
                );
            }
            other => panic!("expected Unavailable on mismatched epoch_id CommitQc, got {other:?}"),
        }
        srv.abort();
    }

    #[tokio::test]
    async fn hmnn_refresh_cell_rejects_cross_profile_session_switch() {
        let dir_a = TempDirGuard(crate::test_support::temp_test_dir("hmnn_sess_a"));
        let dir_b = TempDirGuard(crate::test_support::temp_test_dir("hmnn_sess_b"));
        let pw = "pw-sess-switch";
        let now = now_oct_2026();
        let net_id = [0xA9u8; 32];
        let root_sk = SigningKey::from_bytes(&[0xB9u8; 32]);
        let (_lsks, roster) =
            make_n7_roster_and_keys(net_id, root_sk.verifying_key().to_bytes(), now);
        let mut svc_a = crate::test_support::setup_test_app(
            &dir_a.0,
            "Alice",
            crate::test_support::ALICE_PHRASE,
            pw,
        );
        svc_a.unlock_session(pw, 600).unwrap();
        let state = Arc::new(crate::test_support::create_test_state(svc_a));
        let state_srv = Arc::clone(&state);
        let mut svc_b = crate::test_support::setup_test_app(
            &dir_b.0,
            "Bob",
            crate::test_support::BOB_PHRASE,
            pw,
        );
        svc_b.unlock_session(pw, 600).unwrap();
        let switched_svc = Arc::new(StdMutex::new(Some(svc_b)));
        let switched_srv = Arc::clone(&switched_svc);
        let (q_url, q_srv) = spawn_one_shot_http_server(move |path, _| {
            assert_eq!(path, "/v1/stamp/quota");
            let new_svc = switched_srv
                .lock()
                .unwrap()
                .take()
                .expect("profile switch mock must execute once");
            let mut guard = state_srv.lock_service().unwrap();
            *guard = new_svc;
            state_srv.session_generation.fetch_add(1, Ordering::SeqCst);
            let resp = StampQuotaResponse {
                total_available_units: 999,
                escrowed_units: 0,
                overdraft_debt_units: 0,
                cert_valid_until_month: epoch_month_of_utc_secs(now).unwrap() + 2,
                next_cert_valid_until_month: None,
                topup_url: None,
                origin_roam_cert_hex: None,
                roaming_passes: vec![],
            };
            (200, "application/json", serde_json::to_vec(&resp).unwrap())
        })
        .await;
        {
            let mut s = state.lock_service().unwrap();
            let mut cell = make_n7_cell_account(
                roster,
                root_sk.verifying_key().to_bytes(),
                vec![q_url.clone()],
                q_url,
                now,
            );
            cell.auth_token = "tok-a".to_string();
            save_hmnn_state_with_service(&mut s, &HmnnDeviceState { cells: vec![cell] }, Some(pw))
                .unwrap();
        }
        let err = refresh_hmnn_cell_at(hex::encode(net_id), Some(pw.to_string()), &state, now)
            .await
            .expect_err("cross-profile session switch must fail");
        assert!(
            err.message.contains("session changed"),
            "unexpected session mismatch error: {}",
            err.message
        );
        let mut s = state.lock_service().unwrap();
        let bob_state = load_hmnn_state_with_service(&mut s, Some(pw)).unwrap();
        assert!(
            bob_state.cells.is_empty(),
            "Profile A quota refresh must never write into Profile B"
        );
        q_srv.abort();
    }

    #[tokio::test]
    async fn hmnn_genesis_conflict_409_persists_roaming_debit_when_not_locked_down() {
        let dir = TempDirGuard(crate::test_support::temp_test_dir("hmnn_409_debit_save"));
        let pw = "pw-409-debit";
        let now = now_oct_2026();
        let (net_id, _month, _base_pub, mut cell, _calls, srv2) =
            build_roaming_failover_fixture(now, true).await;
        let root_sk = SigningKey::from_bytes(&[20; 32]);
        let (lock_sks, roster) =
            make_n7_roster_and_keys(net_id, root_sk.verifying_key().to_bytes(), now);
        let shared = Arc::new(StdMutex::new(MockN7QuorumState::default()));
        let (n1_url, n1_srv) = spawn_mock_n7_node(
            "n1",
            Arc::clone(&shared),
            lock_sks.clone(),
            roster.clone(),
            root_sk,
            now,
        )
        .await;
        cell.notary_urls = vec![n1_url];
        cell.active_roster = Some(roster.clone());
        let mut svc = crate::test_support::setup_test_app(
            &dir.0,
            "Alice",
            crate::test_support::ALICE_PHRASE,
            pw,
        );
        svc.unlock_session(pw, 600).unwrap();
        let state = crate::test_support::create_test_state(svc);
        let q = select_grid_retain_until_quarter(now).unwrap();
        {
            let mut s = state.lock_service().unwrap();
            save_hmnn_state_with_service(&mut s, &HmnnDeviceState { cells: vec![cell] }, Some(pw))
                .unwrap();
            let (id, inst) = s
                .with_wallet_and_identity(|w, id| (id.clone(), w.local_instance_id.clone()))
                .unwrap();
            let seal = s.get_current_seal().unwrap().unwrap();
            let rec = LocalSealRecord {
                seal,
                sync_status: SyncStatus::Synced,
                lock_reason: None,
                recent_seals: Vec::new(),
                pinned_backup_hashes: Vec::new(),
                pending_clock_advance: None,
            };
            let params = build_state_anchor_params(&id.signing_key, net_id, 0, 0, q).unwrap();
            let payload = payload_from_seal(&rec.seal, &inst, false, None);
            let genesis = build_genesis_state_anchor_entry(&id, &params, 0, 0, &payload).unwrap();
            let view = make_n7_finalized_slot_view(&lock_sks, &roster, genesis, now);
            let mut g = shared.lock().unwrap();
            g.force_lock_http_status = Some(409);
            g.on_lock_409_insert = Some((hex::encode(params.anchor_id()), vec![view]));
        }
        let res = sync_hmnn_wallet_state_anchor_with_options(
            &state,
            None,
            Some(pw.to_string()),
            now,
            Duration::from_millis(1_000),
            Duration::from_millis(500),
            Duration::from_millis(2_000),
        )
        .await
        .unwrap();
        assert_eq!(shared.lock().unwrap().post_409_hits, 1);
        assert!(res.checked);
        assert!(!res.locked_down);
        let mut s = state.lock_service().unwrap();
        let after = load_hmnn_state_with_service(&mut s, Some(pw)).unwrap();
        assert_eq!(
            after.cells[0].roaming_passes[0].last_debit_seq, 2,
            "roaming debit seq must persist even when genesis POST returns 409 Synchronized"
        );
        n1_srv.abort();
        srv2.abort();
    }

    async fn run_hmnn_409_conflict_case(
        tag: &str,
        remote_instance_id: &str,
        epoch_delta: u32,
        nonce_delta: u64,
        is_seed_recovery: bool,
        tamper_seal_hash: Option<[u8; 32]>,
    ) -> (
        TempDirGuard,
        String,
        String,
        AppState,
        HmnnStateAnchorSyncResult,
    ) {
        let dir = TempDirGuard(crate::test_support::temp_test_dir(tag));
        let pw = "pw-n7-409-case".to_string();
        let now = now_oct_2026();
        let net_id = [0xA8u8; 32];
        let root_sk = SigningKey::from_bytes(&[0xB8u8; 32]);
        let (lock_sks, roster) =
            make_n7_roster_and_keys(net_id, root_sk.verifying_key().to_bytes(), now);
        let shared = Arc::new(StdMutex::new(MockN7QuorumState::default()));
        let (n1_url, n1_srv) = spawn_mock_n7_node(
            "n1",
            Arc::clone(&shared),
            lock_sks.clone(),
            roster.clone(),
            root_sk.clone(),
            now,
        )
        .await;
        let mut svc = crate::test_support::setup_test_app(
            &dir.0,
            "Alice",
            crate::test_support::ALICE_PHRASE,
            &pw,
        );
        svc.unlock_session(&pw, 600).unwrap();
        let folder_name = svc.active_profile_folder_name().unwrap();
        let state = crate::test_support::create_test_state(svc);
        let q = select_grid_retain_until_quarter(now).unwrap();
        let (identity, local_record, local_instance_id, session, cell, active) = {
            let s = state.lock_service().unwrap();
            let cell = make_n7_cell_account(
                roster.clone(),
                root_sk.verifying_key().to_bytes(),
                vec![n1_url.clone()],
                n1_url,
                now,
            );
            let (id, inst) = s
                .with_wallet_and_identity(|w, id| (id.clone(), w.local_instance_id.clone()))
                .unwrap();
            let seal = s.get_current_seal().unwrap().unwrap();
            let rec = LocalSealRecord {
                seal,
                sync_status: SyncStatus::Synced,
                lock_reason: None,
                recent_seals: Vec::new(),
                pinned_backup_hashes: Vec::new(),
                pending_clock_advance: None,
            };
            let params = build_state_anchor_params(&id.signing_key, net_id, 0, 0, q).unwrap();
            let mut payload =
                payload_from_seal(&rec.seal, remote_instance_id, is_seed_recovery, None);
            payload.seal_epoch = payload.seal_epoch.saturating_add(epoch_delta);
            payload.tx_nonce = payload.tx_nonce.saturating_add(nonce_delta);
            if let Some(h) = tamper_seal_hash {
                payload.seal_hash = h;
            }
            let genesis = build_genesis_state_anchor_entry(&id, &params, 0, 0, &payload).unwrap();
            let view = make_n7_finalized_slot_view(&lock_sks, &roster, genesis, now);
            shared
                .lock()
                .unwrap()
                .slots_by_anchor_hex
                .insert(hex::encode(params.anchor_id()), vec![view]);
            let active = ActiveHmnnStateAnchor {
                params,
                seal_epoch: 0,
                chain_gen: 0,
                last_confirmed_depth: Some(0),
                last_confirmed_seal_hash: None,
                last_commit_qc: None,
            };
            let sess = state.session_token_for_service(&s).unwrap();
            (id, rec, inst, sess, cell, active)
        };
        let actual_remote_id = if remote_instance_id.is_empty() {
            local_instance_id.clone()
        } else {
            remote_instance_id.to_string()
        };
        if actual_remote_id != remote_instance_id {
            let params = active.params.clone();
            let mut payload = payload_from_seal(
                &local_record.seal,
                &actual_remote_id,
                is_seed_recovery,
                None,
            );
            payload.seal_epoch = payload.seal_epoch.saturating_add(epoch_delta);
            payload.tx_nonce = payload.tx_nonce.saturating_add(nonce_delta);
            if let Some(h) = tamper_seal_hash {
                payload.seal_hash = h;
            }
            let genesis =
                build_genesis_state_anchor_entry(&identity, &params, 0, 0, &payload).unwrap();
            let view = make_n7_finalized_slot_view(&lock_sks, &roster, genesis, now);
            shared
                .lock()
                .unwrap()
                .slots_by_anchor_hex
                .insert(hex::encode(params.anchor_id()), vec![view]);
        }
        let mut res = HmnnStateAnchorSyncResult::default();
        handle_anchor_conflict_409(
            &state,
            None,
            &session,
            Some(&pw),
            &cell,
            &active,
            &identity,
            &local_record,
            &local_instance_id,
            local_record.seal.payload.epoch,
            local_record.seal.payload.tx_nonce,
            now,
            Duration::from_millis(1_000),
            &mut res,
        )
        .await
        .unwrap();
        n1_srv.abort();
        (dir, pw, folder_name, state, res)
    }

    #[tokio::test]
    async fn hmnn_409_conflict_stale_local_backup_records_alert_without_lockdown() {
        let (_dir, pw, _folder, state, res) =
            run_hmnn_409_conflict_case("hmnn_409_stale", "", 0, 5, false, None).await;
        assert!(res.stale_backup_detected);
        assert!(!res.locked_down);
        assert!(state.lock_service().unwrap().is_wallet_unlocked());
        let lc = state
            .get_or_load_internal_lifecycle_locked(Some(&pw))
            .unwrap();
        assert!(lc.pending_restore_l2_reconciliation);
        assert_eq!(
            lc.wallet_sync_alert.as_ref().map(|a| a.kind.as_str()),
            Some("stale_local_backup")
        );
    }

    #[tokio::test]
    async fn hmnn_409_conflict_superseded_by_handover_locks_down_directly() {
        let (dir, pw, folder, state, res) = run_hmnn_409_conflict_case(
            "hmnn_409_handover_direct",
            "foreign-handover-dev",
            1,
            0,
            true,
            None,
        )
        .await;
        assert!(res.locked_down);
        assert!(!state.lock_service().unwrap().is_wallet_unlocked());
        let mut check = human_money_core::app_service::AppService::new(&dir.0).unwrap();
        let err = check
            .login(&folder, &pw, false, "dev".to_string())
            .expect_err("handover lockdown must block relogin");
        assert!(
            matches!(
                err,
                human_money_core::app_service::AppFacadeError::WalletSupersededByHandover {
                    target_epoch: 1,
                    is_seed_recovery: true,
                }
            ),
            "expected WalletSupersededByHandover(epoch=1, seed_recovery=true), got {err:?}"
        );
    }

    #[tokio::test]
    async fn hmnn_409_conflict_fork_detected_locks_down_as_fork_not_clone() {
        let (dir, pw, folder, state, res) =
            run_hmnn_409_conflict_case("hmnn_409_fork", "", 0, 0, false, Some([0x99u8; 32])).await;
        assert!(res.locked_down);
        assert!(!state.lock_service().unwrap().is_wallet_unlocked());
        let mut check = human_money_core::app_service::AppService::new(&dir.0).unwrap();
        let err = check
            .login(&folder, &pw, false, "dev".to_string())
            .expect_err("fork lockdown must block relogin");
        assert!(
            matches!(
                err,
                human_money_core::app_service::AppFacadeError::WalletLockedDueToFork
            ),
            "expected WalletLockedDueToFork, got {err:?}"
        );
    }
}
