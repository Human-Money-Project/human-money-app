use std::collections::{BTreeMap, HashMap, HashSet};

use human_money_core::humoco_proto::{
    decode_hex_fixed,
    manifest::{AnchorManifest, ServerEntry},
    quarter_of_timestamp_ms, retention_covers,
};

use crate::{
    models::FrontendError,
    services::common::{get_wallet_master_seed, normalize_sync_url},
    settings::{
        lock_admin_trust_override, InternalLifecycleState, LockAdminTrustOverride, SecurityPolicy,
    },
    sync_client::{FrontendLockServerProbeResult, LockTicketAuth},
    AppState,
};

pub(crate) fn get_seal_sync_status_impl(state: &AppState) -> Result<String, FrontendError> {
    let service = state.authorize_and_lock(crate::state::RequiredAccess::Unlocked, None)?;
    let status = service
        .get_seal_sync_status()
        .map_err(FrontendError::from)?;
    let status_str = match status {
        human_money_core::models::seal::SyncStatus::PendingUpload => "PendingUpload",
        human_money_core::models::seal::SyncStatus::Synced => "Synced",
    };
    Ok(status_str.to_string())
}

#[derive(Clone, Debug)]
pub(crate) struct KnownSyncSource {
    pub write_url: String,
    pub read_url: String,
    pub admin_pub: String,
    pub source: &'static str, // "own" | "circle" | "public"
    pub priority: u8,         // 0 = own, 1 = circle, 2 = public
    pub is_starter_sync: bool,
}

pub(super) fn is_policy_starter_sync(
    policy: &SecurityPolicy,
    admin_pub: &str,
    write_url: &str,
) -> bool {
    policy.public_syncs.iter().any(|s| {
        s.is_starter_sync && matches_sync_endpoint(&s.drop_pub, &s.write_url, admin_pub, write_url)
    })
}

fn upsert_known_sync_source(
    by_url: &mut BTreeMap<String, KnownSyncSource>,
    candidate: KnownSyncSource,
) {
    let norm = normalize_sync_url(&candidate.write_url);
    if norm.is_empty() {
        return;
    }
    if let Some(existing) = by_url.get_mut(&norm) {
        existing.is_starter_sync |= candidate.is_starter_sync;
        if existing.admin_pub.is_empty() && !candidate.admin_pub.is_empty() {
            existing.admin_pub = candidate.admin_pub;
        }
        return;
    }
    by_url.insert(norm, candidate);
}

pub(crate) fn collect_known_sync_sources(
    state: &AppState,
    service: &mut human_money_core::app_service::AppService,
    policy: &SecurityPolicy,
    password: Option<&str>,
) -> Vec<KnownSyncSource> {
    let mut by_url: BTreeMap<String, KnownSyncSource> = BTreeMap::new();
    let disabled_set: HashSet<String> = policy
        .disabled_sync_urls
        .iter()
        .map(|u| normalize_sync_url(u))
        .filter(|u| !u.is_empty())
        .collect();

    if let Ok(Some(desc)) = state.get_or_load_own_sync_descriptor(service, password) {
        let own_sunset = state
            .get_or_load_own_sync_sunset_at(service, password)
            .ok()
            .flatten();
        if own_sunset.is_none() {
            upsert_known_sync_source(
                &mut by_url,
                KnownSyncSource {
                    write_url: desc.write_url.trim().to_string(),
                    read_url: desc.read_url.trim().to_string(),
                    admin_pub: desc.drop_pub.trim().to_ascii_lowercase(),
                    source: "own",
                    priority: 0,
                    is_starter_sync: false,
                },
            );
        }
    }

    for d in &policy.market_selected_syncs {
        let nw = normalize_sync_url(&d.write_url);
        let nr = normalize_sync_url(&d.read_url);
        if crate::services::sync_endpoints::is_endpoint_revoked(&d.status)
            || crate::services::sync_endpoints::is_endpoint_deprecating(&d.status)
            || (!nw.is_empty() && disabled_set.contains(&nw))
            || (!nr.is_empty() && disabled_set.contains(&nr))
        {
            continue;
        }
        let (source, priority) = if d.slot_id.is_some() {
            ("public", 2)
        } else {
            ("circle", 1)
        };
        upsert_known_sync_source(
            &mut by_url,
            KnownSyncSource {
                write_url: d.write_url.trim().to_string(),
                read_url: d.read_url.trim().to_string(),
                admin_pub: d.drop_pub.trim().to_ascii_lowercase(),
                source,
                priority,
                is_starter_sync: false,
            },
        );
    }

    for s in &policy.public_syncs {
        let nw = normalize_sync_url(&s.write_url);
        let nr = normalize_sync_url(&s.read_url);
        if !s.enabled
            || crate::services::sync_endpoints::is_endpoint_revoked(&s.status)
            || crate::services::sync_endpoints::is_endpoint_deprecating(&s.status)
            || (!nw.is_empty() && disabled_set.contains(&nw))
            || (!nr.is_empty() && disabled_set.contains(&nr))
        {
            continue;
        }
        upsert_known_sync_source(
            &mut by_url,
            KnownSyncSource {
                write_url: s.write_url.trim().to_string(),
                read_url: s.read_url.trim().to_string(),
                admin_pub: s.drop_pub.trim().to_ascii_lowercase(),
                source: "public",
                priority: 2,
                is_starter_sync: s.is_starter_sync,
            },
        );
    }

    let mut list: Vec<KnownSyncSource> = by_url.into_values().collect();
    for src in &mut list {
        if !src.is_starter_sync && is_policy_starter_sync(policy, &src.admin_pub, &src.write_url) {
            src.is_starter_sync = true;
        }
    }
    list.sort_by(|a, b| {
        a.priority
            .cmp(&b.priority)
            .then(a.write_url.cmp(&b.write_url))
    });
    list
}

