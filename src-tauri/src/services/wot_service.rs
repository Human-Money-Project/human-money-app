use crate::models::{
    FrontendError, FrontendUserProfile, FrontendVoucherTrustDto, FrontendWotImportResultDto,
    FrontendWotProviderDto, FrontendWotSummaryDto,
};
use crate::state::AppState;
use chrono::Utc;
use human_money_core::models::secure_container::{ContainerConfig, PrivacyMode};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct WotFileEnvelope {
    pub format_version: u8,
    pub sender_did: String,
    pub sender_profile: Option<FrontendUserProfile>,
    pub sync_package: humoco_wot::WotSyncPackage,
}

fn looks_like_provider_filter(bytes: &[u8]) -> Option<&str> {
    if bytes.len() > humoco_wot::MAX_PROVIDER_FILTER_RAW_LEN {
        return None;
    }
    let s = std::str::from_utf8(bytes).ok()?.trim();
    let val: serde_json::Value = serde_json::from_str(s).ok()?;
    if val.get("typ").and_then(|v| v.as_str()) == Some(humoco_wot::PROVIDER_FILTER_TYP) {
        Some(s)
    } else {
        None
    }
}

fn summary_from_register(reg: &humoco_wot::TrustRegister) -> FrontendWotSummaryDto {
    let rated_contacts_count = reg.own_contacts.values().filter(|e| e.level >= 1).count();
    let verified_humans_count = reg.own_contacts.values().filter(|e| e.level == 0).count();
    let close_confidants_count = reg.own_contacts.values().filter(|e| e.level == 3).count();
    let friends_count = reg.own_contacts.values().filter(|e| e.level == 2).count();
    let acquaintances_count = reg.own_contacts.values().filter(|e| e.level == 1).count();
    let imported_peer_lists_count = reg.raw_list_store.len();
    let own_list_version = reg.own_signed_list.as_ref().map(|l| l.v);
    let own_list_max_hops = reg.policy.own_list_max_hops;
    let provider_filters_count = reg.provider_filters.len();

    let max_depth = reg.policy.max_eval_depth.max(1);
    let graph = reg.get_or_build_graph_cache();
    let distances = graph.shortest_distances_from_self();
    let friends_of_friends_count = distances
        .values()
        .filter(|&&dist| dist == 2 && dist <= max_depth)
        .count();
    let further_reachable_count = distances
        .values()
        .filter(|&&dist| dist >= 3 && dist <= max_depth)
        .count();
    let extended_reachable_count = friends_of_friends_count + further_reachable_count;
    let reachable_network_count = distances
        .values()
        .filter(|&&dist| dist >= 1 && dist <= max_depth)
        .count();

    FrontendWotSummaryDto {
        rated_contacts_count,
        verified_humans_count,
        close_confidants_count,
        friends_count,
        acquaintances_count,
        extended_reachable_count,
        friends_of_friends_count,
        further_reachable_count,
        reachable_network_count,
        imported_peer_lists_count,
        own_list_version,
        own_list_max_hops,
        provider_filters_count,
    }
}

fn providers_from_register(
    reg: &humoco_wot::TrustRegister,
    now_secs: u64,
) -> Vec<FrontendWotProviderDto> {
    let mut list: Vec<FrontendWotProviderDto> = reg
        .provider_filters
        .values()
        .map(|p| provider_filter_to_dto(p, reg, now_secs, reg.policy.freshness_grace_secs))
        .collect();

    list.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.issuer_did.cmp(&b.issuer_did))
    });
    list
}

fn is_known_contact_for_register(
    state: &AppState,
    service: &mut human_money_core::app_service::AppService,
    password: Option<&str>,
    target_raw: &str,
    canonical_target: Option<&str>,
) -> bool {
    let book_opt = state.cache_contacts().or_else(|| {
        crate::state::load_store_or_default(service, crate::state::STORE_ADDRESS_BOOK, password)
            .ok()
    });
    book_opt
        .as_ref()
        .map(|book| {
            book.contacts.keys().any(|k| {
                k == target_raw
                    || (canonical_target.is_some()
                        && crate::state::canonicalize_did(k).ok().as_deref() == canonical_target)
            })
        })
        .unwrap_or(false)
}

fn provider_filter_to_dto(
    prov: &humoco_wot::StoredProviderFilter,
    reg: &humoco_wot::TrustRegister,
    now_secs: u64,
    grace_secs: u64,
) -> FrontendWotProviderDto {
    let is_stale = now_secs.saturating_sub(prov.payload.iat) > grace_secs;
    let direct_trust = reg
        .own_contacts
        .get(&prov.payload.iss)
        .map(|e| e.level)
        .unwrap_or(0);
    let trust_level = prov.local_trust_level.max(direct_trust);

    FrontendWotProviderDto {
        issuer_did: prov.payload.iss.clone(),
        name: prov.payload.name.clone(),
        version: prov.payload.v,
        issued_at: prov.payload.iat,
        source_url: prov.payload.source_url.clone(),
        description: prov.payload.description.clone(),
        info_url: prov.payload.info_url.clone(),
        member_count: prov.payload.member_count,
        trust_level,
        imported_at: prov.imported_at,
        is_stale,
    }
}

fn import_provider_filter_to_dto(
    state: &AppState,
    service: &mut human_money_core::app_service::AppService,
    raw_json: &str,
    password: Option<&str>,
) -> Result<FrontendWotImportResultDto, FrontendError> {
    let now_secs = Utc::now().timestamp().max(0) as u64;
    let mut reg = state
        .get_or_load_wot_register(service, password)
        .map_err(FrontendError::from)?;

    let iss = reg
        .import_provider_filter(raw_json, now_secs)
        .map_err(|e| {
            log::warn!("WoT provider filter import rejected: {}", e);
            FrontendError::from(e.to_string())
        })?;

    state
        .save_wot_register(service, &reg, password)
        .map_err(FrontendError::from)?;

    let stored = reg.provider_filters.get(&iss).ok_or_else(|| {
        FrontendError::from("Imported provider filter not found in register".to_string())
    })?;
    log::info!(
        "Imported WoT provider filter (members={})",
        stored.payload.member_count
    );

    let is_known_contact =
        is_known_contact_for_register(state, service, password, &iss, Some(&iss));

    let existing_trust_level = Some(stored.local_trust_level);

    Ok(FrontendWotImportResultDto {
        sender_did: iss,
        sender_profile: None,
        imported: 1,
        updated: 0,
        merged: 0,
        skipped_unchanged: 0,
        rejected_spam: 0,
        is_known_contact,
        existing_trust_level,
        is_provider_filter: true,
        provider_name: Some(stored.payload.name.clone()),
        provider_member_count: Some(stored.payload.member_count),
        provider_description: stored.payload.description.clone(),
        provider_info_url: stored.payload.info_url.clone(),
    })
}

pub fn get_wot_summary_impl(state: &AppState) -> Result<FrontendWotSummaryDto, FrontendError> {
    let mut service = state.authorize_and_lock(crate::state::RequiredAccess::Unlocked, None)?;
    let reg = state
        .get_or_load_wot_register(&mut service, None)
        .map_err(FrontendError::from)?;
    Ok(summary_from_register(&reg))
}

pub(crate) fn apply_desired_hops_to_cached_contacts(
    state: &AppState,
    reg: &humoco_wot::TrustRegister,
) {
    state.with_cached_contacts_mut(|opt| {
        if let Some(book) = opt {
            for c in book.contacts.values_mut() {
                if let Ok(can) = crate::state::canonicalize_did(&c.did) {
                    if let Some(entry) = reg.own_contacts.get(&can) {
                        c.desired_hops = Some(entry.desired_hops);
                    }
                }
            }
        }
    });
}

pub(crate) fn prepare_wot_max_hops(
    state: &AppState,
    service: &mut human_money_core::app_service::AppService,
    max_hops: u8,
    pw: Option<&str>,
) -> Result<humoco_wot::TrustRegister, FrontendError> {
    if !(1..=3).contains(&max_hops) {
        return Err(FrontendError::from(
            "maxHops must be between 1 and 3".to_string(),
        ));
    }

    let mut reg = state
        .get_or_load_wot_register(service, pw)
        .map_err(FrontendError::from)?;

    let now_secs = Utc::now().timestamp().max(0) as u64;
    reg.set_own_list_max_hops(max_hops, now_secs)
        .map_err(|e| FrontendError::from(e.to_string()))?;
    reg.clear_drop_sent_log(None);

    state
        .ensure_wot_list_signed(service, &mut reg)
        .map_err(FrontendError::from)?;
    Ok(reg)
}

pub(crate) fn set_wot_max_hops_with_service(
    state: &AppState,
    service: &mut human_money_core::app_service::AppService,
    max_hops: u8,
    pw: Option<&str>,
) -> Result<humoco_wot::TrustRegister, FrontendError> {
    let reg = prepare_wot_max_hops(state, service, max_hops, pw)?;
    state
        .save_wot_register(service, &reg, pw)
        .map_err(FrontendError::from)?;
    if let Some(iat) = reg.own_signed_list.as_ref().map(|l| l.iat) {
        let mut sync_state: crate::state::StoredSyncState =
            crate::state::load_store_or_default(service, crate::state::STORE_MARKET_SYNC, pw)
                .map_err(FrontendError::from)?;
        sync_state.wot_max_hops_updated_at =
            Some(sync_state.wot_max_hops_updated_at.unwrap_or(0).max(iat));
        crate::state::save_store(service, crate::state::STORE_MARKET_SYNC, &sync_state, pw)
            .map_err(FrontendError::from)?;
    }
    apply_desired_hops_to_cached_contacts(state, &reg);
    Ok(reg)
}

pub fn set_wot_max_hops_impl(
    max_hops: u8,
    password: Option<String>,
    state: &AppState,
) -> Result<FrontendWotSummaryDto, FrontendError> {
    if !(1..=3).contains(&max_hops) {
        return Err(FrontendError::from(
            "maxHops must be between 1 and 3".to_string(),
        ));
    }

    let summary = {
        let (mut service, resolved_pw) = state.authorize_and_lock_secret(
            crate::state::RequiredAccess::DailyPay,
            password.as_deref(),
        )?;
        let pw = resolved_pw.as_deref().map(String::as_str);
        let reg = set_wot_max_hops_with_service(state, &mut service, max_hops, pw)?;
        summary_from_register(&reg)
    };
    crate::services::market_service::wake_market_and_backup(state, true);
    Ok(summary)
}

pub fn export_wot_package_impl(
    recipient_did: Option<String>,
    container_password: Option<String>,
    share_with_all_contacts: Option<bool>,
    password: Option<String>,
    state: &AppState,
) -> Result<Vec<u8>, FrontendError> {
    let (mut service, resolved_pw) = state
        .authorize_and_lock_secret(crate::state::RequiredAccess::DailyPay, password.as_deref())?;
    let pw = resolved_pw.as_deref().map(String::as_str);
    let (sender_did, sender_profile) = service
        .with_wallet(|w| {
            (
                w.get_user_id().to_string(),
                Some(w.profile.to_public_profile().into()),
            )
        })
        .map_err(FrontendError::from)?;

    let mut reg = state
        .get_or_load_wot_register(&mut service, pw)
        .map_err(FrontendError::from)?;

    let signed_changed = state
        .ensure_wot_list_signed(&mut service, &mut reg)
        .map_err(FrontendError::from)?;
    if signed_changed {
        state
            .save_wot_register(&mut service, &reg, pw)
            .map_err(FrontendError::from)?;
    }

    let share_all = share_with_all_contacts.unwrap_or(false);

    let mut has_single_recipient = false;
    let (sync_package, receipt, config) = if share_all {
        let target_dids: Vec<String> = reg
            .own_contacts
            .iter()
            .filter(|(_, entry)| entry.level >= 1)
            .take(human_money_core::models::secure_container::MAX_RECIPIENTS)
            .map(|(did, _)| did.clone())
            .collect();

        if target_dids.is_empty() {
            return Err(FrontendError::from(
                "No rated contacts (level 1-3) available to encrypt for".to_string(),
            ));
        }

        let (pkg, rcpt) = reg
            .prepare_sync_package(
                None,
                Some(2_000_000),
                true,
                humoco_wot::SyncScope::WithThirdParty,
            )
            .map_err(|e| FrontendError::from(e.to_string()))?;

        (
            pkg,
            rcpt,
            ContainerConfig::TargetDids(target_dids, PrivacyMode::TrialDecryption),
        )
    } else {
        let rcpt_can = recipient_did
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| {
                crate::state::canonicalize_did(s).map_err(|e| FrontendError::from(e.to_string()))
            })
            .transpose()?;
        has_single_recipient = rcpt_can.is_some();

        let scope = if rcpt_can.is_some() {
            humoco_wot::SyncScope::WithThirdParty
        } else {
            humoco_wot::SyncScope::OwnListOnly
        };
        let (pkg, rcpt) = reg
            .prepare_sync_package(rcpt_can.as_deref(), Some(1_900_000), true, scope)
            .map_err(|e| FrontendError::from(e.to_string()))?;

        let conf = if let Some(rcpt) = rcpt_can.as_deref() {
            ContainerConfig::TargetDid(rcpt.to_string(), PrivacyMode::TrialDecryption)
        } else if let Some(pwd) = container_password.filter(|s| !s.is_empty()) {
            ContainerConfig::Password(pwd)
        } else {
            return Err(FrontendError::from(
                "Either recipientDid or containerPassword is required".to_string(),
            ));
        };

        (pkg, rcpt, conf)
    };

    let envelope = WotFileEnvelope {
        format_version: 1,
        sender_did,
        sender_profile,
        sync_package,
    };

    let envelope_bytes = serde_json::to_vec(&envelope)
        .map_err(|e| FrontendError::from(format!("Failed to serialize envelope: {}", e)))?;

    let container_bytes = service
        .seal_trust_container(&envelope_bytes, config, pw)
        .map_err(FrontendError::from)?;

    if !share_all && has_single_recipient {
        let now_secs = Utc::now().timestamp().max(0) as u64;
        reg.commit_sync_receipt(receipt, now_secs);
        let _ = state.save_wot_register(&mut service, &reg, pw);
    }

    Ok(container_bytes)
}

