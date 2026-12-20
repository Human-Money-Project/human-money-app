use super::anchor::*;
use super::sources::*;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::Duration;

use human_money_core::humoco_proto::decode_hex_fixed;

use crate::{
    models::{FrontendError, FrontendLockProtectionOverviewDto, FrontendLockServerItemDto},
    services::common::{normalize_sync_url, upsert_verified_lock_probe},
    settings::{
        lock_admin_trust_override, InternalLifecycleState, LockAdminTrustOverride, SecurityPolicy,
    },
    sync_client::{self, FrontendLockServerProbeResult},
    AppState,
};

fn is_offender_hex(
    offenders: &humoco_wot::ServerOffenderList,
    lock_hex: &str,
    admin_hex: &str,
) -> bool {
    let lock_pk = decode_hex_fixed::<32>(lock_hex).ok();
    let admin_pk = decode_hex_fixed::<32>(admin_hex).ok();
    match (lock_pk, admin_pk) {
        (Some(lpk), apk) => {
            crate::l2_lifecycle::is_server_key_revoked(offenders, &lpk, apk.as_ref())
        }
        (None, Some(apk)) => offenders.is_admin_pub_revoked(&apk),
        (None, None) => false,
    }
}

fn item_status_from_probe(p: &FrontendLockServerProbeResult, revoked: bool) -> String {
    if revoked {
        "unverified".to_string()
    } else if p.passed && p.delegation_valid {
        "ok".to_string()
    } else if p
        .error
        .as_deref()
        .is_some_and(|e| e.to_ascii_lowercase().contains("not enabled"))
    {
        "no_lock".to_string()
    } else if p.is_cached_offline_eligible() {
        "cached_offline".to_string()
    } else if p.lock_pub.trim().is_empty() {
        "unreachable".to_string()
    } else {
        "unverified".to_string()
    }
}

fn revoked_server_error(revoked: bool, probe_error: Option<&String>) -> Option<String> {
    probe_error.cloned().or_else(|| {
        revoked.then(|| {
            "Server key or operator key is permanently revoked on ServerOffenderList".to_string()
        })
    })
}

fn should_replace_probe(
    existing: &FrontendLockServerProbeResult,
    candidate: &FrontendLockServerProbeResult,
) -> bool {
    let existing_rank = (
        existing.probed_at_secs,
        existing.passed && existing.delegation_valid,
    );
    let candidate_rank = (
        candidate.probed_at_secs,
        candidate.passed && candidate.delegation_valid,
    );
    candidate_rank > existing_rank
}