/// Matches a stored sync endpoint against a probed server.
/// When both public keys are non-empty, requires exact case-insensitive pubkey equality;
/// URL fallback is permitted ONLY when at least one public key is empty.
pub(crate) fn matches_sync_endpoint(
    stored_pub: &str,
    stored_url: &str,
    probe_admin: &str,
    probe_url: &str,
) -> bool {
    let sp = stored_pub.trim();
    let pa = probe_admin.trim();
    if !sp.is_empty() && !pa.is_empty() {
        return sp.eq_ignore_ascii_case(pa);
    }
    let su = normalize_sync_url(stored_url);
    let pu = normalize_sync_url(probe_url);
    !su.is_empty() && su == pu
}

pub(super) fn has_usable_ticket_auth(
    state: &AppState,
    service: &mut human_money_core::app_service::AppService,
    policy: &SecurityPolicy,
    probe: &FrontendLockServerProbeResult,
    password: Option<&str>,
) -> Result<bool, FrontendError> {
    if let Some(desc) = state.get_or_load_own_sync_descriptor(service, password)? {
        if matches_sync_endpoint(
            &desc.drop_pub,
            &desc.write_url,
            &probe.admin_pub,
            &probe.write_url,
        ) {
            return Ok(true);
        }
    }

    for d in &policy.market_selected_syncs {
        if d.slot_id.is_some() {
            continue;
        }
        let d_drop_lower = d.drop_pub.trim().to_ascii_lowercase();
        if matches_sync_endpoint(
            &d_drop_lower,
            &d.write_url,
            &probe.admin_pub,
            &probe.write_url,
        ) && humoco_market::parse_ed25519_pubkey_hex64(&d_drop_lower).is_ok()
        {
            return Ok(true);
        }
    }

    let has_public = policy
        .public_syncs
        .iter()
        .filter(|s| s.enabled && s.status != "revoked")
        .any(|s| {
            matches_sync_endpoint(
                &s.drop_pub,
                &s.write_url,
                &probe.admin_pub,
                &probe.write_url,
            )
        })
        || policy
            .market_selected_syncs
            .iter()
            .filter(|d| d.slot_id.is_some())
            .any(|d| {
                matches_sync_endpoint(
                    &d.drop_pub,
                    &d.write_url,
                    &probe.admin_pub,
                    &probe.write_url,
                )
            });
    if has_public {
        return Ok(true);
    }

    Ok(probe.allow_pow_tickets
        && probe.ticket_pow_bits <= human_money_core::humoco_proto::crypto::MAX_LOCK_POW_BITS)
}

