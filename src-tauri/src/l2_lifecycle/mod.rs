//! Static Sync-Lock lifecycle helpers (`APP-071` simplified — Static Pubkey-Pinned Committees):
//! - Permanent `ServerOffenderList` persistence and equivocation recording (`WOT-013`).
//! - Pubkey-pinned domain relocation (`HUMOCO-LOCK-DELEGATE-V1` + `SyncRevocationNotice.replacement`).
//! - Series anchor usage tracking (`series_anchor_entries_used`, `full_series_anchors`).

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::models::FrontendError;

mod offenders;
mod relocation;

#[cfg(test)]
mod tests;

#[cfg(test)]
pub(crate) use offenders::apply_equivocation_proof_to_list;
pub(crate) use offenders::{
    attach_server_equivocations_to_pkg, collect_and_record_equivocations, manifest_admin_by_lock,
    merge_pkg_hmnn_equivocations_for_service, merge_pkg_server_equivocations_for_service,
    strip_revoked_for_manifest,
};
pub use offenders::{
    collect_all_equivocation_proofs, is_server_key_revoked, load_server_offender_list,
    record_equivocation_and_refresh_cache, record_equivocation_proof,
    record_hmnn_equivocation_proof_impl, save_server_offender_list,
};
pub(crate) use relocation::{
    apply_probe_to_manifest_locator, refresh_manifest_locators_from_known_sources,
    try_follow_relocation_notice,
};

pub(crate) fn lifecycle_err(msg: impl Into<String>) -> FrontendError {
    FrontendError::from(msg.into())
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredL2LifecycleState {
    #[serde(default)]
    pub series_anchor_entries_used: BTreeMap<String, u32>,
    #[serde(default)]
    pub full_series_anchors: BTreeSet<String>,
}

/// Increments recorded entry usage for an unvouched series anchor bucket.
pub fn record_series_anchor_usage(
    service: &mut human_money_core::app_service::AppService,
    anchor_hex: &str,
    delta: u32,
    password: Option<&str>,
) {
    if delta == 0 {
        return;
    }
    if let Ok(mut lc) = load_lifecycle_state(service, password) {
        let entry = lc
            .series_anchor_entries_used
            .entry(anchor_hex.to_string())
            .or_insert(0);
        *entry = entry.saturating_add(delta);
        let _ = save_lifecycle_state(service, &lc, password);
    }
}

/// Marks a series anchor as having hit HTTP `507 bucket_entry_limit_reached` so future issuances roll over cleanly.
pub fn mark_series_anchor_full(
    service: &mut human_money_core::app_service::AppService,
    anchor_hex: &str,
    password: Option<&str>,
) {
    if let Ok(mut lc) = load_lifecycle_state(service, password) {
        if lc.full_series_anchors.insert(anchor_hex.to_string()) {
            let _ = save_lifecycle_state(service, &lc, password);
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FrontendClaimBundleDto {
    pub bundle_data: Vec<u8>,
    pub bundle_id: String,
    pub guarantor_id: String,
    pub claimed_amount: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub post_deposit: Option<crate::models::FrontendPostDepositResult>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub post_deposit_error: Option<String>,
}

pub fn load_lifecycle_state(
    service: &mut human_money_core::app_service::AppService,
    password: Option<&str>,
) -> Result<StoredL2LifecycleState, FrontendError> {
    crate::state::load_store_or_default(service, crate::state::STORE_L2_LIFECYCLE, password)
        .map_err(FrontendError::from)
}

pub fn save_lifecycle_state(
    service: &mut human_money_core::app_service::AppService,
    lc_state: &StoredL2LifecycleState,
    password: Option<&str>,
) -> Result<(), FrontendError> {
    crate::state::save_store(
        service,
        crate::state::STORE_L2_LIFECYCLE,
        lc_state,
        password,
    )
    .map_err(FrontendError::from)
}