fn collect_overview_servers(
    sources: &[KnownSyncSource],
    lifecycle: &InternalLifecycleState,
    policy: &SecurityPolicy,
    offenders: &humoco_wot::ServerOffenderList,
    own_desc_opt: Option<&humoco_market::DropDescriptor>,
    own_sunset_opt: Option<u64>,
    required_quarter: Option<u16>,
) -> (Vec<FrontendLockServerItemDto>, usize) {
    let mut probe_by_write_norm: BTreeMap<String, &FrontendLockServerProbeResult> = BTreeMap::new();
    let mut probe_by_admin: BTreeMap<String, &FrontendLockServerProbeResult> = BTreeMap::new();
    for probe in lifecycle.l2_probe_cache.values() {
        let wn = normalize_sync_url(&probe.write_url);
        if !wn.is_empty() {
            let replace = probe_by_write_norm
                .get(&wn)
                .is_none_or(|existing| should_replace_probe(existing, probe));
            if replace {
                probe_by_write_norm.insert(wn, probe);
            }
        }
        let ap = probe.admin_pub.trim().to_ascii_lowercase();
        if !ap.is_empty() {
            let replace = probe_by_admin
                .get(&ap)
                .is_none_or(|existing| should_replace_probe(existing, probe));
            if replace {
                probe_by_admin.insert(ap, probe);
            }
        }
    }

    let mut seen_admin_or_url: HashSet<String> = HashSet::new();
    let mut servers: Vec<FrontendLockServerItemDto> = Vec::new();
    let mut ready_trusted_count = 0usize;

    for src in sources {
        let norm_w = normalize_sync_url(&src.write_url);
        let probe_opt = probe_by_write_norm
            .get(&norm_w)
            .copied()
            .filter(|p| {
                matches_sync_endpoint(&src.admin_pub, &src.write_url, &p.admin_pub, &p.write_url)
            })
            .or_else(|| {
                if !src.admin_pub.is_empty() {
                    probe_by_admin.get(&src.admin_pub).copied()
                } else {
                    None
                }
            });
        let admin_pub = probe_opt
            .map(|p| p.admin_pub.clone())
            .filter(|a| !a.is_empty())
            .unwrap_or_else(|| src.admin_pub.clone());
        let lock_pub = probe_opt.map(|p| p.lock_pub.clone()).unwrap_or_default();
        if !lock_pub.is_empty() {
            seen_admin_or_url.insert(lock_pub.clone());
        }
        if !admin_pub.is_empty() {
            seen_admin_or_url.insert(admin_pub.clone());
        }
        seen_admin_or_url.insert(norm_w);

        let revoked = is_offender_hex(offenders, &lock_pub, &admin_pub);
        if probe_opt
            .is_some_and(|p| is_probe_draining_or_revoked(p, policy, own_desc_opt, own_sunset_opt))
        {
            continue;
        }
        let effective_write_url = probe_opt
            .map(|p| p.write_url.clone())
            .filter(|u| !u.is_empty())
            .unwrap_or_else(|| src.write_url.clone());
        let effective_read_url = probe_opt
            .map(|p| p.read_url.clone())
            .filter(|u| !u.is_empty())
            .unwrap_or_else(|| src.read_url.clone());
        let effective_is_starter =
            src.is_starter_sync || is_policy_starter_sync(policy, &admin_pub, &effective_write_url);
        if let Some(existing) = servers.iter_mut().find(|item| {
            (!lock_pub.is_empty() && item.lock_pub == lock_pub)
                || (!admin_pub.is_empty() && item.admin_pub == admin_pub)
        }) {
            existing.is_starter_sync |= effective_is_starter;
            continue;
        }
        let trusted = if admin_pub.is_empty() {
            true
        } else {
            lock_admin_trust_override(policy, &admin_pub)
                != LockAdminTrustOverride::ExplicitlyDistrusted
        };
        let max_retention_quarter = probe_opt.map(|p| p.max_retention_quarter).unwrap_or(0);
        let mut status = match probe_opt {
            Some(p) => item_status_from_probe(p, revoked),
            None => "unreachable".to_string(),
        };
        if (status == "ok" || status == "cached_offline")
            && required_quarter.is_some_and(|rq| max_retention_quarter < rq)
        {
            status = "retention_too_short".to_string();
        }
        if status == "ok" && trusted && !revoked {
            ready_trusted_count += 1;
        }
        let error = revoked_server_error(revoked, probe_opt.and_then(|p| p.error.as_ref()));
        servers.push(FrontendLockServerItemDto {
            write_url: effective_write_url,
            read_url: effective_read_url,
            admin_pub,
            lock_pub,
            source: src.source.to_string(),
            status,
            trusted,
            allow_pow_tickets: probe_opt.is_some_and(|p| p.allow_pow_tickets),
            max_retention_quarter,
            probed_at_secs: probe_opt.map(|p| p.probed_at_secs).unwrap_or(0),
            error,
            is_starter_sync: effective_is_starter,
        });
    }

    for probe in lifecycle.l2_probe_cache.values() {
        let lp = probe.lock_pub.trim().to_ascii_lowercase();
        let ap = probe.admin_pub.trim().to_ascii_lowercase();
        let wn = normalize_sync_url(&probe.write_url);
        if seen_admin_or_url.contains(&lp)
            || (!ap.is_empty() && seen_admin_or_url.contains(&ap))
            || (!wn.is_empty() && seen_admin_or_url.contains(&wn))
            || is_probe_draining_or_revoked(probe, policy, own_desc_opt, own_sunset_opt)
        {
            continue;
        }
        let revoked = is_offender_hex(offenders, &lp, &ap);
        let trusted = !ap.is_empty()
            && lock_admin_trust_override(policy, &ap) == LockAdminTrustOverride::ExplicitlyTrusted;
        let mut status = item_status_from_probe(probe, revoked);
        if (status == "ok" || status == "cached_offline")
            && required_quarter.is_some_and(|rq| probe.max_retention_quarter < rq)
        {
            status = "retention_too_short".to_string();
        }
        if status == "ok" && trusted && !revoked {
            ready_trusted_count += 1;
        }
        let error = revoked_server_error(revoked, probe.error.as_ref());
        let is_starter_sync = is_policy_starter_sync(policy, &ap, &probe.write_url);
        servers.push(FrontendLockServerItemDto {
            write_url: probe.write_url.clone(),
            read_url: probe.read_url.clone(),
            admin_pub: ap,
            lock_pub: lp,
            source: "cache".to_string(),
            status,
            trusted,
            allow_pow_tickets: probe.allow_pow_tickets,
            max_retention_quarter: probe.max_retention_quarter,
            probed_at_secs: probe.probed_at_secs,
            error,
            is_starter_sync,
        });
    }

    (servers, ready_trusted_count)
}