pub(crate) fn resolve_ticket_auth_for_server(
    service: &mut human_money_core::app_service::AppService,
    policy: &SecurityPolicy,
    probe: &FrontendLockServerProbeResult,
    password: Option<&str>,
) -> Result<Option<LockTicketAuth>, FrontendError> {
    let master_seed = get_wallet_master_seed(service, password)?;

    // 1. Own Sync Admin -> Direct signature with admin_sk
    if let Some(admin) =
        crate::services::sync_engine::admin::load_stored_sync_admin_opt(service, password)?
    {
        if matches_sync_endpoint(
            &admin.descriptor.drop_pub,
            &admin.descriptor.write_url,
            &probe.admin_pub,
            &probe.write_url,
        ) {
            let (admin_sk, _, _) =
                humoco_market::derive_drop_admin_keypair(&master_seed, admin.sync_index);
            return Ok(Some(LockTicketAuth::Direct(admin_sk)));
        }
    }

    // 2. Circle / Peer Sync (`market_selected_syncs` without slot_id) -> Stealth key `P`
    for d in &policy.market_selected_syncs {
        if d.slot_id.is_some() {
            continue;
        }
        let d_drop_lower = d.drop_pub.trim().to_ascii_lowercase();
        if matches_sync_endpoint(
            &d_drop_lower,
            &d.write_url,
            &probe.admin_pub,
            &probe.write_url,
        ) && humoco_market::parse_ed25519_pubkey_hex64(&d_drop_lower).is_ok()
        {
            let wallet_ed_sk = service
                .with_wallet_and_identity(|_, id| id.signing_key.clone())
                .map_err(FrontendError::from)?;
            return Ok(Some(LockTicketAuth::Stealth {
                wallet_ed_sk,
                drop_pub_hex: d_drop_lower,
            }));
        }
    }

    // 3. Registered Public Sync -> Direct signature with deterministic `R_sk`
    let resolve_drop_pub = |raw_drop_pub: &str| {
        let trimmed = raw_drop_pub.trim();
        if trimmed.is_empty() {
            probe.admin_pub.clone()
        } else {
            trimmed.to_string()
        }
    };
    let public_match_drop_pub = policy
        .public_syncs
        .iter()
        .filter(|s| s.enabled && s.status != "revoked")
        .find(|s| {
            matches_sync_endpoint(
                &s.drop_pub,
                &s.write_url,
                &probe.admin_pub,
                &probe.write_url,
            )
        })
        .map(|s| resolve_drop_pub(&s.drop_pub))
        .or_else(|| {
            policy
                .market_selected_syncs
                .iter()
                .filter(|d| d.slot_id.is_some())
                .find(|d| {
                    matches_sync_endpoint(
                        &d.drop_pub,
                        &d.write_url,
                        &probe.admin_pub,
                        &probe.write_url,
                    )
                })
                .map(|d| resolve_drop_pub(&d.drop_pub))
        });

    if let Some(drop_pub) = public_match_drop_pub {
        let (r_sk, _, _) = humoco_market::derive_public_drop_keypair(&master_seed, &drop_pub)
            .map_err(|e| FrontendError::from(e.to_string()))?;
        return Ok(Some(LockTicketAuth::Direct(r_sk)));
    }

    // 4. Open PoW fallback ONLY when server advertises `allow_pow_tickets = true` within auto-PoW budget
    if probe.allow_pow_tickets
        && probe.ticket_pow_bits <= human_money_core::humoco_proto::crypto::MAX_LOCK_POW_BITS
    {
        return Ok(Some(LockTicketAuth::Pow {
            pow_bits: probe.ticket_pow_bits,
        }));
    }

    Ok(None)
}

pub(super) fn required_retention_quarter(deletable_ms: u64) -> Result<u16, FrontendError> {
    let mut q = quarter_of_timestamp_ms(deletable_ms).ok_or_else(|| {
        FrontendError::from("Voucher deletable_at timestamp is out of quarter range".to_string())
    })?;
    while !retention_covers(deletable_ms, q) {
        q = q.checked_add(1).ok_or_else(|| {
            FrontendError::from("Required retention quarter overflow".to_string())
        })?;
    }
    Ok(q)
}

