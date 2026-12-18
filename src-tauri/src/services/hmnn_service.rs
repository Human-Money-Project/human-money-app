use std::time::Duration;

use chrono::{DateTime, Datelike, Utc};
use ed25519_dalek::SigningKey;
use human_money_core::humoco_proto::hmnn::http_wire::{
    HmnnErrorBody, OnboardingResponse, RoamingMintRequest, RoamingMintResponse,
    StampChallengeResponse, StampClaimRequest, StampClaimResponse, StampIssueResponse,
    StampQuotaRequest, StampQuotaResponse,
};
use human_money_core::humoco_proto::hmnn::{
    epoch_month_of_utc_secs, LockBatchRequest, LockBatchResponse, RoamingDebitReceipt,
    StampAttachment, StampAuth, StampPurpose, ROAMING_PURPOSE_BOTH, ROUTE_LOCK_QUORUM,
};
use human_money_core::services::hmnn_client::{
    build_stamp_challenge_request, finalize_blind_stamp_response, parse_cell_join_uri,
    prepare_blind_stamp_issue_request, verify_and_extract_roaming_passes,
    verify_onboarding_response, HmnnCellAccount, HmnnDeviceState, HmnnIssuerEndpoint,
    OrderedIssuerCandidate, PendingStampRetry, StoredRoamingPass,
};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use zeroize::Zeroize;

use crate::models::FrontendError;
use crate::state::{
    load_store_or_default, save_store, AppState, RequiredAccess, STORE_HMNN_CELL_STATE,
};