pub fn import_wot_package_impl(
    container_bytes: Vec<u8>,
    container_password: Option<String>,
    password: Option<String>,
    state: &AppState,
) -> Result<FrontendWotImportResultDto, FrontendError> {
    let (mut service, resolved_pw) = state
        .authorize_and_lock_secret(crate::state::RequiredAccess::DailyPay, password.as_deref())?;
    let pw = resolved_pw.as_deref().map(String::as_str);
    // Case 1: Unencrypted public provider filter JSON
    if let Some(raw_json) = looks_like_provider_filter(&container_bytes) {
        return import_provider_filter_to_dto(state, &mut service, raw_json, pw);
    }

    // Case 2: SecureContainer
    let plaintext = service
        .open_trust_container(&container_bytes, container_password.as_deref(), |bytes| {
            if let Some(raw_json) = looks_like_provider_filter(bytes) {
                let now_secs = Utc::now().timestamp().max(0) as u64;
                let parsed = humoco_wot::parse_and_verify_provider_filter(raw_json, now_secs)
                    .map_err(|e| match e {
                        humoco_wot::WotError::UnsupportedFutureFormat {
                            component,
                            found,
                            max_supported,
                        } => human_money_core::Error::UnsupportedFutureFormat {
                            component,
                            found,
                            max_supported,
                        },
                        other => human_money_core::Error::Validation(
                            human_money_core::error::ValidationError::InvalidTransaction(
                                other.to_string(),
                            ),
                        ),
                    })?;
                Ok(parsed.payload.iss)
            } else {
                let env: WotFileEnvelope = serde_json::from_slice(bytes)
                    .map_err(|e| human_money_core::Error::Json(e.to_string()))?;
                if env.format_version > 1 {
                    return Err(human_money_core::Error::UnsupportedFutureFormat {
                        component: "WotFileEnvelope".to_string(),
                        found: u32::from(env.format_version),
                        max_supported: 1,
                    });
                }
                if env.format_version != 1 {
                    return Err(human_money_core::Error::Validation(
                        human_money_core::error::ValidationError::InvalidTransaction(format!(
                            "Unsupported WoT file envelope version: {}",
                            env.format_version
                        )),
                    ));
                }
                crate::state::canonicalize_did(&env.sender_did).map_err(|e| {
                    human_money_core::Error::Validation(
                        human_money_core::error::ValidationError::InvalidTransaction(format!(
                            "Invalid senderDid in WoT envelope: {}",
                            e
                        )),
                    )
                })?;
                Ok(env.sender_did)
            }
        })
        .map_err(FrontendError::from)?;

    if let Some(raw_json) = looks_like_provider_filter(&plaintext) {
        return import_provider_filter_to_dto(state, &mut service, raw_json, pw);
    }

    let envelope: WotFileEnvelope = serde_json::from_slice(&plaintext)
        .map_err(|e| FrontendError::from(format!("Failed to parse envelope: {}", e)))?;
    if envelope.format_version > 1 {
        return Err(FrontendError::unsupported_future_format(
            "WotFileEnvelope",
            u32::from(envelope.format_version),
            1,
        ));
    }
    if envelope.format_version != 1 {
        return Err(FrontendError::from(format!(
            "Unsupported WoT file envelope version: {}",
            envelope.format_version
        )));
    }

    let mut reg = state
        .get_or_load_wot_register(&mut service, pw)
        .map_err(FrontendError::from)?;

    let can_sender = crate::state::canonicalize_did(&envelope.sender_did)
        .map_err(|e| FrontendError::from(e.to_string()))?;
    let now_secs = Utc::now().timestamp().max(0) as u64;
    let stats = state
        .ingest_wot_sync_package_in_memory(
            &mut service,
            &mut reg,
            &envelope.sync_package,
            Some(can_sender.as_str()),
            now_secs,
            pw,
        )
        .inspect_err(|e| {
            log::warn!("WoT sync package import failed: {}", e.message);
        })?;

    state
        .save_wot_register(&mut service, &reg, pw)
        .map_err(FrontendError::from)?;

    log::info!(
        "Imported WoT package (imported={}, updated={}, merged={}, skipped={}, rejected={})",
        stats.imported,
        stats.updated,
        stats.merged,
        stats.skipped_unchanged,
        stats.rejected_spam
    );

    let is_known_contact = is_known_contact_for_register(
        state,
        &mut service,
        pw,
        &envelope.sender_did,
        Some(&can_sender),
    );

    let existing_trust_level = reg.own_contacts.get(&can_sender).map(|e| e.level);

    Ok(FrontendWotImportResultDto {
        sender_did: envelope.sender_did,
        sender_profile: envelope.sender_profile,
        imported: stats.imported,
        updated: stats.updated,
        merged: stats.merged,
        skipped_unchanged: stats.skipped_unchanged,
        rejected_spam: stats.rejected_spam,
        is_known_contact,
        existing_trust_level,
        is_provider_filter: false,
        provider_name: None,
        provider_member_count: None,
        provider_description: None,
        provider_info_url: None,
    })
}

pub fn get_wot_providers_impl(
    state: &AppState,
) -> Result<Vec<FrontendWotProviderDto>, FrontendError> {
    let mut service = state.authorize_and_lock(crate::state::RequiredAccess::Unlocked, None)?;
    let reg = state
        .get_or_load_wot_register(&mut service, None)
        .map_err(FrontendError::from)?;
    let now_secs = Utc::now().timestamp().max(0) as u64;
    Ok(providers_from_register(&reg, now_secs))
}

pub fn set_wot_provider_trust_impl(
    issuer_did: String,
    level: u8,
    password: Option<String>,
    state: &AppState,
) -> Result<Vec<FrontendWotProviderDto>, FrontendError> {
    let can_issuer = crate::state::canonicalize_did(&issuer_did)
        .map_err(|e| FrontendError::from(e.to_string()))?;
    let (mut service, resolved_pw) = state
        .authorize_and_lock_secret(crate::state::RequiredAccess::DailyPay, password.as_deref())?;
    let pw = resolved_pw.as_deref().map(String::as_str);
    let mut reg = state
        .get_or_load_wot_register(&mut service, pw)
        .map_err(FrontendError::from)?;

    reg.set_provider_trust(&can_issuer, level)
        .map_err(|e| FrontendError::from(e.to_string()))?;

    state
        .save_wot_register(&mut service, &reg, pw)
        .map_err(FrontendError::from)?;

    let now_secs = Utc::now().timestamp().max(0) as u64;
    Ok(providers_from_register(&reg, now_secs))
}

pub fn remove_wot_provider_impl(
    issuer_did: String,
    password: Option<String>,
    state: &AppState,
) -> Result<Vec<FrontendWotProviderDto>, FrontendError> {
    let can_issuer = crate::state::canonicalize_did(&issuer_did)
        .map_err(|e| FrontendError::from(e.to_string()))?;
    let (mut service, resolved_pw) = state
        .authorize_and_lock_secret(crate::state::RequiredAccess::DailyPay, password.as_deref())?;
    let pw = resolved_pw.as_deref().map(String::as_str);
    let mut reg = state
        .get_or_load_wot_register(&mut service, pw)
        .map_err(FrontendError::from)?;

    let removed = reg
        .remove_provider_filter(&can_issuer)
        .map_err(|e| FrontendError::from(e.to_string()))?;
    if !removed {
        return Err(FrontendError::from(format!(
            "Provider filter {} not found",
            issuer_did
        )));
    }

    state
        .save_wot_register(&mut service, &reg, pw)
        .map_err(FrontendError::from)?;

    let now_secs = Utc::now().timestamp().max(0) as u64;
    Ok(providers_from_register(&reg, now_secs))
}

pub async fn refresh_wot_provider_url_impl(
    issuer_did: String,
    password: Option<String>,
    state: &AppState,
) -> Result<FrontendWotProviderDto, FrontendError> {
    let (session, resolved_pw) = state.authorize_and_begin_session_secret(
        crate::state::RequiredAccess::DailyPay,
        password.as_deref(),
    )?;
    let pw = resolved_pw.as_deref().map(String::as_str);
    let can_issuer = crate::state::canonicalize_did(&issuer_did)
        .map_err(|e| FrontendError::from(e.to_string()))?;

    let source_url = state.with_session_required(
        &session,
        "Wallet session changed before loading WoT provider filter",
        |service| {
            let reg = state
                .get_or_load_wot_register(service, pw)
                .map_err(FrontendError::from)?;
            let prov = reg.provider_filters.get(&can_issuer).ok_or_else(|| {
                FrontendError::from(format!("Provider filter {} not found", can_issuer))
            })?;
            let url = prov.payload.source_url.clone().ok_or_else(|| {
                FrontendError::from("Provider filter has no sourceUrl configured".to_string())
            })?;
            Ok(url)
        },
    )?;

    let client = crate::sync_client::create_sync_http_client();
    let raw_json = crate::sync_client::fetch_text_bounded(
        &client,
        &source_url,
        humoco_wot::MAX_PROVIDER_FILTER_RAW_LEN,
        "provider filter",
    )
    .await
    .map_err(|e| {
        if let crate::sync_client::SyncClientError::LocalValidation(msg) = e {
            FrontendError::from(format!(
                "Security violation: provider sourceUrl failed SSRF/HTTPS validation: {}",
                msg
            ))
        } else {
            FrontendError::from(e)
        }
    })?;

    let now_secs = Utc::now().timestamp().max(0) as u64;
    let parsed = humoco_wot::parse_and_verify_provider_filter(&raw_json, now_secs)
        .map_err(|e| FrontendError::from(format!("Invalid provider filter fetched: {}", e)))?;

    if parsed.payload.iss != can_issuer {
        return Err(FrontendError::from(format!(
            "Anti-hijack violation: fetched provider filter issuer ({}) does not match expected ({})",
            parsed.payload.iss, can_issuer
        )));
    }

    state.with_session_required(
        &session,
        "Wallet session changed before saving WoT provider filter",
        |service| {
            let mut reg = state
                .get_or_load_wot_register(service, pw)
                .map_err(FrontendError::from)?;

            if !reg.provider_filters.contains_key(&can_issuer) {
                return Err(FrontendError::from(format!(
                    "Provider filter {} was removed during refresh",
                    can_issuer
                )));
            }

            let iss = reg
                .import_provider_filter(&raw_json, now_secs)
                .map_err(|e| FrontendError::from(e.to_string()))?;

            state
                .save_wot_register(service, &reg, pw)
                .map_err(FrontendError::from)?;

            let prov = reg.provider_filters.get(&iss).ok_or_else(|| {
                FrontendError::from("Updated provider filter not found in register".to_string())
            })?;

            Ok(provider_filter_to_dto(
                prov,
                &reg,
                now_secs,
                reg.policy.freshness_grace_secs,
            ))
        },
    )
}

pub fn evaluate_voucher_trust_preview_impl(
    creator_id: String,
    guarantor_ids: Vec<String>,
    state: &AppState,
) -> Result<FrontendVoucherTrustDto, FrontendError> {
    let mut service = state.authorize_and_lock(crate::state::RequiredAccess::Unlocked, None)?;
    let _ = state.get_or_load_wot_register(&mut service, None);
    let trust = service
        .with_wallet(|w| state.evaluate_voucher_trust_preview(w, &creator_id, &guarantor_ids))
        .map_err(FrontendError::from)?;
    Ok(trust)
}

const DEFAULT_ATLAS_MAX_NODES: usize = 250;
const DEFAULT_ATLAS_MAX_EDGES: usize = 6_000;
const UNLIMITED_ATLAS_MAX_EDGES: usize = 25_000;
const MAX_ATLAS_MUTUAL_RESULTS: usize = 40;
const MAX_ATLAS_SEARCH_RESULTS: usize = 12;

pub(crate) fn atlas_node_key(self_did: &str, did: &str) -> String {
    if did == self_did {
        return "self".to_string();
    }
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"humoco-atlas-v1\0");
    hasher.update(self_did.as_bytes());
    hasher.update(b"\0");
    hasher.update(did.as_bytes());
    let hex = hasher.finalize().to_hex();
    hex[..16].to_string()
}

fn atlas_short_id(node_key: &str) -> String {
    if node_key == "self" {
        return "self".to_string();
    }
    let suffix = if node_key.len() >= 4 {
        &node_key[node_key.len() - 4..]
    } else {
        node_key
    };
    format!("…{}", suffix)
}

fn format_person_or_org_name(
    first_name: Option<&str>,
    last_name: Option<&str>,
    organization: Option<&str>,
) -> Option<String> {
    let first = first_name.unwrap_or("").trim();
    let last = last_name.unwrap_or("").trim();
    let full = format!("{} {}", first, last).trim().to_string();
    if !full.is_empty() && !full.to_lowercase().starts_with("did:") {
        return Some(full);
    }
    organization
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.to_lowercase().starts_with("did:"))
        .map(str::to_string)
}

fn contact_display_name(profile: &crate::models::FrontendUserProfile) -> Option<String> {
    format_person_or_org_name(
        profile.first_name.as_deref(),
        profile.last_name.as_deref(),
        profile.organization.as_deref(),
    )
}

fn load_canonical_atlas_names(
    state: &AppState,
    service: &mut human_money_core::app_service::AppService,
) -> std::collections::HashMap<String, (String, crate::models::FrontendWotNameSource)> {
    let mut map = std::collections::HashMap::new();
    let book_opt = state.cache_contacts().or_else(|| {
        crate::state::load_store_or_default(service, crate::state::STORE_ADDRESS_BOOK, None).ok()
    });
    if let Some(book) = book_opt {
        for (raw_did, contact) in &book.contacts {
            let Some(name) = crate::state::format_contact_display_name_in_book(&book, contact)
                .or_else(|| contact_display_name(&contact.profile))
            else {
                continue;
            };
            let key = crate::state::canonicalize_did(raw_did).unwrap_or_else(|_| raw_did.clone());
            map.insert(key, (name, crate::models::FrontendWotNameSource::Contact));
        }
    }

    // Add valid contact card names only as a lower-priority fallback (never overriding
    // saved address-book contacts and intentionally excluding region/community-only cards).
    match state.load_card_store_or_cached(service, None) {
        Ok(store) => {
            let now = Utc::now().timestamp().max(0) as u64;
            for sc in store.cards.values() {
                if !crate::services::market_service::is_usable_contact_card(sc, now) {
                    continue;
                }
                let prof = humoco_market::extract_public_profile(&sc.card);
                let Some(name) = format_person_or_org_name(
                    prof.first_name.as_deref(),
                    prof.last_name.as_deref(),
                    prof.organization.as_deref(),
                ) else {
                    continue;
                };
                let raw_did = sc.card.payload.did.clone();
                let key = crate::state::canonicalize_did(&raw_did).unwrap_or(raw_did);
                map.entry(key)
                    .or_insert((name, crate::models::FrontendWotNameSource::Card));
            }
        }
        Err(err) => {
            log::warn!(
                "Atlas: could not load contact cards for hop labels: {}",
                err
            );
        }
    }
    map
}