pub(super) fn estimate_deletable_ms(
    now_secs: u64,
    standard_toml: Option<&str>,
    validity_duration: Option<&str>,
) -> u64 {
    let now_dt =
        chrono::DateTime::from_timestamp(now_secs as i64, 0).unwrap_or_else(chrono::Utc::now);
    let fallback_ms = now_secs.saturating_add(365 * 86_400).saturating_mul(1000);
    let Some(toml) = standard_toml.map(str::trim).filter(|s| !s.is_empty()) else {
        return fallback_ms;
    };
    let Ok((std_def, _)) =
        human_money_core::models::voucher_standard_definition::VoucherStandardDefinition::from_toml(
            toml,
        )
    else {
        return fallback_ms;
    };
    let dur_str = validity_duration
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            std_def
                .mutable
                .app_config
                .default_validity_duration
                .as_deref()
                .filter(|s| !s.is_empty())
        })
        .or_else(|| {
            let min_dur = std_def
                .immutable
                .issuance
                .issuance_minimum_validity_duration
                .trim();
            (!min_dur.is_empty()).then_some(min_dur)
        })
        .or_else(|| {
            std_def
                .immutable
                .issuance
                .validity_duration_range
                .get(1)
                .or_else(|| std_def.immutable.issuance.validity_duration_range.first())
                .map(String::as_str)
                .filter(|s| !s.is_empty())
        })
        .unwrap_or("P1Y");
    let mut valid_until_dt =
        human_money_core::services::utils::add_iso8601_duration(now_dt, dur_str)
            .unwrap_or_else(|_| now_dt + chrono::Duration::days(365));
    if let Some(round_up) = std_def
        .immutable
        .issuance
        .round_up_validity_to
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if let Ok(rounded) =
            human_money_core::services::utils::round_up_date(valid_until_dt, round_up)
        {
            valid_until_dt = rounded;
        }
    }
    let retention = if std_def.immutable.features.test_only {
        human_money_core::DEFAULT_TEST_L2_HISTORY_RETENTION
    } else {
        human_money_core::DEFAULT_L2_HISTORY_RETENTION
    };
    let deletable_dt =
        human_money_core::services::utils::add_iso8601_duration(valid_until_dt, retention)
            .unwrap_or(valid_until_dt);
    u64::try_from(deletable_dt.timestamp_millis().max(0)).unwrap_or(fallback_ms)
}

/// Lock-server default selection priority (`N = 1`):
/// prefer neutral regional/public club servers (0) -> circle servers (1) -> own private server (2).
pub(crate) fn lock_selection_priority(source: &str) -> u8 {
    match source {
        "public" => 0,
        "circle" => 1,
        _ => 2,
    }
}

pub(super) fn is_probe_draining_or_revoked(
    probe: &FrontendLockServerProbeResult,
    policy: &SecurityPolicy,
    own_desc_opt: Option<&humoco_market::DropDescriptor>,
    own_sunset_opt: Option<u64>,
) -> bool {
    if probe.sunset_at.is_some() {
        return true;
    }
    if own_sunset_opt.is_some()
        && own_desc_opt.is_some_and(|d| {
            matches_sync_endpoint(
                &d.drop_pub,
                &d.write_url,
                &probe.admin_pub,
                &probe.write_url,
            )
        })
    {
        return true;
    }
    if policy.market_selected_syncs.iter().any(|d| {
        (crate::services::sync_endpoints::is_endpoint_deprecating(&d.status)
            || crate::services::sync_endpoints::is_endpoint_revoked(&d.status))
            && matches_sync_endpoint(
                &d.drop_pub,
                &d.write_url,
                &probe.admin_pub,
                &probe.write_url,
            )
    }) {
        return true;
    }
    policy.public_syncs.iter().any(|ps| {
        (crate::services::sync_endpoints::is_endpoint_deprecating(&ps.status)
            || crate::services::sync_endpoints::is_endpoint_revoked(&ps.status))
            && matches_sync_endpoint(
                &ps.drop_pub,
                &ps.write_url,
                &probe.admin_pub,
                &probe.write_url,
            )
    })
}