#[allow(clippy::too_many_arguments)]
fn resolve_expected_anchor_preview(
    state: &AppState,
    service: &mut human_money_core::app_service::AppService,
    policy: &SecurityPolicy,
    lifecycle: &InternalLifecycleState,
    offenders: &humoco_wot::ServerOffenderList,
    sources: &[KnownSyncSource],
    standard_toml: Option<&str>,
    validity_duration: Option<&str>,
    password: Option<&str>,
) -> Result<(Option<String>, String, bool), FrontendError> {
    let now_secs = sync_client::current_unix_timestamp();
    let preview_deletable_ms = estimate_deletable_ms(now_secs, standard_toml, validity_duration);
    let reusable_offline = find_reusable_offline_anchor(
        service,
        policy,
        lifecycle,
        offenders,
        preview_deletable_ms,
        None,
        password,
    );
    let has_offline_cached_anchor = reusable_offline.is_some();
    let preview_quarter = required_retention_quarter(preview_deletable_ms).ok();
    let live_expected = if let Some(req_q) = preview_quarter {
        select_expected_candidates_from_lifecycle(
            state, service, policy, lifecycle, offenders, sources, req_q, false, password,
        )?
    } else {
        Vec::new()
    };
    let cached_offline_expected = if live_expected.is_empty() && reusable_offline.is_none() {
        if let Some(req_q) = preview_quarter {
            select_expected_candidates_from_lifecycle(
                state, service, policy, lifecycle, offenders, sources, req_q, true, password,
            )?
        } else {
            Vec::new()
        }
    } else {
        Vec::new()
    };
    let (expected_lock_pub, expected_source, has_offline_cached_anchor) =
        if let Some((best_srv, _)) = live_expected.first() {
            let best_lp = best_srv.lock_pub;
            let pk_hex = if let Some((_, m)) = find_reusable_online_series_anchor(
                service,
                policy,
                lifecycle,
                offenders,
                preview_deletable_ms,
                Some(best_lp),
                password,
            ) {
                hex::encode(m.server.lock_pub)
            } else {
                hex::encode(best_lp)
            };
            (Some(pk_hex), "live".to_string(), has_offline_cached_anchor)
        } else if let Some((_, manifest)) = reusable_offline {
            (
                Some(hex::encode(manifest.server.lock_pub)),
                "cached".to_string(),
                has_offline_cached_anchor,
            )
        } else if let Some((best_srv, _)) = cached_offline_expected.first() {
            (
                Some(hex::encode(best_srv.lock_pub)),
                "cached".to_string(),
                true,
            )
        } else {
            (None, "none".to_string(), has_offline_cached_anchor)
        };
    Ok((
        expected_lock_pub,
        expected_source,
        has_offline_cached_anchor,
    ))
}