const ROUND1_CHALLENGE_TIMEOUT_MS: u64 = 500;
const ROUND2_ISSUE_TIMEOUT_MS: u64 = 4_500;
const LOCK_HEDGE_DELAY_MS: u64 = 400;
const LOCK_REQUEST_TIMEOUT_MS: u64 = 4_500;
const ONBOARDING_HTTP_TIMEOUT_MS: u64 = 4_500;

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
    rand::thread_rng().fill_bytes(&mut seed);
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
    // Enforce Full session before running onboarding mutations.
    {
        let _guard = state.authorize_and_lock(RequiredAccess::Full, password.as_deref())?;
    }

    let parsed = parse_cell_join_uri(&uri).map_err(FrontendError::from)?;
    let now_utc_secs = Utc::now().timestamp().max(0) as u64;
    let client = reqwest::Client::builder()
        .timeout(Duration::from_millis(ONBOARDING_HTTP_TIMEOUT_MS))
        .build()
        .map_err(|e| FrontendError::from(format!("HTTP client build failed: {e}")))?;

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
    let onboarding: OnboardingResponse = resp
        .json()
        .await
        .map_err(|e| FrontendError::from(format!("Invalid OnboardingResponse JSON: {e}")))?;
    let verified = verify_onboarding_response(&parsed.network_id, &onboarding, now_utc_secs)
        .map_err(FrontendError::from)?;

    let issuers: Vec<HmnnIssuerEndpoint> = verified
        .manifest
        .stamp_issuers
        .iter()
        .map(HmnnIssuerEndpoint::from)
        .collect();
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
            let err_txt = claim_resp.text().await.unwrap_or_default();
            return Err(FrontendError::from(format!(
                "Invite claim rejected (HTTP {status}): {err_txt}"
            )));
        }
        let claimed: StampClaimResponse = claim_resp
            .json()
            .await
            .map_err(|e| FrontendError::from(format!("Invalid StampClaimResponse JSON: {e}")))?;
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

    let account = HmnnCellAccount {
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
    let summary = summarize_cell(&account);

    let mut service = state.authorize_and_lock(RequiredAccess::Full, password.as_deref())?;
    let mut device_state = load_hmnn_state_with_service(&mut service, password.as_deref())?;
    device_state
        .cells
        .retain(|c| c.network_id != account.network_id);
    device_state.cells.push(account);
    save_hmnn_state_with_service(&mut service, &device_state, password.as_deref())?;
    Ok(summary)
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
    let (primary_url, auth_token, secondary_targets) = {
        let mut service =
            state.authorize_and_lock(RequiredAccess::Unlocked, password.as_deref())?;
        let device_state = load_hmnn_state_with_service(&mut service, password.as_deref())?;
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
        (primary_url, cell.auth_token.clone(), targets)
    };

    if auth_token.trim().is_empty() {
        let mut service =
            state.authorize_and_lock(RequiredAccess::Unlocked, password.as_deref())?;
        let device_state = load_hmnn_state_with_service(&mut service, password.as_deref())?;
        let cell = device_state
            .cells
            .iter()
            .find(|c| c.network_id == target_net)
            .ok_or_else(|| FrontendError::from("HMNN cell not found in wallet".to_string()))?;
        return Ok(summarize_cell(cell));
    }

    let (holder_pairs, holder_pubs) = generate_holder_pairs(secondary_targets.len());

    let client = reqwest::Client::builder()
        .timeout(Duration::from_millis(ONBOARDING_HTTP_TIMEOUT_MS))
        .build()
        .map_err(|e| FrontendError::from(format!("HTTP client build failed: {e}")))?;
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
    let quota: StampQuotaResponse = resp
        .json()
        .await
        .map_err(|e| FrontendError::from(format!("Invalid StampQuotaResponse JSON: {e}")))?;

    let mut service = state.authorize_and_lock(RequiredAccess::Unlocked, password.as_deref())?;
    let mut device_state = load_hmnn_state_with_service(&mut service, password.as_deref())?;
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
    save_hmnn_state_with_service(&mut service, &device_state, password.as_deref())?;
    Ok(summary)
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

    let r1_client = match reqwest::Client::builder().timeout(r1_timeout).build() {
        Ok(c) => c,
        Err(e) => {
            return HmnnStampFailoverOutcome::OfflineYellow {
                reason: format!("HTTP client error: {e}"),
            };
        }
    };
    let r2_client = match reqwest::Client::builder().timeout(r2_timeout).build() {
        Ok(c) => c,
        Err(e) => {
            return HmnnStampFailoverOutcome::OfflineYellow {
                reason: format!("HTTP client error: {e}"),
            };
        }
    };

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
        let chal: StampChallengeResponse = match chal_res.json().await {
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

        cell.pending_retry = Some(PendingStampRetry {
            issuer_url: base_url.clone(),
            session_id_hex: hex::encode(unblind.session_id),
            pass_id_hex: pass_idx_opt.map(|idx| hex::encode(cell.roaming_passes[idx].pass.pass_id)),
            debit_seq: pass_idx_opt.map(|_| roam_next_seq),
            cumulative_spent: pass_idx_opt.map(|_| roam_next_cum),
            weight_class,
            created_at_utc: now_utc_secs,
        });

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
                if let (Some(idx), Ok(err_body)) =
                    (pass_idx_opt, resp.json::<HmnnErrorBody>().await)
                {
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
                                cell.pending_retry = Some(PendingStampRetry {
                                    issuer_url: base_url.clone(),
                                    session_id_hex: hex::encode(unblind.session_id),
                                    pass_id_hex: Some(hex::encode(pass_id)),
                                    debit_seq: Some(roam_next_seq),
                                    cumulative_spent: Some(roam_next_cum),
                                    weight_class,
                                    created_at_utc: now_utc_secs,
                                });
                                last_reason = format!(
                                    "roaming pass resynced to seq={}, cumulative={}",
                                    sp.last_debit_seq, sp.last_cumulative_spent
                                );
                                continue;
                            }
                            Err(e) => {
                                cell.pending_retry = None;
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
        let issue_parsed: StampIssueResponse = match issue_res.json().await {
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
    let client = match reqwest::Client::builder().timeout(request_timeout).build() {
        Ok(c) => c,
        Err(e) => {
            return HmnnLockHedgeOutcome::OfflineYellow {
                reason: format!("HTTP client error: {e}"),
            };
        }
    };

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
                let outcome = match c
                    .post(&post_url)
                    .header("content-type", "application/octet-stream")
                    .body(body)
                    .send()
                    .await
                {
                    Ok(r) if r.status().is_success() => match r.bytes().await {
                        Ok(bytes) => LockBatchResponse::from_bytes(&bytes)
                            .map_err(|e| format!("invalid LockBatchResponse: {e}")),
                        Err(e) => Err(format!("response read error: {e}")),
                    },
                    Ok(r) => Err(format!("HTTP {}", r.status())),
                    Err(e) => Err(format!("network error: {e}")),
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
        assert!(matches!(
            out,
            HmnnStampFailoverOutcome::OfflineYellow { .. }
        ));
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
            &[url.clone()],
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
}
