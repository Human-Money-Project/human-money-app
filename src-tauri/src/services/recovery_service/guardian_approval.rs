use super::storage::*;
use super::*;

use humoco_market::{
    compute_recovery_sas, encode_qr_svg, parse_recovery_request_uri, seal_guardian_release_reply,
    GuardianReleasePayload,
};

use crate::models::{
    ApproveGuardianRecoveryResultDto, FrontendError, GuardianRecoveryRequestInspectionDto,
    GuardianWardDto,
};
use crate::state::AppState;

// ============================================================================
// Friend-Side Logic (Logged in)
// ============================================================================

pub fn inspect_guardian_recovery_request_impl(
    request_uri: String,
    password: Option<&str>,
    state: &AppState,
) -> Result<GuardianRecoveryRequestInspectionDto, FrontendError> {
    let link = parse_recovery_request_uri(&request_uri)
        .map_err(|e| map_recovery_market_error(e, "error.recovery.invalidRequestUri"))?;
    let now_secs = crate::sync_client::current_unix_timestamp();
    let is_stale_48h = link.is_stale_48h(now_secs);
    let sas_code = compute_recovery_sas(&link.pk_temp);

    let (vault, contacts) = {
        let (mut service, resolved_pw) =
            state.authorize_and_lock_secret(crate::state::RequiredAccess::Unlocked, password)?;
        let pw = resolved_pw.as_deref().map(String::as_str);
        let vault = load_guardian_vault_with_cache(state, &mut service, pw)?;
        let contacts = state
            .load_contacts(&mut service, pw)
            .or_else(|_| state.get_cached_contacts())
            .unwrap_or_default();
        (vault, contacts)
    };

    let wards: Vec<GuardianWardDto> = vault
        .wards
        .values()
        .map(|e| GuardianWardDto {
            owner_did: e.owner_did.clone(),
            owner_display_name: resolve_ward_display_name(
                &e.owner_did,
                &e.owner_display_name,
                &contacts,
            ),
            rotation_epoch: e.rotation_epoch,
            threshold_m: e.threshold_m,
            total_n: e.total_n,
            updated_at: e.updated_at,
        })
        .collect();

    Ok(GuardianRecoveryRequestInspectionDto {
        sas_code,
        requested_at: link.ts,
        is_stale_48h,
        name_hint: link.name_hint,
        wards,
    })
}

fn is_valid_recovery_extra_descriptor(d: &humoco_market::DropDescriptor) -> bool {
    const MAX_URL_BYTES: usize = 512;
    let url_ok = |u: &str| {
        !u.is_empty()
            && u.len() <= MAX_URL_BYTES
            && !u.chars().any(|c| c.is_control() || c.is_whitespace())
            && (u.starts_with("https://") || humoco_market::sd_card::is_loopback_http(u))
    };
    let dp = d.drop_pub.trim();
    let dp_ok = !dp.is_empty() && dp.len() <= 128 && !dp.chars().any(char::is_control);
    let slot_ok = d
        .slot_id
        .as_deref()
        .is_none_or(|s| !s.is_empty() && s.len() <= 128 && !s.chars().any(char::is_control));
    url_ok(&d.write_url) && url_ok(&d.read_url) && dp_ok && slot_ok
}

pub(super) fn collect_guardian_extra_sync_descriptors(
    entry: &humoco_market::GuardianVaultEntry,
    contacts: &[crate::models::FrontendContact],
    own_hosted_descriptor: Option<&humoco_market::DropDescriptor>,
) -> Vec<humoco_market::DropDescriptor> {
    let mut seen: std::collections::HashSet<String> = entry
        .backup_sync_descriptors
        .iter()
        .map(|d| crate::services::sync_endpoints::normalize_sync_url(&d.write_url))
        .filter(|u| !u.is_empty())
        .collect();
    let mut extras = Vec::new();
    let mut try_push = |candidate: humoco_market::DropDescriptor| {
        if extras.len() >= humoco_market::MAX_RECOVERY_SYNC_DESCRIPTORS {
            return;
        }
        if !is_valid_recovery_extra_descriptor(&candidate) {
            return;
        }
        let norm = crate::services::sync_endpoints::normalize_sync_url(&candidate.write_url);
        if norm.is_empty() || !seen.insert(norm) {
            return;
        }
        extras.push(candidate);
    };

    if let Some(admin_desc) = own_hosted_descriptor {
        try_push(admin_desc.clone());
    }

    for contact in contacts
        .iter()
        .filter(|c| is_same_account_id(&c.did, &entry.owner_did))
    {
        for sync in &contact.syncs {
            if crate::services::sync_endpoints::is_endpoint_revoked(&sync.status) {
                continue;
            }
            let clean_slot = sync
                .slot_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            try_push(humoco_market::DropDescriptor {
                write_url: sync.write_url.trim().to_string(),
                read_url: sync.read_url.trim().to_string(),
                drop_pub: sync.drop_pub.trim().to_string(),
                slot_id: clean_slot,
            });
        }
    }

    extras
}

pub fn approve_guardian_recovery_request_impl(
    request_uri: String,
    owner_did: String,
    password: Option<&str>,
    state: &AppState,
) -> Result<ApproveGuardianRecoveryResultDto, FrontendError> {
    let link = parse_recovery_request_uri(&request_uri)
        .map_err(|e| map_recovery_market_error(e, "error.recovery.invalidRequestUri"))?;
    let sas_code = compute_recovery_sas(&link.pk_temp);

    let (entry, extra_descriptors, resolved_owner_name) = {
        let mut service = state.authorize_and_lock(crate::state::RequiredAccess::Full, password)?;
        let vault = load_guardian_vault_with_cache(state, &mut service, password)?;
        let entry = vault
            .wards
            .values()
            .find(|e| is_same_account_id(&e.owner_did, &owner_did))
            .cloned()
            .ok_or_else(|| {
                FrontendError::from("Kein Schützling mit dieser ID im Tresor gefunden.".to_string())
            })?;
        let contacts = state
            .load_contacts(&mut service, password)
            .unwrap_or_default();
        let resolved_name =
            resolve_ward_display_name(&entry.owner_did, &entry.owner_display_name, &contacts);

        let own_hosted =
            crate::services::sync_engine::admin::load_stored_sync_admin_opt(&mut service, password)?
                .map(|admin| admin.descriptor);
        let extras =
            collect_guardian_extra_sync_descriptors(&entry, &contacts, own_hosted.as_ref());

        (entry, extras, resolved_name)
    };

    let now_secs = crate::sync_client::current_unix_timestamp();
    let payload = GuardianReleasePayload {
        entry,
        extra_sync_descriptors: extra_descriptors,
        released_at: now_secs,
    };

    let canonical_reply_uri =
        seal_guardian_release_reply(&link.pk_temp, &payload).map_err(FrontendError::from)?;
    let reply_uri = humoco_market::wrap_share_link(&canonical_reply_uri)
        .unwrap_or_else(|| canonical_reply_uri.clone());
    let qr_uri = humoco_market::select_qr_share_uri(
        &canonical_reply_uri,
        humoco_market::MAX_SCREEN_QR_BYTES,
    );
    let reply_qr_svg = encode_qr_svg(qr_uri.as_bytes()).ok();

    Ok(ApproveGuardianRecoveryResultDto {
        reply_uri,
        reply_qr_svg,
        sas_code,
        owner_display_name: resolved_owner_name,
    })
}