pub(crate) fn build_lock_protection_overview_from_service(
    state: &AppState,
    service: &mut human_money_core::app_service::AppService,
    policy: &SecurityPolicy,
    lifecycle: &InternalLifecycleState,
    standard_toml: Option<&str>,
    validity_duration: Option<&str>,
    password: Option<&str>,
) -> Result<FrontendLockProtectionOverviewDto, FrontendError> {
    let offenders = state.get_or_load_server_offender_list(service, password)?;
    let own_desc_opt = state.get_or_load_own_sync_descriptor(service, password)?;
    let own_sunset_opt = state
        .get_or_load_own_sync_sunset_at(service, password)
        .ok()
        .flatten();
    let sources = collect_known_sync_sources(state, service, policy, password);
    let required_quarter = if standard_toml.is_some() || validity_duration.is_some() {
        let now_secs = sync_client::current_unix_timestamp();
        required_retention_quarter(estimate_deletable_ms(
            now_secs,
            standard_toml,
            validity_duration,
        ))
        .ok()
    } else {
        None
    };
    let (servers, ready_trusted_count) = collect_overview_servers(
        &sources,
        lifecycle,
        policy,
        &offenders,
        own_desc_opt.as_ref(),
        own_sunset_opt,
        required_quarter,
    );
    let (expected_lock_pub, expected_source, has_offline_cached_anchor) =
        resolve_expected_anchor_preview(
            state,
            service,
            policy,
            lifecycle,
            &offenders,
            &sources,
            standard_toml,
            validity_duration,
            password,
        )?;
    let unresolved_intents_count = service
        .unresolved_l2_send_intents()
        .map(|v| v.len())
        .unwrap_or(0);

    let status = if lifecycle.pending_restore_l2_reconciliation || unresolved_intents_count > 0 {
        "syncing"
    } else if ready_trusted_count > 0 {
        "ready"
    } else if !servers.is_empty() || has_offline_cached_anchor {
        "degraded"
    } else {
        "none"
    }
    .to_string();

    Ok(FrontendLockProtectionOverviewDto {
        status,
        ready_trusted_count,
        servers,
        has_offline_cached_anchor,
        unresolved_intents_count,
        pending_restore_reconciliation: lifecycle.pending_restore_l2_reconciliation,
        expected_lock_pub,
        expected_source,
    })
}

pub(crate) fn get_lock_protection_overview_impl(
    standard_toml: Option<&str>,
    validity_duration: Option<&str>,
    state: &AppState,
) -> Result<FrontendLockProtectionOverviewDto, FrontendError> {
    let mut service = state.authorize_and_lock(crate::state::RequiredAccess::Unlocked, None)?;
    let policy = state
        .get_or_load_security_policy(&mut service, None)
        .map_err(FrontendError::from)?;
    let lifecycle = state
        .get_or_load_internal_lifecycle(&mut service, None)
        .map_err(FrontendError::from)?;
    build_lock_protection_overview_from_service(
        state,
        &mut service,
        &policy,
        &lifecycle,
        standard_toml,
        validity_duration,
        None,
    )
}

pub(crate) fn set_lock_server_trust_impl(
    admin_pub: String,
    trusted: bool,
    password: Option<String>,
    state: &AppState,
) -> Result<FrontendLockProtectionOverviewDto, FrontendError> {
    let admin_lower = admin_pub.trim().to_ascii_lowercase();
    if humoco_market::parse_ed25519_pubkey_hex64(&admin_lower).is_err() {
        return Err(FrontendError::from(
            "Invalid admin_pub (expected 64-char hex Ed25519 key)".to_string(),
        ));
    }

    let mut service =
        state.authorize_and_lock(crate::state::RequiredAccess::Full, password.as_deref())?;
    let policy = state
        .mutate_security_policy(&mut service, password.as_deref(), |policy| {
            policy.lock_trust_by_admin_pub.insert(admin_lower, trusted);
        })
        .map_err(FrontendError::from)?;
    let lifecycle = state
        .get_or_load_internal_lifecycle(&mut service, password.as_deref())
        .map_err(FrontendError::from)?;
    build_lock_protection_overview_from_service(
        state,
        &mut service,
        &policy,
        &lifecycle,
        None,
        None,
        password.as_deref(),
    )
}

pub(super) async fn probe_known_sync_sources_into_cache(
    state: &AppState,
    session: &crate::session::SessionToken,
    client: &reqwest::Client,
    sources: &[KnownSyncSource],
    password: Option<&str>,
) -> Result<(), FrontendError> {
    if sources.is_empty() {
        return Ok(());
    }

    let offenders = state.with_session_required(
        session,
        "Wallet session changed before loading offender list for sync probe",
        |service| state.get_or_load_server_offender_list(service, password),
    )?;

    let src_admin_by_write_norm: HashMap<String, String> = sources
        .iter()
        .filter(|s| !s.admin_pub.trim().is_empty())
        .map(|s| {
            (
                normalize_sync_url(&s.write_url),
                s.admin_pub.trim().to_ascii_lowercase(),
            )
        })
        .collect();

    let mut join_set = tokio::task::JoinSet::new();
    for src in sources {
        let c = client.clone();
        let wurl = src.write_url.clone();
        let exp_admin = (!src.admin_pub.is_empty()).then(|| src.admin_pub.clone());
        join_set.spawn(async move {
            tokio::time::timeout(
                Duration::from_secs(8),
                sync_client::probe_lock_server(&c, &wurl, exp_admin.as_deref()),
            )
            .await
            .ok()
        });
    }

    let mut probes = Vec::new();
    while let Some(joined) = join_set.join_next().await {
        if let Ok(Some(res)) = joined {
            probes.push(res);
        }
    }

    if !probes.is_empty() {
        let _ = state.mutate_internal_lifecycle_for_session(session, password, |lc| {
            merge_probed_lock_results_into_cache(
                &mut lc.l2_probe_cache,
                probes,
                &src_admin_by_write_norm,
                &offenders,
            )
        });
    }
    Ok(())
}