pub(super) fn resolve_probe_priority(
    best_prio_by_url: &HashMap<String, u8>,
    best_prio_by_admin: &HashMap<String, u8>,
    probe: &FrontendLockServerProbeResult,
    trust_override: LockAdminTrustOverride,
) -> Option<u8> {
    best_prio_by_url
        .get(&normalize_sync_url(&probe.write_url))
        .copied()
        .or_else(|| {
            best_prio_by_admin
                .get(&probe.admin_pub.trim().to_ascii_lowercase())
                .copied()
        })
        .or_else(|| (trust_override == LockAdminTrustOverride::ExplicitlyTrusted).then_some(1))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn select_expected_candidates_from_lifecycle(
    state: &AppState,
    service: &mut human_money_core::app_service::AppService,
    policy: &SecurityPolicy,
    lifecycle: &InternalLifecycleState,
    offenders: &humoco_wot::ServerOffenderList,
    sources: &[KnownSyncSource],
    req_quarter: u16,
    allow_cached_offline: bool,
    password: Option<&str>,
) -> Result<Vec<(ServerEntry, FrontendLockServerProbeResult)>, FrontendError> {
    let own_desc_opt = state.get_or_load_own_sync_descriptor(service, password)?;
    let own_sunset_opt = state
        .get_or_load_own_sync_sunset_at(service, password)
        .ok()
        .flatten();
    let mut best_prio_by_url: HashMap<String, u8> = HashMap::new();
    let mut best_prio_by_admin: HashMap<String, u8> = HashMap::new();
    for s in sources {
        let p = lock_selection_priority(s.source);
        best_prio_by_url
            .entry(normalize_sync_url(&s.write_url))
            .and_modify(|cur| *cur = (*cur).min(p))
            .or_insert(p);
        if !s.admin_pub.is_empty() {
            best_prio_by_admin
                .entry(s.admin_pub.clone())
                .and_modify(|cur| *cur = (*cur).min(p))
                .or_insert(p);
        }
    }

    let mut entries: Vec<(u8, u64, ServerEntry, FrontendLockServerProbeResult)> = Vec::new();
    for probe in lifecycle.l2_probe_cache.values() {
        let trust_override = lock_admin_trust_override(policy, &probe.admin_pub);
        let probe_usable = if allow_cached_offline {
            (probe.passed && probe.delegation_valid) || probe.is_cached_offline_eligible()
        } else {
            probe.passed && probe.delegation_valid
        };
        if is_probe_draining_or_revoked(probe, policy, own_desc_opt.as_ref(), own_sunset_opt)
            || !probe_usable
            || probe.max_retention_quarter < req_quarter
            || trust_override == LockAdminTrustOverride::ExplicitlyDistrusted
        {
            continue;
        }
        let Ok(lock_pub) = decode_hex_fixed::<32>(&probe.lock_pub) else {
            continue;
        };
        let Ok(admin_pub) = decode_hex_fixed::<32>(&probe.admin_pub) else {
            continue;
        };
        if crate::l2_lifecycle::is_server_key_revoked(offenders, &lock_pub, Some(&admin_pub)) {
            continue;
        }
        if !has_usable_ticket_auth(state, service, policy, probe, password)? {
            continue;
        }
        let Some(prio) = resolve_probe_priority(
            &best_prio_by_url,
            &best_prio_by_admin,
            probe,
            trust_override,
        ) else {
            continue;
        };
        let Some(srv) = probe.to_server_entry() else {
            continue;
        };
        entries.push((prio, probe.latency_ms, srv, probe.clone()));
    }

    entries.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then(a.1.cmp(&b.1))
            .then_with(|| a.2.lock_pub.cmp(&b.2.lock_pub))
    });
    let selected: Vec<(ServerEntry, FrontendLockServerProbeResult)> = entries
        .into_iter()
        .map(|(_, _, srv, probe)| (srv, probe))
        .collect();
    Ok(selected)
}

pub(crate) const SERIES_BUCKET_REUSE_THRESHOLD_PCT: u32 = 80;
pub(crate) const DEFAULT_SERIES_BUCKET_ENTRY_CAP: u32 = 1024;