fn resolve_did_for_node_key(
    reg: &humoco_wot::TrustRegister,
    node_key: &str,
) -> Option<String> {
    if node_key == "self" {
        return Some(reg.self_did.clone());
    }
    let graph = reg.get_or_build_graph_cache();
    graph
        .id_to_did
        .iter()
        .find(|did| atlas_node_key(&reg.self_did, did) == node_key)
        .cloned()
}

pub fn get_wot_network_graph_impl(
    max_depth: u8,
    unlimited: Option<bool>,
    state: &AppState,
) -> Result<crate::models::FrontendWotNetworkGraphDto, FrontendError> {
    let mut service = state.authorize_and_lock(crate::state::RequiredAccess::Unlocked, None)?;
    let reg = state
        .get_or_load_wot_register(&mut service, None)
        .map_err(FrontendError::from)?;
    let atlas_names = load_canonical_atlas_names(state, &mut service);

    let applied_max_depth = max_depth.clamp(1, reg.policy.max_eval_depth.max(3));
    let is_unlimited = unlimited.unwrap_or(false);
    let max_nodes = if is_unlimited {
        None
    } else {
        Some(DEFAULT_ATLAS_MAX_NODES)
    };
    let max_edges = if is_unlimited {
        UNLIMITED_ATLAS_MAX_EDGES
    } else {
        DEFAULT_ATLAS_MAX_EDGES
    };

    let snap = reg.build_neighborhood_snapshot(applied_max_depth, max_nodes, max_edges);
    let nodes = snap
        .nodes
        .into_iter()
        .map(|n| {
            let node_key = atlas_node_key(&reg.self_did, &n.did);
            let short_id = atlas_short_id(&node_key);
            let is_self = n.distance == 0;
            let resolved = if is_self {
                None
            } else {
                atlas_names.get(&n.did)
            };
            let display_name = resolved.map(|(name, _)| name.clone());
            let name_source = resolved.map(|(_, src)| *src);
            let is_known_contact =
                is_self || matches!(name_source, Some(crate::models::FrontendWotNameSource::Contact));
            let trust_level = if is_self {
                3
            } else if n.distance == 1 {
                reg.own_contacts
                    .get(&n.did)
                    .map(|e| e.level)
                    .unwrap_or(n.best_incoming_level)
            } else {
                n.best_incoming_level
            };
            crate::models::FrontendWotNetworkNodeDto {
                node_key,
                short_id,
                display_name,
                is_known_contact,
                name_source,
                distance: n.distance,
                trust_level,
            }
        })
        .collect();

    let edges = snap
        .edges
        .into_iter()
        .map(|e| crate::models::FrontendWotNetworkEdgeDto {
            from_idx: e.from_idx,
            to_idx: e.to_idx,
            level: e.level,
            is_tree: e.is_tree,
        })
        .collect();

    Ok(crate::models::FrontendWotNetworkGraphDto {
        nodes,
        edges,
        total_reachable: snap.total_reachable,
        total_in_depth: snap.total_in_depth,
        truncated: snap.truncated,
        applied_max_depth,
    })
}

pub fn get_wot_node_details_impl(
    node_key: String,
    max_depth: u8,
    state: &AppState,
) -> Result<Option<crate::models::FrontendWotNodeDetailsDto>, FrontendError> {
    let mut service = state.authorize_and_lock(crate::state::RequiredAccess::Unlocked, None)?;
    let reg = state
        .get_or_load_wot_register(&mut service, None)
        .map_err(FrontendError::from)?;
    let Some(target_did) = resolve_did_for_node_key(&reg, node_key.trim()) else {
        return Ok(None);
    };
    if target_did == reg.self_did {
        return Ok(None);
    }

    let applied_max_depth = max_depth.clamp(1, reg.policy.max_eval_depth.max(3));
    let Some(steps) = reg.shortest_path_to_did(&target_did, applied_max_depth) else {
        return Ok(None);
    };
    let atlas_names = load_canonical_atlas_names(state, &mut service);

    let mut path_keys = std::collections::HashSet::new();
    let path: Vec<crate::models::FrontendWotPathStepDto> = steps
        .iter()
        .enumerate()
        .map(|(idx, step)| {
            let key = atlas_node_key(&reg.self_did, &step.did);
            path_keys.insert(key.clone());
            let short_id = atlas_short_id(&key);
            let resolved = atlas_names.get(&step.did);
            let display_name = resolved.map(|(name, _)| name.clone());
            let name_source = resolved.map(|(_, src)| *src);
            let is_known_contact =
                matches!(name_source, Some(crate::models::FrontendWotNameSource::Contact));
            crate::models::FrontendWotPathStepDto {
                node_key: key,
                short_id,
                display_name,
                is_known_contact,
                name_source,
                distance: (idx + 1) as u8,
                edge_level: step.level,
            }
        })
        .collect();

    let distance = path.len() as u8;
    let target_key = atlas_node_key(&reg.self_did, &target_did);
    let target_short_id = atlas_short_id(&target_key);
    let target_resolved = atlas_names.get(&target_did);
    let target_display_name = target_resolved.map(|(name, _)| name.clone());
    let target_name_source = target_resolved.map(|(_, src)| *src);
    let target_known =
        matches!(target_name_source, Some(crate::models::FrontendWotNameSource::Contact));
    let trust_level = if distance == 1 {
        reg.own_contacts
            .get(&target_did)
            .map(|e| e.level)
            .unwrap_or(1)
    } else {
        path.last().map(|s| s.edge_level).unwrap_or(1)
    };

    let mutual_contacts = if distance <= 2 {
        reg.mutual_direct_contacts(&target_did, MAX_ATLAS_MUTUAL_RESULTS)
            .into_iter()
            .filter_map(|m| {
                let m_key = atlas_node_key(&reg.self_did, &m.did);
                let m_short = atlas_short_id(&m_key);
                let resolved = atlas_names.get(&m.did);
                let name = resolved
                    .map(|(n, _)| n.clone())
                    .unwrap_or_else(|| m_short.clone());
                let name_source = resolved.map(|(_, src)| *src);
                let on_shortest_path = path_keys.contains(&m_key);
                Some(crate::models::FrontendWotMutualContactDto {
                    node_key: m_key,
                    short_id: m_short,
                    display_name: name,
                    name_source,
                    own_level: m.own_level,
                    target_level: m.target_level,
                    on_shortest_path,
                })
            })
            .collect()
    } else {
        Vec::new()
    };

    Ok(Some(crate::models::FrontendWotNodeDetailsDto {
        node_key: target_key,
        short_id: target_short_id,
        display_name: target_display_name,
        is_known_contact: target_known,
        name_source: target_name_source,
        distance,
        trust_level,
        path,
        mutual_contacts,
    }))
}