pub(super) fn merge_probed_lock_results_into_cache(
    cache: &mut BTreeMap<String, FrontendLockServerProbeResult>,
    probes: Vec<FrontendLockServerProbeResult>,
    src_admin_by_write_norm: &HashMap<String, String>,
    offenders: &humoco_wot::ServerOffenderList,
) -> bool {
    let healthy_admins: HashSet<String> = probes
        .iter()
        .filter(|p| p.passed && p.delegation_valid && !p.admin_pub.trim().is_empty())
        .map(|p| p.admin_pub.trim().to_ascii_lowercase())
        .collect();
    let mut changed = false;
    for mut probe in probes {
        let norm_w = normalize_sync_url(&probe.write_url);
        let hint_admin = (!probe.admin_pub.trim().is_empty())
            .then(|| probe.admin_pub.trim().to_ascii_lowercase())
            .or_else(|| src_admin_by_write_norm.get(&norm_w).cloned());
        if !probe.passed
            && hint_admin
                .as_ref()
                .is_some_and(|a| healthy_admins.contains(a))
        {
            continue;
        }
        if probe.lock_pub.trim().is_empty() {
            let matched = cache
                .values()
                .find(|e| !norm_w.is_empty() && normalize_sync_url(&e.write_url) == norm_w)
                .or_else(|| {
                    let admin_hint = hint_admin.as_ref()?;
                    let mut admin_matches = cache.values().filter(|e| {
                        !e.admin_pub.trim().is_empty()
                            && e.admin_pub.trim().eq_ignore_ascii_case(admin_hint)
                            && (e.write_url.trim().is_empty()
                                || normalize_sync_url(&e.write_url) == norm_w
                                || !e.passed)
                    });
                    let first = admin_matches.next()?;
                    admin_matches.next().is_none().then_some(first)
                });
            if let Some(existing) = matched {
                probe.lock_pub = existing.lock_pub.clone();
                if probe.admin_pub.trim().is_empty() {
                    probe.admin_pub = existing.admin_pub.clone();
                }
            }
        }
        if let Ok(lock_pk) = decode_hex_fixed::<32>(&probe.lock_pub) {
            let admin_pk = decode_hex_fixed::<32>(&probe.admin_pub).ok();
            if crate::l2_lifecycle::is_server_key_revoked(offenders, &lock_pk, admin_pk.as_ref()) {
                probe.passed = false;
                probe.error = Some(
                    "Server key or operator key is permanently revoked on ServerOffenderList"
                        .to_string(),
                );
            }
        }
        if upsert_verified_lock_probe(cache, probe) {
            changed = true;
        }
    }
    changed
}

pub(crate) async fn refresh_lock_servers_with_session_and_pending(
    state: &AppState,
    session: &crate::session::SessionToken,
    password: Option<&str>,
) -> Result<(FrontendLockProtectionOverviewDto, usize), FrontendError> {
    let sources = state.with_session_required(
        session,
        "Wallet session changed before lock server refresh",
        |service| {
            let policy = state
                .get_or_load_security_policy(service, password)
                .map_err(FrontendError::from)?;
            Ok(collect_known_sync_sources(
                state, service, &policy, password,
            ))
        },
    )?;

    let client = sync_client::create_sync_probe_client();
    probe_known_sync_sources_into_cache(state, session, &client, &sources, password).await?;
    prewarm_offline_anchor_if_missing(state, session, &client, password).await;
    let remaining_missing_tickets =
        backfill_missing_genesis_tickets_for_owned_vouchers(state, session, &client, password)
            .await;
    let _ =
        crate::intent_reconciliation::reconcile_due_intents_with_password(state, password, true)
            .await;

    let mut overview = state.with_session_required(
        session,
        "Wallet session changed while building lock protection overview",
        |service| {
            let policy = state
                .get_or_load_security_policy(service, password)
                .map_err(FrontendError::from)?;
            let lifecycle = state
                .get_or_load_internal_lifecycle(service, password)
                .map_err(FrontendError::from)?;
            build_lock_protection_overview_from_service(
                state, service, &policy, &lifecycle, None, None, password,
            )
        },
    )?;
    if remaining_missing_tickets > 0 && overview.status == "ready" {
        overview.status = "syncing".to_string();
    }
    Ok((overview, remaining_missing_tickets))
}