/// Searches for a healthy, live-verified unbound creator-owned series anchor eligible for
/// Online-Reuse-First (<80% entry cap, not marked 507 full, all active servers healthy & trusted).
/// Never reuses a single-voucher bound anchor (`bound_root_slot.is_some()`). When
/// `required_lock_pubs` is `Some`, requires exact `lock_pub` set equality.
#[allow(clippy::too_many_arguments)]
/// Checks whether `anchor_hex` has a manifest and at least one unbound genesis ticket covering
/// every manifest server (a complete, unused series anchor rather than a partial/bound single anchor).
pub(crate) fn has_complete_unbound_series_tickets(
    wallet: &human_money_core::Wallet,
    anchor_hex: &str,
) -> bool {
    let Some(manifest) = wallet.profile.l2_anchor_manifests.get(anchor_hex) else {
        return false;
    };
    wallet
        .profile
        .l2_genesis_tickets
        .get(anchor_hex)
        .is_some_and(|tickets| {
            !tickets.is_empty()
                && tickets.iter().all(|t| t.bound_root_slot.is_none())
                && tickets
                    .iter()
                    .any(|t| t.lock_pub == manifest.server.lock_pub)
        })
}

fn is_manifest_server_draining_or_revoked(
    server: &ServerEntry,
    lifecycle: &InternalLifecycleState,
    policy: &SecurityPolicy,
    own_admin: Option<&crate::state::StoredSyncAdmin>,
) -> bool {
    let lock_hex = hex::encode(server.lock_pub);
    let admin_hex = hex::encode(server.admin_pub);
    if let Some(probe) = lifecycle.l2_probe_cache.get(&lock_hex) {
        if probe.sunset_at.is_some() {
            return true;
        }
    }
    if lifecycle.l2_probe_cache.values().any(|p| {
        p.sunset_at.is_some()
            && matches_sync_endpoint(&p.admin_pub, &p.write_url, &admin_hex, &server.write_url)
    }) {
        return true;
    }
    if let Some(adm) = own_admin {
        if adm.revocation.is_some()
            && matches_sync_endpoint(
                &adm.descriptor.drop_pub,
                &adm.descriptor.write_url,
                &admin_hex,
                &server.write_url,
            )
        {
            return true;
        }
    }
    if policy.market_selected_syncs.iter().any(|d| {
        (crate::services::sync_endpoints::is_endpoint_deprecating(&d.status)
            || crate::services::sync_endpoints::is_endpoint_revoked(&d.status))
            && matches_sync_endpoint(&d.drop_pub, &d.write_url, &admin_hex, &server.write_url)
    }) {
        return true;
    }
    policy.public_syncs.iter().any(|ps| {
        (crate::services::sync_endpoints::is_endpoint_deprecating(&ps.status)
            || crate::services::sync_endpoints::is_endpoint_revoked(&ps.status))
            && matches_sync_endpoint(&ps.drop_pub, &ps.write_url, &admin_hex, &server.write_url)
    })
}