pub fn find_wot_path_impl(
    query: String,
    max_depth: Option<u8>,
    state: &AppState,
) -> Result<Vec<crate::models::FrontendWotPathMatchDto>, FrontendError> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let mut service = state.authorize_and_lock(crate::state::RequiredAccess::Unlocked, None)?;
    let reg = state
        .get_or_load_wot_register(&mut service, None)
        .map_err(FrontendError::from)?;
    let atlas_names = load_canonical_atlas_names(state, &mut service);

    let applied_max_depth = max_depth
        .unwrap_or(reg.policy.max_eval_depth.max(3))
        .clamp(1, reg.policy.max_eval_depth.max(3));
    let q_lower = trimmed.to_lowercase();
    let q_clean = q_lower.trim_start_matches('…');

    let graph = reg.get_or_build_graph_cache();
    let distances = graph.shortest_distances_from_self();
    let mut matches: Vec<crate::models::FrontendWotPathMatchDto> = Vec::new();

    for (&node_id, &dist) in &distances {
        if node_id == 0 || dist == 0 || dist > applied_max_depth {
            continue;
        }
        let did = &graph.id_to_did[node_id as usize];
        let node_key = atlas_node_key(&reg.self_did, did);
        let short_id = atlas_short_id(&node_key);
        let resolved = atlas_names.get(did);
        let display_name = resolved.map(|(name, _)| name.clone());
        let name_source = resolved.map(|(_, src)| *src);
        let is_known_contact =
            matches!(name_source, Some(crate::models::FrontendWotNameSource::Contact));

        let name_hit = display_name
            .as_deref()
            .is_some_and(|name| name.to_lowercase().contains(&q_lower));
        let id_hit = !q_clean.is_empty()
            && (short_id.to_lowercase().contains(q_clean)
                || node_key.to_lowercase().contains(q_clean));

        if name_hit || id_hit {
            let trust_level = if dist == 1 {
                reg.own_contacts.get(did).map(|e| e.level).unwrap_or(1)
            } else {
                1
            };
            matches.push(crate::models::FrontendWotPathMatchDto {
                node_key,
                short_id,
                display_name,
                is_known_contact,
                name_source,
                distance: dist,
                trust_level,
            });
        }
    }

    matches.sort_by(|a, b| {
        a.distance
            .cmp(&b.distance)
            .then_with(|| b.is_known_contact.cmp(&a.is_known_contact))
            .then_with(|| {
                a.display_name
                    .as_deref()
                    .unwrap_or(&a.short_id)
                    .cmp(b.display_name.as_deref().unwrap_or(&b.short_id))
            })
    });
    matches.truncate(MAX_ATLAS_SEARCH_RESULTS);
    Ok(matches)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{FrontendContact, FrontendUserProfile};
    use human_money_core::app_service::AppService;
    use std::path::{Path, PathBuf};

    const ALICE_PHRASE: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
    const BOB_PHRASE: &str = "zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo wrong";
    const DAVE_PHRASE: &str =
        "vessel ladder alter error federal sibling chat ability sun glass valve picture";

    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn new(name: &str) -> Self {
            let p = std::env::temp_dir().join(format!(
                "humoco_wot_test_{}_{}",
                name,
                uuid::Uuid::new_v4()
            ));
            std::fs::create_dir_all(&p).unwrap();
            Self(p)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn setup_test_app(dir: &Path, profile_name: &str, phrase: &str, password: &str) -> AppService {
        let mut service = AppService::new(dir).unwrap();
        service
            .create_profile(
                profile_name,
                phrase,
                None,
                password,
                human_money_core::MnemonicLanguage::English,
                "device-wot-test".into(),
                true,
                human_money_core::ProfileCreationOrigin::Fresh,
            )
            .unwrap();
        service
    }

    fn create_test_state(service: AppService) -> AppState {
        AppState::new(service)
    }

    fn make_contact(did: &str, name: &str, trust_level: u8, desired_hops: u8) -> FrontendContact {
        FrontendContact {
            did: did.to_string(),
            profile: FrontendUserProfile {
                first_name: Some(name.to_string()),
                ..Default::default()
            },
            tags: vec![],
            added_at: "2026-01-01T00:00:00Z".to_string(),
            notes: None,
            trust_level: Some(trust_level),
            desired_hops: Some(desired_hops),
            has_peer_list: false,
            peer_list_updated_at: None,
            is_mutual_contact: false,
            syncs: vec![],
            group_id: None,
            account_label: None,
            group_name: None,
        }
    }

    fn sign_provider_filter_with(
        svc: &AppService,
        name: &str,
        version: u64,
        iat: u64,
        source_url: Option<String>,
        members: &[(String, u8)],
    ) -> String {
        svc.with_wallet_and_identity(|_w, id| {
            let signer = crate::state::DidWotSigner::from_identity(id);
            humoco_wot::create_and_sign_provider_filter(
                &signer,
                name,
                version,
                iat,
                humoco_wot::ProviderFilterMetadata {
                    source_url,
                    ..Default::default()
                },
                members,
            )
            .unwrap()
        })
        .unwrap()
    }

    fn spawn_single_provider_server(
        listener: tokio::net::TcpListener,
        body: String,
        hit_tx: tokio::sync::oneshot::Sender<()>,
        release_rx: tokio::sync::oneshot::Receiver<()>,
    ) -> tokio::task::JoinHandle<()> {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        tokio::spawn(async move {
            let (mut stream, _) = listener
                .accept()
                .await
                .expect("mock provider server must accept connection");
            let mut req_buf = [0u8; 1024];
            let n = stream
                .read(&mut req_buf)
                .await
                .expect("mock provider must read request");
            assert!(n > 0, "expected non-empty HTTP request");
            hit_tx
                .send(())
                .expect("test harness must await provider hit notification");
            release_rx
                .await
                .expect("test harness must release provider response");
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(resp.as_bytes()).await;
            let _ = stream.shutdown().await;
        })
    }

    fn spawn_chunked_oversized_server(
        listener: tokio::net::TcpListener,
    ) -> tokio::task::JoinHandle<()> {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        tokio::spawn(async move {
            let (mut stream, _) = listener
                .accept()
                .await
                .expect("mock oversized server must accept connection");
            let mut req_buf = [0u8; 1024];
            let n = stream
                .read(&mut req_buf)
                .await
                .expect("mock oversized server must read request");
            assert!(n > 0, "expected non-empty HTTP request");
            stream
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\n\r\n",
                )
                .await
                .expect("header write must succeed");
            let chunk = vec![b'a'; 64 * 1024];
            let hdr = format!("{:x}\r\n", chunk.len());
            let chunks_needed = (humoco_wot::MAX_PROVIDER_FILTER_RAW_LEN / chunk.len()) + 2;
            let mut aborted_early = false;
            for _ in 0..chunks_needed {
                if stream.write_all(hdr.as_bytes()).await.is_err()
                    || stream.write_all(&chunk).await.is_err()
                    || stream.write_all(b"\r\n").await.is_err()
                {
                    aborted_early = true;
                    break;
                }
            }
            if !aborted_early {
                let _ = stream.write_all(b"0\r\n\r\n").await;
            }
        })
    }

    #[test]
    fn test_contact_trust_sync_canonical_dedup_and_delete() {
        let base_dir = TempDirGuard::new("trust_sync");
        let password = "TestPassword123!";
        let alice_service = setup_test_app(
            &base_dir.path().join("alice"),
            "Alice",
            ALICE_PHRASE,
            password,
        );
        let bob_service = setup_test_app(&base_dir.path().join("bob"), "Bob", BOB_PHRASE, password);

        let bob_did = bob_service
            .with_wallet(|w| w.get_user_id().to_string())
            .unwrap();
        let state = create_test_state(alice_service);

        let contact = FrontendContact {
            did: bob_did.clone(),
            profile: FrontendUserProfile {
                first_name: Some("Bob".to_string()),
                last_name: Some("Tester".to_string()),
                ..Default::default()
            },
            tags: vec![],
            added_at: "2026-01-01T00:00:00Z".to_string(),
            notes: None,
            trust_level: Some(2),
            desired_hops: Some(3),
            has_peer_list: false,
            peer_list_updated_at: None,
            is_mutual_contact: false,
            syncs: vec![],
            group_id: None,
            account_label: None,
            group_name: None,
        };

        {
            let mut s = state.service.lock().unwrap();
            state
                .save_contact(&mut s, contact.clone(), Some(password))
                .unwrap();
        }

        // Verify WoT register reflects level 2 and default desired_hops 2
        {
            let mut s = state.service.lock().unwrap();
            let reg = state
                .get_or_load_wot_register(&mut s, Some(password))
                .unwrap();
            let can_did = crate::state::canonicalize_did(&bob_did).unwrap();
            let entry = reg
                .own_contacts
                .get(&can_did)
                .expect("Bob should be in own_contacts");
            assert_eq!(entry.level, 2);
            assert_eq!(entry.desired_hops, 2);
        }

        // Verify summary
        let summary = get_wot_summary_impl(&state).unwrap();
        assert_eq!(summary.rated_contacts_count, 1);
        assert_eq!(summary.verified_humans_count, 0);

        // Update Bob's trust level to 0 (verified human only)
        let mut updated_contact = contact;
        updated_contact.trust_level = Some(0);
        {
            let mut s = state.service.lock().unwrap();
            state
                .save_contact(&mut s, updated_contact, Some(password))
                .unwrap();
        }
        {
            let mut s = state.service.lock().unwrap();
            let reg = state
                .get_or_load_wot_register(&mut s, Some(password))
                .unwrap();
            let can_did = crate::state::canonicalize_did(&bob_did).unwrap();
            let entry = reg.own_contacts.get(&can_did).unwrap();
            assert_eq!(entry.level, 0);
            assert_eq!(entry.desired_hops, 0);
        }

        let summary2 = get_wot_summary_impl(&state).unwrap();
        assert_eq!(summary2.rated_contacts_count, 0);
        assert_eq!(summary2.verified_humans_count, 1);

        // Delete contact -> verify removed from register
        {
            let mut s = state.service.lock().unwrap();
            state
                .delete_contact(&mut s, &bob_did, Some(password))
                .unwrap();
        }
        {
            let mut s = state.service.lock().unwrap();
            let reg = state
                .get_or_load_wot_register(&mut s, Some(password))
                .unwrap();
            let can_did = crate::state::canonicalize_did(&bob_did).unwrap();
            assert!(!reg.own_contacts.contains_key(&can_did));
        }
    }

    #[test]
    fn test_container_export_import_roundtrip_and_invalid_password() {
        let base_dir = TempDirGuard::new("container_roundtrip");
        let alice_dir = base_dir.path().join("alice");
        let bob_dir = base_dir.path().join("bob");
        let password = "TestPassword123!";

        let alice_service = setup_test_app(&alice_dir, "Alice", ALICE_PHRASE, password);
        let bob_service = setup_test_app(&bob_dir, "Bob", BOB_PHRASE, password);

        let alice_state = create_test_state(alice_service);
        let bob_state = create_test_state(bob_service);

        let bob_did = {
            let s = bob_state.service.lock().unwrap();
            s.with_wallet(|w| w.get_user_id().to_string()).unwrap()
        };
        let alice_did = {
            let s = alice_state.service.lock().unwrap();
            s.with_wallet(|w| w.get_user_id().to_string()).unwrap()
        };

        // Alice adds Bob as contact level 2
        let bob_contact = make_contact(&bob_did, "Bob", 2, 3);
        {
            let mut s = alice_state.service.lock().unwrap();
            alice_state
                .save_contact(&mut s, bob_contact, Some(password))
                .unwrap();
        }

        // 1. Password container export (must NOT commit sync receipt to sent_log)
        let container_pwd = "SecretContainerPass123!";
        let container_bytes = export_wot_package_impl(
            None,
            Some(container_pwd.to_string()),
            None,
            Some(password.to_string()),
            &alice_state,
        )
        .unwrap();
        {
            let mut s = alice_state.service.lock().unwrap();
            let reg = alice_state
                .get_or_load_wot_register(&mut s, Some(password))
                .unwrap();
            assert!(
                reg.sent_log.is_empty(),
                "password export must not commit single-recipient sync receipt"
            );
        }

        // Invariant: wrong container password must fail AEAD decryption specifically, not envelope/session checks.
        let wrong_pwd_err = import_wot_package_impl(
            container_bytes.clone(),
            Some("WrongPassword".to_string()),
            Some(password.to_string()),
            &bob_state,
        )
        .expect_err("wrong container password must fail decryption");
        assert!(
            wrong_pwd_err.message.contains("AEAD decryption failed"),
            "unexpected error for wrong container password: {}",
            wrong_pwd_err.message
        );

        // Positive baseline: Bob imports with correct container password -> succeeds
        let import_res = import_wot_package_impl(
            container_bytes,
            Some(container_pwd.to_string()),
            Some(password.to_string()),
            &bob_state,
        )
        .unwrap();

        assert_eq!(import_res.sender_did, alice_did);
        assert_eq!(import_res.imported, 1);

        // 2. TargetDid container export (targeted to Bob's DID -> MUST commit sync receipt)
        let target_container_bytes = export_wot_package_impl(
            Some(bob_did.clone()),
            None,
            None,
            Some(password.to_string()),
            &alice_state,
        )
        .unwrap();
        {
            let mut s = alice_state.service.lock().unwrap();
            let reg = alice_state
                .get_or_load_wot_register(&mut s, Some(password))
                .unwrap();
            let can_bob = crate::state::canonicalize_did(&bob_did).unwrap();
            assert!(
                reg.sent_log.contains_key(&can_bob),
                "single-recipient TargetDid export must commit sync receipt for recipient"
            );
        }

        // Bob imports without container password -> decrypted via Bob's DID key
        let target_import_res = import_wot_package_impl(
            target_container_bytes,
            None,
            Some(password.to_string()),
            &bob_state,
        )
        .unwrap();

        assert_eq!(target_import_res.sender_did, alice_did);
    }

    async fn send_and_receive_offline_transfer(
        alice_state: &AppState,
        bob_state: &AppState,
        bob_did: &str,
        bob_identity: &human_money_core::models::profile::UserIdentity,
        standards: &std::collections::HashMap<String, String>,
        password: &str,
    ) -> (Option<String>, Option<usize>) {
        use crate::models::{FrontendSourceTransfer, ReceiveCommitMode};
        use crate::services::transfer_service::{create_transfer_bundle_impl, receive_bundle_impl};
        use human_money_core::services::bundle_processor::open_and_verify_bundle;

        let v_id = alice_state
            .service
            .lock()
            .unwrap()
            .with_wallet_and_identity(|w, id| w.list_vouchers(id, None, None, None))
            .unwrap()[0]
            .local_instance_id
            .clone();
        let res = create_transfer_bundle_impl(
            None,
            bob_did.to_string(),
            vec![FrontendSourceTransfer {
                local_instance_id: v_id,
                amount_to_send: "10".into(),
            }],
            None,
            None,
            standards.clone(),
            None,
            Some(false),
            None,
            Some(password.to_string()),
            alice_state,
        )
        .await
        .unwrap();
        let opened = open_and_verify_bundle(bob_identity, &res.bundle_data).unwrap();
        let recv = receive_bundle_impl(
            None,
            res.bundle_data,
            standards.clone(),
            Some(password.to_string()),
            false,
            Some(ReceiveCommitMode::ForceTrustOffline),
            None,
            bob_state,
        )
        .await
        .unwrap();
        (opened.wot_sync_json, recv.wot_imported_lists)
    }

    #[tokio::test]
    async fn test_piggybacking_respects_contact_trust_level_end_to_end() {
        use human_money_core::models::profile::PublicProfile;
        use human_money_core::models::voucher::{NewVoucherData, ValueDefinition};
        use human_money_core::models::voucher_standard_definition::VoucherStandardDefinition;
        use std::collections::HashMap;

        // Invariant: Sending a voucher via create_transfer_bundle_impl to a level-0 contact MUST NOT
        // piggyback Alice's WoT sync package (even when Alice has other rated contacts), whereas
        // upgrading the recipient to level 1 MUST piggyback and import Alice's WoT list on receive.
        let base_dir = TempDirGuard::new("piggyback_e2e");
        let password = "TestPassword123!";
        let mut alice_svc = setup_test_app(
            &base_dir.path().join("alice"),
            "Alice",
            ALICE_PHRASE,
            password,
        );
        let mut bob_svc = setup_test_app(&base_dir.path().join("bob"), "Bob", BOB_PHRASE, password);
        let charlie_svc = setup_test_app(
            &base_dir.path().join("charlie"),
            "Charlie",
            crate::test_support::CHARLIE_PHRASE,
            password,
        );

        alice_svc.unlock_session(password, 3600).unwrap();
        bob_svc.unlock_session(password, 3600).unwrap();

        let alice_did = alice_svc
            .with_wallet(|w| w.get_user_id().to_string())
            .unwrap();
        let can_alice = crate::state::canonicalize_did(&alice_did).unwrap();
        let bob_did = bob_svc
            .with_wallet(|w| w.get_user_id().to_string())
            .unwrap();
        let bob_identity = bob_svc
            .with_wallet_and_identity(|_, id| id.clone())
            .unwrap();
        let charlie_did = charlie_svc
            .with_wallet(|w| w.get_user_id().to_string())
            .unwrap();

        let std_toml = human_money_core::test_utils::REGULAR_TEST_STANDARD_TOML.clone();
        let (std_def, _) = VoucherStandardDefinition::from_toml(&std_toml).unwrap();
        let standards = HashMap::from([(std_def.immutable.identity.uuid, std_toml.clone())]);

        alice_svc
            .create_new_voucher(
                &std_toml,
                NewVoucherData {
                    creator_profile: PublicProfile {
                        id: Some(alice_did),
                        ..Default::default()
                    },
                    nominal_value: ValueDefinition {
                        amount: "50".into(),
                        ..Default::default()
                    },
                    ..Default::default()
                },
                Some(password),
            )
            .unwrap();

        let alice_state = create_test_state(alice_svc);
        let bob_state = create_test_state(bob_svc);

        // Give Alice a rated contact (Charlie level 1) so Alice's own_signed_list is non-empty,
        // and add Bob at level 0 (verified human only -> must NOT trigger piggybacking).
        {
            let mut s = alice_state.service.lock().unwrap();
            alice_state
                .save_contact(
                    &mut s,
                    make_contact(&charlie_did, "Charlie", 1, 2),
                    Some(password),
                )
                .unwrap();
            alice_state
                .save_contact(&mut s, make_contact(&bob_did, "Bob", 0, 0), Some(password))
                .unwrap();
        }

        let (wot_lvl0, imported_lvl0) = send_and_receive_offline_transfer(
            &alice_state,
            &bob_state,
            &bob_did,
            &bob_identity,
            &standards,
            password,
        )
        .await;
        assert!(
            wot_lvl0.is_none(),
            "level-0 contact must NOT receive piggybacked WoT sync package"
        );
        assert_eq!(imported_lvl0, None);

        // Upgrade Bob to level 1 -> positive baseline MUST piggyback and import Alice's list
        {
            let mut s = alice_state.service.lock().unwrap();
            alice_state
                .save_contact(&mut s, make_contact(&bob_did, "Bob", 1, 2), Some(password))
                .unwrap();
        }

        let (wot_lvl1, imported_lvl1) = send_and_receive_offline_transfer(
            &alice_state,
            &bob_state,
            &bob_did,
            &bob_identity,
            &standards,
            password,
        )
        .await;
        assert!(
            wot_lvl1.is_some(),
            "level-1 contact must receive piggybacked WoT sync package"
        );
        assert_eq!(imported_lvl1, Some(1));

        let mut s = bob_state.service.lock().unwrap();
        let bob_reg = bob_state
            .get_or_load_wot_register(&mut s, Some(password))
            .unwrap();
        assert!(
            bob_reg.raw_list_store.contains_key(&can_alice),
            "Bob's WoT register must store Alice's piggybacked signed list"
        );
    }

    #[test]
    fn test_set_wot_max_hops_updates_contacts_and_rejects_out_of_range() {
        let base_dir = TempDirGuard::new("max_hops");
        let password = "TestPassword123!";
        let alice_service = setup_test_app(
            &base_dir.path().join("alice"),
            "Alice",
            ALICE_PHRASE,
            password,
        );
        let bob_service = setup_test_app(&base_dir.path().join("bob"), "Bob", BOB_PHRASE, password);
        let dave_service = setup_test_app(
            &base_dir.path().join("dave"),
            "Dave",
            crate::test_support::CHARLIE_PHRASE,
            password,
        );

        let bob_did = bob_service
            .with_wallet(|w| w.get_user_id().to_string())
            .unwrap();
        let dave_did = dave_service
            .with_wallet(|w| w.get_user_id().to_string())
            .unwrap();
        let alice_state = create_test_state(alice_service);

        {
            let mut s = alice_state.service.lock().unwrap();
            alice_state
                .save_contact(&mut s, make_contact(&bob_did, "Bob", 2, 3), Some(password))
                .unwrap();
            alice_state
                .save_contact(
                    &mut s,
                    make_contact(&dave_did, "Dave", 0, 0),
                    Some(password),
                )
                .unwrap();
        }

        // Verify initial state: Bob has desired_hops 2 (default own_list_max_hops), Dave has 0
        {
            let mut s = alice_state.service.lock().unwrap();
            let reg = alice_state
                .get_or_load_wot_register(&mut s, Some(password))
                .unwrap();
            let bob_can = crate::state::canonicalize_did(&bob_did).unwrap();
            let dave_can = crate::state::canonicalize_did(&dave_did).unwrap();
            assert_eq!(reg.own_contacts.get(&bob_can).unwrap().desired_hops, 2);
            assert_eq!(reg.own_contacts.get(&dave_can).unwrap().desired_hops, 0);
        }

        // Invariant: max_hops outside 1..=3 must fail with range error; valid boundaries 1 and 3 succeed.
        let err0 = set_wot_max_hops_impl(0, Some(password.to_string()), &alice_state)
            .expect_err("max_hops=0 must be rejected");
        assert!(
            err0.message.contains("maxHops must be between 1 and 3"),
            "unexpected error for max_hops=0: {}",
            err0.message
        );

        let err4 = set_wot_max_hops_impl(4, Some(password.to_string()), &alice_state)
            .expect_err("max_hops=4 must be rejected");
        assert!(
            err4.message.contains("maxHops must be between 1 and 3"),
            "unexpected error for max_hops=4: {}",
            err4.message
        );

        // Lower valid boundary: set to 1
        let summary1 = set_wot_max_hops_impl(1, Some(password.to_string()), &alice_state).unwrap();
        assert_eq!(summary1.own_list_max_hops, 1);

        // Upper valid boundary: set to 3
        let summary = set_wot_max_hops_impl(3, Some(password.to_string()), &alice_state).unwrap();
        assert_eq!(summary.own_list_max_hops, 3);

        // Verify register: Bob updated to 3, Dave stayed 0
        {
            let mut s = alice_state.service.lock().unwrap();
            let reg = alice_state
                .get_or_load_wot_register(&mut s, Some(password))
                .unwrap();
            let bob_can = crate::state::canonicalize_did(&bob_did).unwrap();
            let dave_can = crate::state::canonicalize_did(&dave_did).unwrap();
            assert_eq!(reg.policy.own_list_max_hops, 3);
            assert_eq!(reg.own_contacts.get(&bob_can).unwrap().desired_hops, 3);
            assert_eq!(reg.own_contacts.get(&dave_can).unwrap().desired_hops, 0);
        }

        // Verify cached contacts reflect updated desired_hops
        let cached = alice_state.get_cached_contacts().unwrap();
        let bob_cached = cached.iter().find(|c| c.did == bob_did).unwrap();
        assert_eq!(bob_cached.desired_hops, Some(3));
        let dave_cached = cached.iter().find(|c| c.did == dave_did).unwrap();
        assert_eq!(dave_cached.desired_hops, Some(0));
    }

    #[test]
    fn test_multi_recipient_share_with_all_contacts_roundtrip() {
        let base_dir = TempDirGuard::new("multi_recipient");
        let password = "TestPassword123!";

        let alice_service = setup_test_app(
            &base_dir.path().join("alice"),
            "Alice",
            ALICE_PHRASE,
            password,
        );
        let bob_service = setup_test_app(&base_dir.path().join("bob"), "Bob", BOB_PHRASE, password);
        let charlie_service = setup_test_app(
            &base_dir.path().join("charlie"),
            "Charlie",
            crate::test_support::CHARLIE_PHRASE,
            password,
        );
        let dave_service =
            setup_test_app(&base_dir.path().join("dave"), "Dave", DAVE_PHRASE, password);

        let alice_state = create_test_state(alice_service);
        let bob_state = create_test_state(bob_service);
        let charlie_state = create_test_state(charlie_service);
        let dave_state = create_test_state(dave_service);

        let alice_did = alice_state
            .service
            .lock()
            .unwrap()
            .with_wallet(|w| w.get_user_id().to_string())
            .unwrap();
        let bob_did = bob_state
            .service
            .lock()
            .unwrap()
            .with_wallet(|w| w.get_user_id().to_string())
            .unwrap();
        let charlie_did = charlie_state
            .service
            .lock()
            .unwrap()
            .with_wallet(|w| w.get_user_id().to_string())
            .unwrap();
        let dave_did = dave_state
            .service
            .lock()
            .unwrap()
            .with_wallet(|w| w.get_user_id().to_string())
            .unwrap();

        // Add level-0 contact Dave: level-0 contacts must NOT count as rated recipients.
        {
            let mut s = alice_state.service.lock().unwrap();
            alice_state
                .save_contact(
                    &mut s,
                    make_contact(&dave_did, "Dave", 0, 0),
                    Some(password),
                )
                .unwrap();
        }

        // Invariant: share_with_all_contacts with zero rated (level 1-3) contacts must fail closed.
        let empty_err = export_wot_package_impl(
            None,
            None,
            Some(true),
            Some(password.to_string()),
            &alice_state,
        )
        .expect_err("export with only level-0 contacts must fail");
        assert!(
            empty_err
                .message
                .contains("No rated contacts (level 1-3) available to encrypt for"),
            "unexpected error: {}",
            empty_err.message
        );

        // Alice adds Bob (level 2) and Charlie (level 1)
        {
            let mut s = alice_state.service.lock().unwrap();
            alice_state
                .save_contact(&mut s, make_contact(&bob_did, "Bob", 2, 3), Some(password))
                .unwrap();
            alice_state
                .save_contact(
                    &mut s,
                    make_contact(&charlie_did, "Charlie", 1, 3),
                    Some(password),
                )
                .unwrap();
        }

        let container_bytes = export_wot_package_impl(
            None,
            None,
            Some(true),
            Some(password.to_string()),
            &alice_state,
        )
        .unwrap();

        // Dave (level 0) must NOT be able to decrypt the multi-recipient container.
        let dave_err = import_wot_package_impl(
            container_bytes.clone(),
            None,
            Some(password.to_string()),
            &dave_state,
        )
        .expect_err("level-0 contact must not be encrypted for");
        assert!(
            dave_err.message.contains("not in the list of recipients"),
            "unexpected error for excluded level-0 recipient: {}",
            dave_err.message
        );

        // Both Bob and Charlie import the exact same container without any password.
        let bob_import = import_wot_package_impl(
            container_bytes.clone(),
            None,
            Some(password.to_string()),
            &bob_state,
        )
        .unwrap();
        assert_eq!(bob_import.sender_did, alice_did);
        assert_eq!(bob_import.imported, 1);
        assert!(!bob_import.is_provider_filter);

        let charlie_import = import_wot_package_impl(
            container_bytes,
            None,
            Some(password.to_string()),
            &charlie_state,
        )
        .unwrap();
        assert_eq!(charlie_import.sender_did, alice_did);
        assert_eq!(charlie_import.imported, 1);
        assert!(!charlie_import.is_provider_filter);
    }

    #[tokio::test]
    async fn test_provider_filter_import_trust_and_voucher_preview() {
        let base_dir = TempDirGuard::new("provider_filter");
        let password = "TestPassword123!";
        let alice_service = setup_test_app(
            &base_dir.path().join("alice"),
            "Alice",
            ALICE_PHRASE,
            password,
        );
        let charlie_service = setup_test_app(
            &base_dir.path().join("charlie"),
            "Charlie",
            crate::test_support::CHARLIE_PHRASE,
            password,
        );
        let prov_service = setup_test_app(
            &base_dir.path().join("prov"),
            "Minuto Verband",
            crate::test_support::READER1_PHRASE,
            password,
        );

        let alice_state = create_test_state(alice_service);
        let charlie_state = create_test_state(charlie_service);

        let charlie_did = charlie_state
            .service
            .lock()
            .unwrap()
            .with_wallet(|w| w.get_user_id().to_string())
            .unwrap();
        let prov_did = prov_service
            .with_wallet(|w| w.get_user_id().to_string())
            .unwrap();
        let can_charlie = crate::state::canonicalize_did(&charlie_did).unwrap();
        let now_secs = Utc::now().timestamp() as u64;

        let raw_filter_json = sign_provider_filter_with(
            &prov_service,
            "Minuto Verband e.V.",
            1,
            now_secs,
            Some("https://minuto.org/filter.json".to_string()),
            &[(can_charlie.clone(), 2)],
        );

        // 1. Alice imports the raw JSON provider filter
        let import_res = import_wot_package_impl(
            raw_filter_json.as_bytes().to_vec(),
            None,
            Some(password.to_string()),
            &alice_state,
        )
        .unwrap();

        assert!(import_res.is_provider_filter);
        assert_eq!(
            import_res.provider_name.as_deref(),
            Some("Minuto Verband e.V.")
        );
        assert_eq!(import_res.provider_member_count, Some(1));
        let can_prov_did = crate::state::canonicalize_did(&prov_did).unwrap();
        assert_eq!(import_res.sender_did, can_prov_did);

        // 2. Verify summary count includes provider filter
        let summary = get_wot_summary_impl(&alice_state).unwrap();
        assert_eq!(summary.provider_filters_count, 1);

        // 3. Verify get_wot_providers returns the provider (initially trust level 0)
        let providers = get_wot_providers_impl(&alice_state).unwrap();
        assert_eq!(providers.len(), 1);
        assert_eq!(providers[0].name, "Minuto Verband e.V.");
        assert_eq!(providers[0].issuer_did, can_prov_did);
        assert_eq!(providers[0].trust_level, 0);

        // 4. Alice sets provider trust level to 3
        let updated_provs = set_wot_provider_trust_impl(
            prov_did.clone(),
            3,
            Some(password.to_string()),
            &alice_state,
        )
        .unwrap();
        assert_eq!(updated_provs[0].trust_level, 3);

        // 5. Evaluate voucher trust preview for Charlie
        let voucher_trust =
            evaluate_voucher_trust_preview_impl(charlie_did.clone(), vec![], &alice_state).unwrap();
        assert!(voucher_trust.score > 0.0);
        assert!(voucher_trust.trust_percent > 0);
        assert_eq!(
            voucher_trust.primary_bridge_name.as_deref(),
            Some("Minuto Verband e.V.")
        );

        // 6. Test removing provider filter
        let remaining =
            remove_wot_provider_impl(prov_did.clone(), Some(password.to_string()), &alice_state)
                .unwrap();
        assert_eq!(remaining.len(), 0);

        let summary_after = get_wot_summary_impl(&alice_state).unwrap();
        assert_eq!(summary_after.provider_filters_count, 0);

        // 7. Invariant: non-HTTPS provider sourceUrl must be rejected by SSRF/HTTPS guard.
        let insecure_filter_json = sign_provider_filter_with(
            &prov_service,
            "Minuto Insecure",
            2,
            now_secs,
            Some("ftp://insecure.example.com/filter.json".to_string()),
            &[(can_charlie, 2)],
        );
        import_wot_package_impl(
            insecure_filter_json.as_bytes().to_vec(),
            None,
            Some(password.to_string()),
            &alice_state,
        )
        .unwrap();

        let refresh_err =
            refresh_wot_provider_url_impl(prov_did, Some(password.to_string()), &alice_state)
                .await
                .expect_err("non-HTTPS provider sourceUrl must be rejected");
        assert!(
            refresh_err
                .message
                .contains("Security violation: provider sourceUrl failed SSRF/HTTPS validation"),
            "unexpected error: {}",
            refresh_err.message
        );
    }

    #[test]
    fn test_looks_like_provider_filter_enforces_max_len_and_typ() {
        // Invariant: Only UTF-8 JSON with typ == PROVIDER_FILTER_TYP and byte length <= MAX_PROVIDER_FILTER_RAW_LEN is recognized.
        let prefix = format!(
            "{{\"typ\":\"{}\",\"pad\":\"",
            humoco_wot::PROVIDER_FILTER_TYP
        );
        let suffix = "\"}";
        let max_pad_len = humoco_wot::MAX_PROVIDER_FILTER_RAW_LEN - prefix.len() - suffix.len();
        let exact_max = format!("{}{}{}", prefix, "a".repeat(max_pad_len), suffix);
        assert_eq!(exact_max.len(), humoco_wot::MAX_PROVIDER_FILTER_RAW_LEN);
        assert_eq!(
            super::looks_like_provider_filter(exact_max.as_bytes()),
            Some(exact_max.as_str())
        );

        let over_max = format!("{}{}{}", prefix, "a".repeat(max_pad_len + 1), suffix);
        assert_eq!(over_max.len(), humoco_wot::MAX_PROVIDER_FILTER_RAW_LEN + 1);
        assert!(super::looks_like_provider_filter(over_max.as_bytes()).is_none());

        let wrong_typ = br#"{"typ":"other-typ","pad":"ok"}"#;
        assert!(super::looks_like_provider_filter(wrong_typ).is_none());
    }

    #[test]
    fn test_wot_file_envelope_rejects_unknown_fields() {
        // Invariant: WotFileEnvelope must accept valid canonical JSON and reject any unknown field via #[serde(deny_unknown_fields)].
        let valid_json = r#"{"formatVersion":1,"senderDid":"did:key:z1","syncPackage":{"format_version":1,"lists":[]}}"#;
        let parsed = serde_json::from_str::<super::WotFileEnvelope>(valid_json)
            .expect("valid WotFileEnvelope baseline must deserialize");
        assert_eq!(parsed.format_version, 1);

        let bogus_json = r#"{"formatVersion":1,"senderDid":"did:key:z1","syncPackage":{"format_version":1,"lists":[]},"bogus":1}"#;
        let err = serde_json::from_str::<super::WotFileEnvelope>(bogus_json)
            .expect_err("unknown field on WotFileEnvelope must be rejected");
        assert!(
            err.to_string().contains("unknown field"),
            "expected unknown field serde error, got: {}",
            err
        );
    }

    #[test]
    fn test_import_wot_package_rejects_unsupported_envelope_version() {
        // Invariant: import_wot_package_impl must accept format_version=1 and reject any unsupported envelope version.
        let dir = TempDirGuard::new("wot_env_version");
        let pw = "pw-env-ver";
        let mut alice_svc = crate::test_support::setup_test_app(
            &dir.path().join("alice"),
            "Alice",
            ALICE_PHRASE,
            pw,
        );
        alice_svc.unlock_session(pw, 3600).unwrap();
        let alice_state = create_test_state(alice_svc);
        let prov_svc = crate::test_support::setup_test_app(
            &dir.path().join("prov"),
            "Provider",
            BOB_PHRASE,
            pw,
        );
        let prov_did = prov_svc
            .with_wallet(|w| w.get_user_id().to_string())
            .unwrap();

        let (pkg, alice_did) = {
            let mut s = alice_state.service.lock().unwrap();
            let mut reg = alice_state
                .get_or_load_wot_register(&mut s, Some(pw))
                .unwrap();
            alice_state
                .ensure_wot_list_signed(&mut s, &mut reg)
                .unwrap();
            let (pkg, _) = reg
                .prepare_sync_package(None, None, false, humoco_wot::SyncScope::OwnListOnly)
                .unwrap();
            let alice_did = s.with_wallet(|w| w.get_user_id().to_string()).unwrap();
            (pkg, alice_did)
        };

        let seal_for_alice = |version: u8| -> Vec<u8> {
            let env = super::WotFileEnvelope {
                format_version: version,
                sender_did: prov_did.clone(),
                sender_profile: None,
                sync_package: pkg.clone(),
            };
            prov_svc
                .seal_trust_container(
                    &serde_json::to_vec(&env).unwrap(),
                    ContainerConfig::TargetDid(alice_did.clone(), PrivacyMode::TrialDecryption),
                    Some(pw),
                )
                .unwrap()
        };

        let ok_res =
            import_wot_package_impl(seal_for_alice(1), None, Some(pw.to_string()), &alice_state)
                .expect("format_version=1 envelope baseline must import");
        assert_eq!(ok_res.sender_did, prov_did);

        let v2_err =
            import_wot_package_impl(seal_for_alice(2), None, Some(pw.to_string()), &alice_state)
                .expect_err("format_version=2 envelope must be rejected");
        assert_eq!(v2_err.code, "error.storage.unsupportedFutureFormat");
        assert_eq!(
            v2_err.details.get("component").map(String::as_str),
            Some("WotFileEnvelope")
        );
        assert_eq!(v2_err.details.get("found").map(String::as_str), Some("2"));
        assert_eq!(
            v2_err.details.get("maxSupported").map(String::as_str),
            Some("1")
        );

        let v0_err =
            import_wot_package_impl(seal_for_alice(0), None, Some(pw.to_string()), &alice_state)
                .expect_err("format_version=0 envelope must be rejected");
        assert_ne!(v0_err.code, "error.storage.unsupportedFutureFormat");
        assert!(
            v0_err
                .message
                .contains("Unsupported WoT file envelope version: 0"),
            "unexpected error for version 0 envelope: {}",
            v0_err.message
        );
    }

    #[test]
    fn test_wot_service_rejects_invalid_did_fail_closed() {
        // Invariant: Export and provider-management operations must fail closed with Invalid DID on malformed DIDs/prefixes while valid DIDs succeed.
        let dir = TempDirGuard::new("wot_invalid_did");
        let pw = "pw-did-check";
        let mut alice_svc = crate::test_support::setup_test_app(
            &dir.path().join("alice"),
            "Alice",
            ALICE_PHRASE,
            pw,
        );
        alice_svc.unlock_session(pw, 3600).unwrap();
        let alice_state = create_test_state(alice_svc);
        let prov_svc = crate::test_support::setup_test_app(
            &dir.path().join("prov"),
            "Provider",
            BOB_PHRASE,
            pw,
        );
        let prov_did = prov_svc
            .with_wallet(|w| w.get_user_id().to_string())
            .unwrap();

        let charlie_sk = ed25519_dalek::SigningKey::from_bytes(&[33u8; 32]);
        let charlie_did =
            human_money_core::crypto::create_user_id(&charlie_sk.verifying_key()).unwrap();
        let raw_filter = sign_provider_filter_with(
            prov_service_or_ref(&prov_svc),
            "Verband",
            1,
            Utc::now().timestamp().max(0) as u64,
            None,
            &[(humoco_wot::canonicalize_did(&charlie_did).unwrap(), 2)],
        );
        import_wot_package_impl(
            raw_filter.as_bytes().to_vec(),
            None,
            Some(pw.to_string()),
            &alice_state,
        )
        .unwrap();

        // Positive baselines with valid DID
        export_wot_package_impl(
            Some(prov_did.clone()),
            None,
            Some(false),
            Some(pw.to_string()),
            &alice_state,
        )
        .expect("valid recipient DID must export");
        set_wot_provider_trust_impl(prov_did.clone(), 2, Some(pw.to_string()), &alice_state)
            .expect("valid issuer DID must update trust");
        remove_wot_provider_impl(prov_did, Some(pw.to_string()), &alice_state)
            .expect("valid issuer DID must remove provider");

        // Negative cases with malformed DID / prefix
        let exp_err = export_wot_package_impl(
            Some("bad!prefix@did:key:z123".to_string()),
            None,
            Some(false),
            Some(pw.to_string()),
            &alice_state,
        )
        .expect_err("invalid recipient prefix must fail closed");
        assert!(
            exp_err.message.contains("Invalid DID:"),
            "unexpected export error: {}",
            exp_err.message
        );

        let trust_err = set_wot_provider_trust_impl(
            "not-a-did".to_string(),
            2,
            Some(pw.to_string()),
            &alice_state,
        )
        .expect_err("invalid issuer DID in set_wot_provider_trust must fail closed");
        assert!(
            trust_err.message.contains("Invalid DID:"),
            "unexpected set_wot_provider_trust error: {}",
            trust_err.message
        );

        let rem_err =
            remove_wot_provider_impl("not-a-did".to_string(), Some(pw.to_string()), &alice_state)
                .expect_err("invalid issuer DID in remove_wot_provider must fail closed");
        assert!(
            rem_err.message.contains("Invalid DID:"),
            "unexpected remove_wot_provider error: {}",
            rem_err.message
        );
    }

    fn prov_service_or_ref(svc: &AppService) -> &AppService {
        svc
    }

    #[test]
    fn test_evaluate_voucher_trust_preview_warms_cold_wot_cache() {
        // Invariant: evaluate_voucher_trust_preview_impl must reload TrustRegister from disk when cold-cached and resolve provider trust only for certified DIDs.
        let dir = TempDirGuard::new("wot_cold_cache");
        let pw = "pw-cold-cache";
        let mut alice_svc = crate::test_support::setup_test_app(
            &dir.path().join("alice"),
            "Alice",
            ALICE_PHRASE,
            pw,
        );
        alice_svc.unlock_session(pw, 3600).unwrap();
        let alice_state = create_test_state(alice_svc);
        let prov_svc = crate::test_support::setup_test_app(
            &dir.path().join("prov"),
            "Provider",
            BOB_PHRASE,
            pw,
        );
        let prov_did = prov_svc
            .with_wallet(|w| w.get_user_id().to_string())
            .unwrap();

        let charlie_svc = setup_test_app(
            &dir.path().join("charlie"),
            "Charlie",
            crate::test_support::CHARLIE_PHRASE,
            pw,
        );
        let charlie_did = charlie_svc
            .with_wallet(|w| w.get_user_id().to_string())
            .unwrap();
        let can_charlie = crate::state::canonicalize_did(&charlie_did).unwrap();

        let raw_filter = sign_provider_filter_with(
            &prov_svc,
            "Verband",
            1,
            Utc::now().timestamp().max(0) as u64,
            None,
            &[(can_charlie, 3)],
        );
        import_wot_package_impl(
            raw_filter.as_bytes().to_vec(),
            None,
            Some(pw.to_string()),
            &alice_state,
        )
        .unwrap();
        set_wot_provider_trust_impl(prov_did, 3, Some(pw.to_string()), &alice_state).unwrap();

        // Drop in-memory WoT cache to force cold reload from encrypted storage
        {
            let svc = alice_state.service.lock().unwrap();
            alice_state.set_cached_wot_for_service(&svc, None);
        }

        let preview =
            evaluate_voucher_trust_preview_impl(charlie_did, vec![], &alice_state).unwrap();
        assert!(preview.score > 0.0);
        assert_eq!(preview.primary_bridge_name.as_deref(), Some("Verband"));

        let dave_sk = ed25519_dalek::SigningKey::from_bytes(&[88u8; 32]);
        let uncertified_did =
            human_money_core::crypto::create_user_id(&dave_sk.verifying_key()).unwrap();
        let unknown_preview =
            evaluate_voucher_trust_preview_impl(uncertified_did, vec![], &alice_state).unwrap();
        assert_eq!(unknown_preview.score, 0.0);
        assert!(unknown_preview.primary_bridge_name.is_none());
    }

    #[tokio::test]
    async fn test_refresh_wot_provider_aborts_when_removed_concurrently() {
        // Invariant: Deleting a provider while refresh_wot_provider_url_impl is awaiting HTTP MUST abort saving without resurrecting the deleted provider.
        let dir = TempDirGuard::new("wot_concurrent_remove");
        let pw = "pw-concurrent-remove";
        let mut alice_svc = crate::test_support::setup_test_app(
            &dir.path().join("alice"),
            "Alice",
            ALICE_PHRASE,
            pw,
        );
        alice_svc.unlock_session(pw, 3600).unwrap();
        let alice_state = create_test_state(alice_svc);
        let prov_svc = crate::test_support::setup_test_app(
            &dir.path().join("prov"),
            "Provider",
            BOB_PHRASE,
            pw,
        );
        let prov_did = prov_svc
            .with_wallet(|w| w.get_user_id().to_string())
            .unwrap();

        let charlie_sk = ed25519_dalek::SigningKey::from_bytes(&[55u8; 32]);
        let charlie_did =
            human_money_core::crypto::create_user_id(&charlie_sk.verifying_key()).unwrap();
        let can_charlie = humoco_wot::canonicalize_did(&charlie_did).unwrap();

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let source_url = format!(
            "http://127.0.0.1:{}/filter.json",
            listener.local_addr().unwrap().port()
        );
        let now_secs = Utc::now().timestamp().max(0) as u64;
        let filter_v1 = sign_provider_filter_with(
            &prov_svc,
            "Verband",
            1,
            now_secs,
            Some(source_url.clone()),
            &[(can_charlie.clone(), 3)],
        );
        let filter_v2 = sign_provider_filter_with(
            &prov_svc,
            "Verband",
            2,
            now_secs + 1,
            Some(source_url),
            &[(can_charlie, 3)],
        );

        import_wot_package_impl(
            filter_v1.as_bytes().to_vec(),
            None,
            Some(pw.to_string()),
            &alice_state,
        )
        .unwrap();

        let (hit_tx, hit_rx) = tokio::sync::oneshot::channel::<()>();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
        let server = spawn_single_provider_server(listener, filter_v2, hit_tx, release_rx);

        let refresh_fut =
            refresh_wot_provider_url_impl(prov_did.clone(), Some(pw.to_string()), &alice_state);
        tokio::pin!(refresh_fut);
        let mut removed_during_wait = false;
        let refresh_res = tokio::select! {
            res = &mut refresh_fut => res,
            hit = hit_rx => {
                hit.expect("mock server must signal HTTP request arrival");
                remove_wot_provider_impl(prov_did, Some(pw.to_string()), &alice_state).unwrap();
                removed_during_wait = true;
                release_tx.send(()).expect("mock server must accept release signal");
                refresh_fut.await
            }
        };
        assert!(
            removed_during_wait,
            "concurrent deletion branch must execute while HTTP refresh is in flight"
        );
        let err = refresh_res
            .expect_err("Concurrent provider deletion must abort refresh without resurrection");
        assert!(
            err.message.contains("was removed during refresh"),
            "unexpected error: {}",
            err.message
        );
        assert!(get_wot_providers_impl(&alice_state).unwrap().is_empty());
        server.await.expect("mock server task must exit cleanly");
    }

    #[tokio::test]
    async fn test_refresh_wot_provider_updates_version_and_rejects_hijacked_issuer() {
        // Invariant: Valid v2 refresh updates stored provider metadata; a response signed by a different issuer must fail Anti-hijack validation without overwriting v2.
        let dir = TempDirGuard::new("wot_refresh_hijack");
        let pw = "pw-refresh-hijack";
        let mut alice_svc = crate::test_support::setup_test_app(
            &dir.path().join("alice"),
            "Alice",
            ALICE_PHRASE,
            pw,
        );
        alice_svc.unlock_session(pw, 3600).unwrap();
        let alice_state = create_test_state(alice_svc);
        let prov_svc = crate::test_support::setup_test_app(
            &dir.path().join("prov"),
            "Provider",
            BOB_PHRASE,
            pw,
        );
        let rogue_svc = crate::test_support::setup_test_app(
            &dir.path().join("rogue"),
            "Rogue",
            DAVE_PHRASE,
            pw,
        );
        let prov_did = prov_svc
            .with_wallet(|w| w.get_user_id().to_string())
            .unwrap();

        let charlie_sk = ed25519_dalek::SigningKey::from_bytes(&[66u8; 32]);
        let charlie_did =
            human_money_core::crypto::create_user_id(&charlie_sk.verifying_key()).unwrap();
        let can_charlie = humoco_wot::canonicalize_did(&charlie_did).unwrap();

        let listener_ok = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let source_url = format!(
            "http://127.0.0.1:{}/filter.json",
            listener_ok.local_addr().unwrap().port()
        );
        let now_secs = Utc::now().timestamp().max(0) as u64;
        let filter_v1 = sign_provider_filter_with(
            &prov_svc,
            "Verband",
            1,
            now_secs,
            Some(source_url.clone()),
            &[(can_charlie.clone(), 2)],
        );
        let filter_v2 = sign_provider_filter_with(
            &prov_svc,
            "Verband",
            2,
            now_secs + 1,
            Some(source_url.clone()),
            &[(can_charlie.clone(), 3)],
        );
        let rogue_filter = sign_provider_filter_with(
            &rogue_svc,
            "Hijacked",
            99,
            now_secs + 2,
            Some(source_url),
            &[(can_charlie, 3)],
        );

        import_wot_package_impl(
            filter_v1.as_bytes().to_vec(),
            None,
            Some(pw.to_string()),
            &alice_state,
        )
        .unwrap();

        // Positive baseline: valid v2 filter updates stored provider to version 2
        let (hit_tx1, hit_rx1) = tokio::sync::oneshot::channel::<()>();
        let (rel_tx1, rel_rx1) = tokio::sync::oneshot::channel::<()>();
        let srv1 = spawn_single_provider_server(listener_ok, filter_v2, hit_tx1, rel_rx1);
        let fut1 =
            refresh_wot_provider_url_impl(prov_did.clone(), Some(pw.to_string()), &alice_state);
        tokio::pin!(fut1);
        let updated = tokio::select! {
            res = &mut fut1 => res,
            hit = hit_rx1 => {
                hit.unwrap();
                rel_tx1.send(()).unwrap();
                fut1.await
            }
        }
        .expect("valid v2 provider refresh must succeed");
        assert_eq!(updated.version, 2);
        srv1.await.expect("v2 server task must exit cleanly");

        // Negative test: hijacked issuer on same URL is rejected (reuse same port via rogue filter not possible on bound port -> test URL hijack directly by pointing provider source_url to rogue server)
        let listener_rogue = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let rogue_url = format!(
            "http://127.0.0.1:{}/filter.json",
            listener_rogue.local_addr().unwrap().port()
        );
        let filter_v3_pointing_to_rogue =
            sign_provider_filter_with(&prov_svc, "Verband", 3, now_secs + 3, Some(rogue_url), &[]);
        import_wot_package_impl(
            filter_v3_pointing_to_rogue.as_bytes().to_vec(),
            None,
            Some(pw.to_string()),
            &alice_state,
        )
        .unwrap();

        let (hit_tx2, hit_rx2) = tokio::sync::oneshot::channel::<()>();
        let (rel_tx2, rel_rx2) = tokio::sync::oneshot::channel::<()>();
        let srv2 = spawn_single_provider_server(listener_rogue, rogue_filter, hit_tx2, rel_rx2);
        let fut2 = refresh_wot_provider_url_impl(prov_did, Some(pw.to_string()), &alice_state);
        tokio::pin!(fut2);
        let hijack_err = tokio::select! {
            res = &mut fut2 => res,
            hit = hit_rx2 => {
                hit.unwrap();
                rel_tx2.send(()).unwrap();
                fut2.await
            }
        }
        .expect_err("rogue issuer filter must be rejected by Anti-hijack guard");
        assert!(
            hijack_err.message.contains("Anti-hijack violation"),
            "unexpected error: {}",
            hijack_err.message
        );
        assert_eq!(get_wot_providers_impl(&alice_state).unwrap()[0].version, 3);
        srv2.await.expect("rogue server task must exit cleanly");
    }

    #[tokio::test]
    async fn test_refresh_wot_provider_rejects_oversized_response() {
        let dir = TempDirGuard::new("wot_provider_oversized");
        let pw = "pw-oversized";
        let mut alice_svc = crate::test_support::setup_test_app(
            &dir.path().join("alice"),
            "Alice",
            ALICE_PHRASE,
            pw,
        );
        alice_svc.unlock_session(pw, 3600).unwrap();
        let alice_state = create_test_state(alice_svc);

        let prov_svc = crate::test_support::setup_test_app(
            &dir.path().join("prov"),
            "Provider",
            BOB_PHRASE,
            pw,
        );
        let prov_did = prov_svc
            .with_wallet(|w| w.get_user_id().to_string())
            .unwrap();
        let charlie_sk = ed25519_dalek::SigningKey::from_bytes(&[77u8; 32]);
        let charlie_did =
            human_money_core::crypto::create_user_id(&charlie_sk.verifying_key()).unwrap();
        let can_charlie = humoco_wot::canonicalize_did(&charlie_did).unwrap();

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let source_url = format!("http://127.0.0.1:{}/filter.json", port);

        let now_secs = Utc::now().timestamp().max(0) as u64;
        let filter_v1 = sign_provider_filter_with(
            &prov_svc,
            "Verband",
            1,
            now_secs,
            Some(source_url),
            &[(can_charlie, 3)],
        );

        import_wot_package_impl(
            filter_v1.as_bytes().to_vec(),
            None,
            Some(pw.to_string()),
            &alice_state,
        )
        .unwrap();

        let server = spawn_chunked_oversized_server(listener);

        let err = refresh_wot_provider_url_impl(prov_did, Some(pw.to_string()), &alice_state)
            .await
            .expect_err("oversized provider filter response must fail");
        assert_eq!(err.code, "error.sync.responseTooLarge");

        server.await.unwrap();
    }

    #[test]
    fn test_wot_summary_computes_direct_and_extended_network_reach() {
        let dir = TempDirGuard::new("wot_summary_reach");
        let pw = "TestPassword123!";
        let mut alice_svc = crate::test_support::setup_test_app(
            &dir.path().join("alice"),
            "Alice",
            ALICE_PHRASE,
            pw,
        );
        alice_svc.unlock_session(pw, 3600).unwrap();
        let alice_state = create_test_state(alice_svc);
        let alice_did = alice_state
            .service
            .lock()
            .unwrap()
            .with_wallet(|w| w.get_user_id().to_string())
            .unwrap();

        let mut bob_svc =
            crate::test_support::setup_test_app(&dir.path().join("bob"), "Bob", BOB_PHRASE, pw);
        bob_svc.unlock_session(pw, 3600).unwrap();
        let bob_state = create_test_state(bob_svc);
        let bob_did = bob_state
            .service
            .lock()
            .unwrap()
            .with_wallet(|w| w.get_user_id().to_string())
            .unwrap();

        let charlie_sk = ed25519_dalek::SigningKey::from_bytes(&[12u8; 32]);
        let charlie_did =
            human_money_core::crypto::create_user_id(&charlie_sk.verifying_key()).unwrap();
        let dave_sk = ed25519_dalek::SigningKey::from_bytes(&[13u8; 32]);
        let dave_did = human_money_core::crypto::create_user_id(&dave_sk.verifying_key()).unwrap();
        let eve_sk = ed25519_dalek::SigningKey::from_bytes(&[14u8; 32]);
        let eve_did = human_money_core::crypto::create_user_id(&eve_sk.verifying_key()).unwrap();

        {
            let mut s = bob_state.service.lock().unwrap();
            bob_state
                .save_contact(
                    &mut s,
                    make_contact(&charlie_did, "Charlie", 2, 2),
                    Some(pw),
                )
                .unwrap();
            bob_state
                .save_contact(&mut s, make_contact(&dave_did, "Dave", 1, 2), Some(pw))
                .unwrap();
        }
        let bob_pkg = export_wot_package_impl(
            Some(alice_did),
            None,
            None,
            Some(pw.to_string()),
            &bob_state,
        )
        .unwrap();

        {
            let mut s = alice_state.service.lock().unwrap();
            alice_state
                .save_contact(&mut s, make_contact(&bob_did, "Bob", 2, 2), Some(pw))
                .unwrap();
            alice_state
                .save_contact(&mut s, make_contact(&eve_did, "Eve", 0, 0), Some(pw))
                .unwrap();
        }
        import_wot_package_impl(bob_pkg, None, Some(pw.to_string()), &alice_state).unwrap();

        let summary = get_wot_summary_impl(&alice_state).unwrap();
        assert_eq!(summary.rated_contacts_count, 1);
        assert_eq!(summary.verified_humans_count, 1);
        assert_eq!(summary.friends_count, 1);
        assert_eq!(summary.close_confidants_count, 0);
        assert_eq!(summary.acquaintances_count, 0);
        assert_eq!(summary.friends_of_friends_count, 2);
        assert_eq!(summary.further_reachable_count, 0);
        assert_eq!(summary.extended_reachable_count, 2);
        assert_eq!(summary.reachable_network_count, 3);
    }

    #[test]
    fn summary_from_register_splits_hop1_hop2_and_hop3_plus() {
        use humoco_wot::WotSigner;
        let alice_sk = ed25519_dalek::SigningKey::from_bytes(&[21u8; 32]);
        let alice_signer = humoco_wot::Ed25519WotSigner::new(alice_sk).unwrap();
        let bob_sk = ed25519_dalek::SigningKey::from_bytes(&[22u8; 32]);
        let bob_signer = humoco_wot::Ed25519WotSigner::new(bob_sk).unwrap();
        let charlie_sk = ed25519_dalek::SigningKey::from_bytes(&[23u8; 32]);
        let charlie_signer = humoco_wot::Ed25519WotSigner::new(charlie_sk).unwrap();
        let dave_sk = ed25519_dalek::SigningKey::from_bytes(&[24u8; 32]);
        let dave_signer = humoco_wot::Ed25519WotSigner::new(dave_sk).unwrap();
        let erin_sk = ed25519_dalek::SigningKey::from_bytes(&[25u8; 32]);
        let erin_signer = humoco_wot::Ed25519WotSigner::new(erin_sk).unwrap();

        let now = 1_750_000_000u64;
        let policy_3hop = humoco_wot::WotPolicy {
            own_list_max_hops: 3,
            unreciprocated_hops: 3,
            ..humoco_wot::WotPolicy::default()
        };
        let mut bob_reg =
            humoco_wot::TrustRegister::new(bob_signer.did(), policy_3hop.clone()).unwrap();
        bob_reg
            .set_contact_trust(charlie_signer.did(), 2, 3, now)
            .unwrap();
        let bob_list = bob_reg.sign_own_list(&bob_signer, now).unwrap();

        let mut charlie_reg =
            humoco_wot::TrustRegister::new(charlie_signer.did(), policy_3hop.clone()).unwrap();
        charlie_reg
            .set_contact_trust(dave_signer.did(), 2, 3, now)
            .unwrap();
        let charlie_list = charlie_reg.sign_own_list(&charlie_signer, now).unwrap();

        let mut dave_reg =
            humoco_wot::TrustRegister::new(dave_signer.did(), policy_3hop.clone()).unwrap();
        dave_reg
            .set_contact_trust(erin_signer.did(), 1, 3, now)
            .unwrap();
        let dave_list = dave_reg.sign_own_list(&dave_signer, now).unwrap();

        let mut alice_reg =
            humoco_wot::TrustRegister::new(alice_signer.did(), policy_3hop).unwrap();
        alice_reg
            .set_contact_trust(bob_signer.did(), 3, 3, now)
            .unwrap();
        let pkg = humoco_wot::WotSyncPackage {
            format_version: 1,
            lists: vec![bob_list, charlie_list, dave_list],
            server_equivocations: Vec::new(),
            hmnn_server_equivocations: Vec::new(),
        };
        alice_reg.import_sync_package(&pkg, None, now).unwrap();

        let summary = summary_from_register(&alice_reg);
        assert_eq!(summary.rated_contacts_count, 1); // Bob (hop 1)
        assert_eq!(summary.friends_of_friends_count, 1); // Charlie (hop 2)
        assert_eq!(summary.further_reachable_count, 2); // Dave (hop 3) + Erin (hop 4)
        assert_eq!(summary.extended_reachable_count, 3);
        assert_eq!(summary.reachable_network_count, 4);
    }

    #[test]
    fn provider_filter_import_and_list_preserve_description_and_info_url() {
        let dir_guard = crate::services::fs_helpers::TempDirGuard(
            crate::test_support::temp_test_dir("wot_provider_metadata_roundtrip"),
        );
        let pw = "TestPassword123!";
        let seal_svc = crate::test_support::setup_test_app(
            &dir_guard.0.join("seal"),
            "Verband",
            crate::test_support::BOB_PHRASE,
            pw,
        );
        let alice_svc = crate::test_support::setup_test_app(
            &dir_guard.0.join("alice"),
            "Alice",
            crate::test_support::ALICE_PHRASE,
            pw,
        );
        let alice_state = crate::test_support::create_test_state(alice_svc);

        let now = Utc::now().timestamp().max(0) as u64;
        let desc = "Solidarfonds für geprüfte Mitglieder bis 300 Minuto pro Fall.";
        let info = "https://solidarfonds.example/bedingungen";
        let raw_seal = seal_svc
            .with_wallet_and_identity(|_w, id| {
                let signer = crate::state::DidWotSigner::from_identity(id);
                humoco_wot::create_and_sign_provider_filter(
                    &signer,
                    "Solidarfonds Süd",
                    1,
                    now,
                    humoco_wot::ProviderFilterMetadata {
                        source_url: Some("https://solidarfonds.example/seal.json".to_string()),
                        description: Some(desc.to_string()),
                        info_url: Some(info.to_string()),
                    },
                    &[],
                )
                .unwrap()
            })
            .unwrap();

        let import_res = import_wot_package_impl(
            raw_seal.into_bytes(),
            None,
            Some(pw.to_string()),
            &alice_state,
        )
        .unwrap();
        assert!(import_res.is_provider_filter);
        assert_eq!(
            import_res.provider_name.as_deref(),
            Some("Solidarfonds Süd")
        );
        assert_eq!(import_res.provider_description.as_deref(), Some(desc));
        assert_eq!(import_res.provider_info_url.as_deref(), Some(info));

        let providers = get_wot_providers_impl(&alice_state).unwrap();
        assert_eq!(providers.len(), 1);
        assert_eq!(providers[0].description.as_deref(), Some(desc));
        assert_eq!(providers[0].info_url.as_deref(), Some(info));
    }

    #[test]
    fn test_network_atlas_masks_stranger_dids_and_resolves_mutual_contacts() {
        // Invariant: get_wot_network_graph_impl and get_wot_node_details_impl must never expose full stranger DIDs,
        // resolve displayName only for local contacts, and return mutual direct contacts for Ring 1/2 (empty for Ring 3).
        let dir = TempDirGuard::new("wot_network_atlas");
        let pw = "pw-atlas-test";
        let mut alice_svc = crate::test_support::setup_test_app(
            &dir.path().join("alice"),
            "Alice",
            ALICE_PHRASE,
            pw,
        );
        alice_svc.unlock_session(pw, 3600).unwrap();
        let alice_state = create_test_state(alice_svc);
        let alice_did = {
            let s = alice_state.lock_service().unwrap();
            s.with_wallet(|w| w.get_user_id().to_string()).unwrap()
        };
        let alice_can = crate::state::canonicalize_did(&alice_did).unwrap();

        let bob_sk = ed25519_dalek::SigningKey::from_bytes(&[41u8; 32]);
        let clara_sk = ed25519_dalek::SigningKey::from_bytes(&[42u8; 32]);
        let stranger_sk = ed25519_dalek::SigningKey::from_bytes(&[43u8; 32]);
        let r3_sk = ed25519_dalek::SigningKey::from_bytes(&[44u8; 32]);

        let bob_did = humoco_wot::did_from_verifying_key(&bob_sk.verifying_key()).unwrap();
        let clara_did = humoco_wot::did_from_verifying_key(&clara_sk.verifying_key()).unwrap();
        let stranger_did =
            humoco_wot::did_from_verifying_key(&stranger_sk.verifying_key()).unwrap();
        let r3_did = humoco_wot::did_from_verifying_key(&r3_sk.verifying_key()).unwrap();

        let now = 1_760_000_000u64;
        {
            let mut service = alice_state.lock_service().unwrap();
            let mut book = crate::state::load_store_or_default::<
                crate::models::FrontendAddressBook,
            >(&mut service, crate::state::STORE_ADDRESS_BOOK, Some(pw))
            .unwrap();
            book.contacts
                .insert(bob_did.clone(), make_contact(&bob_did, "Bob", 3, 2));
            book.contacts
                .insert(clara_did.clone(), make_contact(&clara_did, "Clara", 2, 2));
            crate::state::save_store(
                &mut service,
                crate::state::STORE_ADDRESS_BOOK,
                &book,
                Some(pw),
            )
            .unwrap();
            alice_state
                .write_cache_slot_for_service(&mut service, |c| &mut c.contacts, Some(book));

            let mut reg =
                humoco_wot::TrustRegister::new(&alice_can, humoco_wot::WotPolicy::default())
                    .unwrap();
            reg.set_contact_trust(&bob_did, 3, 2, now).unwrap();
            reg.set_contact_trust(&clara_did, 2, 2, now).unwrap();

            let bob_signer = humoco_wot::Ed25519WotSigner::new(bob_sk).unwrap();
            let clara_signer = humoco_wot::Ed25519WotSigner::new(clara_sk).unwrap();
            let stranger_signer = humoco_wot::Ed25519WotSigner::new(stranger_sk).unwrap();

            let (_, bob_stored) = humoco_wot::create_and_sign_sd_jwt(
                &bob_signer,
                1,
                now,
                2,
                &[
                    (clara_did.clone(), 2, 2),
                    (stranger_did.clone(), 3, 2),
                ],
            )
            .unwrap();
            let (_, clara_stored) = humoco_wot::create_and_sign_sd_jwt(
                &clara_signer,
                1,
                now,
                2,
                &[(stranger_did.clone(), 2, 2)],
            )
            .unwrap();
            let (_, stranger_stored) = humoco_wot::create_and_sign_sd_jwt(
                &stranger_signer,
                1,
                now,
                2,
                &[(r3_did.clone(), 2, 2)],
            )
            .unwrap();

            reg.raw_list_store.insert(bob_did.clone(), bob_stored);
            reg.raw_list_store.insert(clara_did.clone(), clara_stored);
            reg.raw_list_store
                .insert(stranger_did.clone(), stranger_stored);
            reg.invalidate_graph_cache();
            alice_state
                .save_wot_register(&mut service, &reg, Some(pw))
                .unwrap();
        }

        let graph = get_wot_network_graph_impl(3, Some(false), &alice_state).unwrap();
        assert_eq!(graph.total_reachable, 4);
        assert!(!graph.truncated);
        assert_eq!(graph.nodes.len(), 5);
        for n in &graph.nodes {
            assert!(!n.node_key.contains("did:key:"));
            assert!(!n.short_id.contains("did:key:"));
        }

        let stranger_node = graph.nodes.iter().find(|n| n.distance == 2).unwrap();
        assert!(!stranger_node.is_known_contact);
        assert!(stranger_node.display_name.is_none());

        let r2_details = get_wot_node_details_impl(stranger_node.node_key.clone(), 3, &alice_state)
            .unwrap()
            .unwrap();
        assert_eq!(r2_details.distance, 2);
        assert_eq!(r2_details.mutual_contacts.len(), 2);
        assert_eq!(r2_details.mutual_contacts[0].display_name, "Bob");
        assert_eq!(r2_details.mutual_contacts[1].display_name, "Clara");

        let r3_node = graph.nodes.iter().find(|n| n.distance == 3).unwrap();
        let r3_details = get_wot_node_details_impl(r3_node.node_key.clone(), 3, &alice_state)
            .unwrap()
            .unwrap();
        assert_eq!(r3_details.distance, 3);
        assert!(r3_details.mutual_contacts.is_empty());

        let found_by_name = find_wot_path_impl("bob".to_string(), Some(3), &alice_state).unwrap();
        assert_eq!(found_by_name.len(), 1);
        assert_eq!(found_by_name[0].display_name.as_deref(), Some("Bob"));

        let found_by_stub =
            find_wot_path_impl(stranger_node.short_id.clone(), Some(3), &alice_state).unwrap();
        assert_eq!(found_by_stub.len(), 1);
        assert_eq!(found_by_stub[0].node_key, stranger_node.node_key);
    }

    fn make_test_key_and_did(seed: u8) -> (ed25519_dalek::SigningKey, String) {
        let sk = ed25519_dalek::SigningKey::from_bytes(&[seed; 32]);
        let did = humoco_wot::did_from_verifying_key(&sk.verifying_key()).unwrap();
        (sk, did)
    }

    fn make_test_stored_card(
        did: &str,
        sk: &ed25519_dalek::SigningKey,
        valid_until: u64,
        now: u64,
        items: Vec<(humoco_market::CardItem, u8)>,
    ) -> humoco_market::StoredCard {
        let card = humoco_market::sign_sd_card(
            humoco_market::CardPayloadInput {
                did: did.to_string(),
                v: 1,
                valid_until,
                max_hops: 2,
                ad_count: 0,
                allow_inquiries: false,
                drops: vec![],
            },
            items,
            sk,
        )
        .unwrap();
        humoco_market::StoredCard {
            card_wire: humoco_market::render_wire(&card, 1, humoco_market::WireFilter::Full)
                .unwrap(),
            card,
            hops: 2,
            received_at: now,
        }
    }

    fn seed_atlas_bob_with_cards(
        label: &str,
        bob_sk: ed25519_dalek::SigningKey,
        bob_did: &str,
        hop2_dids: &[String],
        cards: Vec<(String, humoco_market::StoredCard)>,
    ) -> (TempDirGuard, AppState, String) {
        let dir = TempDirGuard::new(label);
        let pw = "pw-atlas-cards";
        let mut alice_svc = crate::test_support::setup_test_app(
            &dir.path().join("alice"),
            "Alice",
            ALICE_PHRASE,
            pw,
        );
        alice_svc.unlock_session(pw, 3600).unwrap();
        let alice_state = create_test_state(alice_svc);
        let alice_did = {
            let s = alice_state.lock_service().unwrap();
            s.with_wallet(|w| w.get_user_id().to_string()).unwrap()
        };
        let alice_can = crate::state::canonicalize_did(&alice_did).unwrap();
        let now = Utc::now().timestamp().max(0) as u64;

        let mut service = alice_state.lock_service().unwrap();
        let mut book = crate::state::load_store_or_default::<crate::models::FrontendAddressBook>(
            &mut service,
            crate::state::STORE_ADDRESS_BOOK,
            Some(pw),
        )
        .unwrap();
        book.contacts
            .insert(bob_did.to_string(), make_contact(bob_did, "Echter Bob", 3, 2));
        crate::state::save_store(&mut service, crate::state::STORE_ADDRESS_BOOK, &book, Some(pw))
            .unwrap();
        alice_state
            .write_cache_slot_for_service(&mut service, |c| &mut c.contacts, Some(book));

        let mut store = humoco_market::CardStore::default();
        for (did, sc) in cards {
            store.cards.insert(did, sc);
        }
        alice_state
            .save_card_store(&mut service, &store, Some(pw))
            .unwrap();

        let mut reg =
            humoco_wot::TrustRegister::new(&alice_can, humoco_wot::WotPolicy::default()).unwrap();
        reg.set_contact_trust(bob_did, 3, 2, now).unwrap();
        let bob_signer = humoco_wot::Ed25519WotSigner::new(bob_sk).unwrap();
        let entries: Vec<(String, u8, u8)> =
            hop2_dids.iter().map(|d| (d.clone(), 2, 2)).collect();
        let (_, bob_stored) =
            humoco_wot::create_and_sign_sd_jwt(&bob_signer, 1, now, 2, &entries).unwrap();
        reg.raw_list_store.insert(bob_did.to_string(), bob_stored);
        reg.invalidate_graph_cache();
        alice_state
            .save_wot_register(&mut service, &reg, Some(pw))
            .unwrap();
        drop(service);
        (dir, alice_state, alice_can)
    }

    #[test]
    fn atlas_prefers_contact_names_over_cards_and_keeps_card_source_honest() {
        let (bob_sk, bob_did) = make_test_key_and_did(11);
        let (card_sk, card_did) = make_test_key_and_did(22);
        let now = Utc::now().timestamp().max(0) as u64;
        let (_dir, alice_state, alice_can) = seed_atlas_bob_with_cards(
            "atlas_cards_ok",
            bob_sk.clone(),
            &bob_did,
            &[card_did.clone()],
            vec![
                (
                    bob_did.clone(),
                    make_test_stored_card(
                        &bob_did,
                        &bob_sk,
                        now + 86_400,
                        now,
                        vec![(
                            humoco_market::CardItem::Name {
                                first_name: Some("Karten Bob".to_string()),
                                last_name: None,
                            },
                            2,
                        )],
                    ),
                ),
                (
                    card_did.clone(),
                    make_test_stored_card(
                        &card_did,
                        &card_sk,
                        now + 86_400,
                        now,
                        vec![(
                            humoco_market::CardItem::Name {
                                first_name: Some("Anna".to_string()),
                                last_name: Some("Weber".to_string()),
                            },
                            2,
                        )],
                    ),
                ),
            ],
        );

        let graph = get_wot_network_graph_impl(2, Some(false), &alice_state).unwrap();
        let bob_key = atlas_node_key(&alice_can, &bob_did);
        let anna_key = atlas_node_key(&alice_can, &card_did);
        let bob_node = graph.nodes.iter().find(|n| n.node_key == bob_key).unwrap();
        assert_eq!(bob_node.display_name.as_deref(), Some("Echter Bob"));
        assert!(bob_node.is_known_contact);
        assert_eq!(
            bob_node.name_source,
            Some(crate::models::FrontendWotNameSource::Contact)
        );

        let anna_node = graph.nodes.iter().find(|n| n.node_key == anna_key).unwrap();
        assert_eq!(anna_node.display_name.as_deref(), Some("Anna Weber"));
        assert!(!anna_node.is_known_contact);
        assert_eq!(
            anna_node.name_source,
            Some(crate::models::FrontendWotNameSource::Card)
        );

        let details = get_wot_node_details_impl(anna_key.clone(), 2, &alice_state)
            .unwrap()
            .unwrap();
        assert_eq!(details.display_name.as_deref(), Some("Anna Weber"));
        assert!(!details.is_known_contact);
        assert_eq!(
            details.name_source,
            Some(crate::models::FrontendWotNameSource::Card)
        );
        assert_eq!(details.path[1].display_name.as_deref(), Some("Anna Weber"));
        assert_eq!(
            details.path[1].name_source,
            Some(crate::models::FrontendWotNameSource::Card)
        );
        assert_eq!(details.mutual_contacts.len(), 1);
        assert_eq!(
            details.mutual_contacts[0].name_source,
            Some(crate::models::FrontendWotNameSource::Contact)
        );

        let hits = find_wot_path_impl("anna".to_string(), Some(2), &alice_state).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].node_key, anna_key);
        assert!(!hits[0].is_known_contact);
        assert_eq!(
            hits[0].name_source,
            Some(crate::models::FrontendWotNameSource::Card)
        );
    }

    #[test]
    fn atlas_ignores_community_expired_empty_and_did_cards() {
        let (bob_sk, bob_did) = make_test_key_and_did(12);
        let (region_sk, region_did) = make_test_key_and_did(33);
        let (expired_sk, expired_did) = make_test_key_and_did(44);
        let (empty_sk, empty_did) = make_test_key_and_did(55);
        let (spoof_sk, spoof_did) = make_test_key_and_did(66);
        let now = Utc::now().timestamp().max(0) as u64;
        let hop2 = vec![
            region_did.clone(),
            expired_did.clone(),
            empty_did.clone(),
            spoof_did.clone(),
        ];
        let (_dir, alice_state, alice_can) = seed_atlas_bob_with_cards(
            "atlas_cards_filtered",
            bob_sk,
            &bob_did,
            &hop2,
            vec![
                (
                    region_did.clone(),
                    make_test_stored_card(
                        &region_did,
                        &region_sk,
                        now + 86_400,
                        now,
                        vec![(humoco_market::CardItem::Community("Berlin".to_string()), 2)],
                    ),
                ),
                (
                    expired_did.clone(),
                    make_test_stored_card(
                        &expired_did,
                        &expired_sk,
                        now.saturating_sub(60),
                        now,
                        vec![(
                            humoco_market::CardItem::Organization("Abgelaufen".to_string()),
                            2,
                        )],
                    ),
                ),
                (
                    empty_did.clone(),
                    make_test_stored_card(&empty_did, &empty_sk, now + 86_400, now, vec![]),
                ),
                (
                    spoof_did.clone(),
                    make_test_stored_card(
                        &spoof_did,
                        &spoof_sk,
                        now + 86_400,
                        now,
                        vec![(
                            humoco_market::CardItem::Name {
                                first_name: Some("did:key:fake".to_string()),
                                last_name: None,
                            },
                            2,
                        )],
                    ),
                ),
            ],
        );

        let graph = get_wot_network_graph_impl(2, Some(false), &alice_state).unwrap();
        for ignored_did in &hop2 {
            let key = atlas_node_key(&alice_can, ignored_did);
            let n = graph.nodes.iter().find(|n| n.node_key == key).unwrap();
            assert!(n.display_name.is_none());
            assert!(!n.is_known_contact);
            assert!(n.name_source.is_none());
        }
    }
}