pub(crate) async fn refresh_lock_servers_with_session(
    state: &AppState,
    session: &crate::session::SessionToken,
    password: Option<&str>,
) -> Result<FrontendLockProtectionOverviewDto, FrontendError> {
    refresh_lock_servers_with_session_and_pending(state, session, password)
        .await
        .map(|(overview, _)| overview)
}

pub(crate) async fn refresh_lock_servers_impl(
    password: Option<String>,
    state: &AppState,
) -> Result<FrontendLockProtectionOverviewDto, FrontendError> {
    let (session, resolved_pw) = state.authorize_and_begin_session_secret(
        crate::state::RequiredAccess::Unlocked,
        password.as_deref(),
    )?;
    let pw = resolved_pw.as_deref().map(String::as_str);
    refresh_lock_servers_with_session(state, &session, pw).await
}

pub(crate) async fn refresh_lock_servers_for_coordinator(state: &AppState) -> bool {
    let session = {
        let Ok(service) = state.service.lock() else {
            return false;
        };
        if !service.is_wallet_unlocked() || !service.is_session_active() {
            return false;
        }
        let Ok(s) = state.session_token_for_service(&service) else {
            return false;
        };
        s
    };
    let Ok((overview, remaining_retryable_tickets)) =
        refresh_lock_servers_with_session_and_pending(state, &session, None).await
    else {
        return false;
    };
    let has_retryable_offline = overview
        .servers
        .iter()
        .any(|s| s.trusted && (s.status == "unreachable" || s.status == "cached_offline"));
    !has_retryable_offline && remaining_retryable_tickets == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn probe(
        probed_at_secs: u64,
        passed: bool,
        delegation_valid: bool,
    ) -> FrontendLockServerProbeResult {
        FrontendLockServerProbeResult {
            write_url: "https://s.example/sync.php".to_string(),
            read_url: "https://s.example/d".to_string(),
            drop_pub: String::new(),
            admin_pub: String::new(),
            lock_pub: String::new(),
            delegation_valid,
            waf_probe_passed: true,
            selftest_passed: true,
            key_leak_safe: true,
            passed,
            latency_ms: 10,
            max_retention_quarter: 8200,
            pow_base_bits: 0,
            allow_pow_tickets: true,
            ticket_pow_bits: 0,
            inode_warning: false,
            used_inodes: 0,
            max_inodes: 1000,
            max_entries_per_bucket: None,
            max_entries_per_bound_bucket: None,
            probed_at_secs,
            last_passed_at_secs: 0,
            delegation: None,
            sunset_at: None,
            error: None,
        }
    }

    #[test]
    fn should_replace_probe_prefers_newer_timestamp_and_complete_valid_tiebreak() {
        let valid_old = probe(100, true, true);
        let invalid_new = probe(101, false, false);
        assert!(should_replace_probe(&valid_old, &invalid_new));
        assert!(!should_replace_probe(&invalid_new, &valid_old));

        // Identical timestamp and status must not replace
        assert!(!should_replace_probe(&valid_old, &probe(100, true, true)));

        // Equal timestamp: both passed && delegation_valid beats partial/invalid
        let pass_only = probe(100, true, false);
        let del_only = probe(100, false, true);
        assert!(should_replace_probe(&pass_only, &valid_old));
        assert!(should_replace_probe(&del_only, &valid_old));
        assert!(!should_replace_probe(&valid_old, &pass_only));
        assert!(!should_replace_probe(&valid_old, &del_only));
        assert!(!should_replace_probe(&pass_only, &del_only));
    }
}