#[allow(clippy::too_many_arguments)]
pub(super) fn find_reusable_online_series_anchor(
    service: &mut human_money_core::app_service::AppService,
    policy: &SecurityPolicy,
    lifecycle: &InternalLifecycleState,
    offenders: &humoco_wot::ServerOffenderList,
    deletable_ms: u64,
    required_lock_pub: Option<[u8; 32]>,
    password: Option<&str>,
) -> Option<([u8; 32], AnchorManifest)> {
    let l2_lc = crate::l2_lifecycle::load_lifecycle_state(service, password).unwrap_or_default();
    let own_admin =
        crate::services::sync_engine::admin::load_stored_sync_admin_opt(service, password)
            .ok()
            .flatten();
    service
        .with_wallet(|w| {
            let mut best: Option<(u64, [u8; 32], AnchorManifest)> = None;
            for (aid_hex, manifest) in &w.profile.l2_anchor_manifests {
                if !w.profile.l2_anchor_nonces.contains_key(aid_hex)
                    || !retention_covers(deletable_ms, manifest.retain_until_quarter)
                    || l2_lc.full_series_anchors.contains(aid_hex)
                {
                    continue;
                }
                if let Some(chosen) = required_lock_pub {
                    if manifest.server.lock_pub != chosen {
                        continue;
                    }
                }
                let Ok(aid) = decode_hex_fixed::<32>(aid_hex) else {
                    continue;
                };
                if manifest.verify_anchor_id(&aid).is_err() {
                    continue;
                }
                if !has_complete_unbound_series_tickets(w, aid_hex) {
                    continue;
                }
                let s = &manifest.server;
                if is_manifest_server_draining_or_revoked(s, lifecycle, policy, own_admin.as_ref())
                {
                    continue;
                }
                let admin_hex = hex::encode(s.admin_pub);
                let lock_hex = hex::encode(s.lock_pub);
                if lock_admin_trust_override(policy, &admin_hex)
                    == LockAdminTrustOverride::ExplicitlyDistrusted
                    || crate::l2_lifecycle::is_server_key_revoked(
                        offenders,
                        &s.lock_pub,
                        Some(&s.admin_pub),
                    )
                {
                    continue;
                }
                let Some(probe) = lifecycle.l2_probe_cache.get(&lock_hex) else {
                    continue;
                };
                if !(probe.passed
                    && probe.delegation_valid
                    && probe.max_retention_quarter >= manifest.retain_until_quarter)
                {
                    continue;
                }
                let cap = probe
                    .max_entries_per_bucket
                    .filter(|c| *c > 0)
                    .unwrap_or(DEFAULT_SERIES_BUCKET_ENTRY_CAP);
                let used = l2_lc
                    .series_anchor_entries_used
                    .get(aid_hex)
                    .copied()
                    .unwrap_or(0);
                let reuse_limit = (cap.saturating_mul(SERIES_BUCKET_REUSE_THRESHOLD_PCT)) / 100;
                if used >= reuse_limit {
                    continue;
                }
                if best
                    .as_ref()
                    .is_none_or(|(ts, _, _)| manifest.issued_at_ms > *ts)
                {
                    best = Some((manifest.issued_at_ms, aid, manifest.clone()));
                }
            }
            best.map(|(_, aid, m)| (aid, m))
        })
        .ok()
        .flatten()
}

pub(super) fn find_reusable_offline_anchor(
    service: &mut human_money_core::app_service::AppService,
    policy: &SecurityPolicy,
    lifecycle: &InternalLifecycleState,
    offenders: &humoco_wot::ServerOffenderList,
    deletable_ms: u64,
    required_lock_pub: Option<[u8; 32]>,
    password: Option<&str>,
) -> Option<([u8; 32], AnchorManifest)> {
    let l2_lc = crate::l2_lifecycle::load_lifecycle_state(service, password).unwrap_or_default();
    let own_admin =
        crate::services::sync_engine::admin::load_stored_sync_admin_opt(service, password)
            .ok()
            .flatten();
    service
        .with_wallet(|w| {
            let mut best: Option<(u64, [u8; 32], AnchorManifest)> = None;
            for (aid_hex, manifest) in &w.profile.l2_anchor_manifests {
                if !w.profile.l2_anchor_nonces.contains_key(aid_hex)
                    || !retention_covers(deletable_ms, manifest.retain_until_quarter)
                    || l2_lc.full_series_anchors.contains(aid_hex)
                {
                    continue;
                }
                // Only reuse complete unbound series anchors (F06).
                if !has_complete_unbound_series_tickets(w, aid_hex) {
                    continue;
                }
                if let Some(chosen) = required_lock_pub {
                    if manifest.server.lock_pub != chosen {
                        continue;
                    }
                }
                let Ok(aid) = decode_hex_fixed::<32>(aid_hex) else {
                    continue;
                };
                if manifest.verify_anchor_id(&aid).is_err() {
                    continue;
                }
                let s = &manifest.server;
                let server_ok = !is_manifest_server_draining_or_revoked(
                    s,
                    lifecycle,
                    policy,
                    own_admin.as_ref(),
                ) && lock_admin_trust_override(policy, &hex::encode(s.admin_pub))
                    != LockAdminTrustOverride::ExplicitlyDistrusted
                    && !crate::l2_lifecycle::is_server_key_revoked(
                        offenders,
                        &s.lock_pub,
                        Some(&s.admin_pub),
                    );
                if server_ok
                    && best
                        .as_ref()
                        .is_none_or(|(ts, _, _)| manifest.issued_at_ms > *ts)
                {
                    best = Some((manifest.issued_at_ms, aid, manifest.clone()));
                }
            }
            best.map(|(_, aid, m)| (aid, m))
        })
        .ok()
        .flatten()
}
