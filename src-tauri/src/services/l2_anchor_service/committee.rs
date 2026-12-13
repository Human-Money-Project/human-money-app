use super::overview::probe_known_sync_sources_into_cache;
use super::sources::*;
use std::collections::{HashMap, HashSet};
use std::time::Duration;

use human_money_core::humoco_proto::manifest::{AnchorManifest, ServerEntry};
use human_money_core::services::l2_gateway;
use rand::RngCore;

use crate::{
    models::FrontendError,
    services::common::normalize_sync_url,
    sync_client::{self, FrontendLockServerProbeResult, LockTicketAuth},
    AppState,
};

pub(crate) struct AssembledAutoCommittee {
    pub anchor_id: [u8; 32],
    pub lock_pubs: Vec<String>,
    pub threshold: u8,
    pub source: &'static str, // "live" | "cached"
}

pub(crate) struct BoundCosignerCommitteeSetup {
    pub anchor_id: [u8; 32],
    pub anchor_nonce: [u8; 32],
    pub manifest: AnchorManifest,
    pub lock_pubs: Vec<String>,
    pub threshold: u8,
    pub auth_candidates: Vec<(ServerEntry, LockTicketAuth, bool, u32)>,
}

/// Validates and deduplicates an optional user-selected list of 1..=5 lock server public keys.
/// Returns `Ok(None)` when omitted or empty (automatic committee selection).
pub(crate) fn parse_selected_lock_pubs(
    selected: Option<&[String]>,
) -> Result<Option<Vec<[u8; 32]>>, FrontendError> {
    let Some(raw_list) = selected else {
        return Ok(None);
    };
    let mut parsed: Vec<[u8; 32]> = Vec::new();
    let mut seen: HashSet<[u8; 32]> = HashSet::new();
    for raw in raw_list {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let pk = human_money_core::humoco_proto::decode_hex_fixed::<32>(trimmed).map_err(|_| {
            FrontendError::with_code(
                "error.voucher.invalidSelectedLockServers",
                format!("Invalid lock server public key: {}", trimmed),
            )
        })?;
        if seen.insert(pk) {
            parsed.push(pk);
        }
    }
    if parsed.is_empty() {
        return Ok(None);
    }
    if parsed.len() > 5 {
        return Err(FrontendError::with_code(
            "error.voucher.invalidSelectedLockServers",
            "At most 5 lock servers may be selected for a voucher.".to_string(),
        ));
    }
    Ok(Some(parsed))
}

fn selected_lock_server_unavailable_err(missing_or_failed: &[String]) -> FrontendError {
    let mut err = FrontendError::with_code(
        "error.voucher.selectedLockServerUnavailable",
        format!(
            "Selected lock server(s) unavailable or untrusted: {}",
            missing_or_failed.join(", ")
        ),
    );
    err.details
        .insert("unavailableLockPubs".into(), missing_or_failed.join(","));
    err
}

pub(crate) async fn fetch_tickets_for_server_subset(
    client: &reqwest::Client,
    anchor_id: [u8; 32],
    retain_until_quarter: u16,
    bound_root_slot: Option<[u8; 32]>,
    subset: Vec<(ServerEntry, LockTicketAuth, bool, u32)>,
) -> (
    Vec<human_money_core::humoco_proto::GenesisTicket>,
    Vec<(ServerEntry, LockTicketAuth, bool, u32)>,
    Vec<(String, String)>,
    bool,
) {
    let mut set = tokio::task::JoinSet::new();
    for (idx, (srv, auth, allow_pow, pow_bits)) in subset.into_iter().enumerate() {
        let c = client.clone();
        let wurl = srv.write_url.clone();
        let expected_lp = srv.lock_pub;
        set.spawn(async move {
            let mut active_auth = auth;
            let mut res = tokio::time::timeout(
                Duration::from_secs(3),
                sync_client::request_genesis_ticket_with_slot(
                    &c,
                    &wurl,
                    expected_lp,
                    &anchor_id,
                    retain_until_quarter,
                    active_auth.clone(),
                    bound_root_slot,
                ),
            )
            .await
            .map_err(|_| {
                sync_client::SyncClientError::Transport("GenesisTicket request timeout".to_string())
            })
            .and_then(|r| r);

            if let Err(ref sync_err) = res {
                let is_auth_reject = matches!(sync_err.http_status(), Some(401 | 403));
                if is_auth_reject
                    && allow_pow
                    && pow_bits <= human_money_core::humoco_proto::crypto::MAX_LOCK_POW_BITS
                    && !matches!(active_auth, LockTicketAuth::Pow { .. })
                {
                    let fallback_auth = LockTicketAuth::Pow { pow_bits };
                    let fallback_res = tokio::time::timeout(
                        Duration::from_secs(4),
                        sync_client::request_genesis_ticket_with_slot(
                            &c,
                            &wurl,
                            expected_lp,
                            &anchor_id,
                            retain_until_quarter,
                            fallback_auth.clone(),
                            bound_root_slot,
                        ),
                    )
                    .await
                    .map_err(|_| {
                        sync_client::SyncClientError::Transport(
                            "GenesisTicket PoW fallback timeout".to_string(),
                        )
                    })
                    .and_then(|r| r);
                    if fallback_res.is_ok() {
                        active_auth = fallback_auth;
                    }
                    res = fallback_res;
                }
            }
            (idx, srv, active_auth, allow_pow, pow_bits, res)
        });
    }
    let mut succeeded_indexed = Vec::new();
    let mut surviving_indexed = Vec::new();
    let mut failed_servers = Vec::new();
    let mut had_failure = false;
    while let Some(joined) = set.join_next().await {
        match joined {
            Ok((idx, srv, auth, allow_pow, pow_bits, Ok(ticket))) => {
                succeeded_indexed.push((idx, ticket));
                surviving_indexed.push((idx, (srv, auth, allow_pow, pow_bits)));
            }
            Ok((_, srv, _, _, _, Err(sync_err))) => {
                had_failure = true;
                failed_servers.push((hex::encode(srv.lock_pub), sync_err.to_string()));
            }
            Err(_) => {
                had_failure = true;
            }
        }
    }
    succeeded_indexed.sort_by_key(|(idx, _)| *idx);
    surviving_indexed.sort_by_key(|(idx, _)| *idx);
    let succeeded = succeeded_indexed.into_iter().map(|(_, t)| t).collect();
    let surviving = surviving_indexed
        .into_iter()
        .map(|(_, item)| item)
        .collect();
    (succeeded, surviving, failed_servers, had_failure)
}

pub(super) struct AutoCommitteeSpec {
    creator_root_pub: [u8; 32],
    anchor_nonce: [u8; 32],
    retain_until_quarter: u16,
    strict_exact_selection: bool,
}

pub(super) async fn mint_and_register_committee(
    state: &AppState,
    session: &crate::session::SessionToken,
    client: &reqwest::Client,
    spec: AutoCommitteeSpec,
    candidates: Vec<(ServerEntry, LockTicketAuth, bool, u32)>,
    password: Option<&str>,
) -> Result<Option<[u8; 32]>, FrontendError> {
    let AutoCommitteeSpec {
        creator_root_pub,
        anchor_nonce,
        retain_until_quarter,
        strict_exact_selection,
    } = spec;
    if candidates.is_empty() {
        log::debug!("No L2 committee candidates available");
        return Ok(None);
    }
    log::debug!(
        "Minting static L2 committee with {} candidate(s) (quarter={}, strict={})",
        candidates.len(),
        retain_until_quarter,
        strict_exact_selection
    );

    let now_secs = sync_client::current_unix_timestamp();
    let try_batch = |subset: &[(ServerEntry, LockTicketAuth, bool, u32)]| {
        let (active, threshold) = select_active_committee(subset.to_vec())?;
        let servers: Vec<ServerEntry> = active.iter().map(|(s, _, _, _)| s.clone()).collect();
        let manifest = AnchorManifest {
            threshold,
            servers,
            creator_root_pub,
            issued_at_ms: now_secs.saturating_mul(1000),
            retain_until_quarter,
        };
        let aid = manifest.anchor_id().ok()?;
        Some((manifest, aid, active))
    };

    let Some((manifest, anchor_id, active_candidates)) = try_batch(&candidates) else {
        return Ok(None);
    };

    let (tickets1, surviving1, mut all_failed, had_failure1) = fetch_tickets_for_server_subset(
        client,
        anchor_id,
        retain_until_quarter,
        None,
        active_candidates.clone(),
    )
    .await;

    let final_pair = if !had_failure1 && tickets1.len() == manifest.servers.len() {
        Some((manifest, tickets1))
    } else if strict_exact_selection {
        None
    } else {
        let failed_locks: HashSet<[u8; 32]> = all_failed
            .iter()
            .filter_map(|(hex_lp, _)| {
                human_money_core::humoco_proto::decode_hex_fixed::<32>(hex_lp).ok()
            })
            .collect();
        let remaining_candidates: Vec<_> = candidates
            .into_iter()
            .filter(|(s, _, _, _)| !failed_locks.contains(&s.lock_pub))
            .collect();
        if !surviving1.is_empty() && !remaining_candidates.is_empty() {
            if let Some((retry_manifest, retry_aid, retry_active)) =
                try_batch(&remaining_candidates)
            {
                let (tickets2, _surv2, failed2, had_failure2) = fetch_tickets_for_server_subset(
                    client,
                    retry_aid,
                    retain_until_quarter,
                    None,
                    retry_active,
                )
                .await;
                all_failed.extend(failed2);
                if !had_failure2 && tickets2.len() == retry_manifest.servers.len() {
                    Some((retry_manifest, tickets2))
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        }
    };

    if !all_failed.is_empty() {
        let _ = state.mutate_internal_lifecycle_for_session(session, password, |lc| {
            let mut changed = false;
            for (lock_hex, err_msg) in &all_failed {
                if let Some(cached) = lc.l2_probe_cache.get_mut(lock_hex) {
                    cached.passed = false;
                    cached.probed_at_secs = now_secs;
                    cached.error = Some(err_msg.clone());
                    changed = true;
                }
            }
            changed
        });
    }

    let Some((chosen_manifest, chosen_tickets)) = final_pair else {
        if strict_exact_selection {
            let failed_keys: Vec<String> = all_failed.into_iter().map(|(k, _)| k).collect();
            return Err(selected_lock_server_unavailable_err(&failed_keys));
        }
        log::warn!(
            "Failed to assemble L2 committee quorum ({} server failure(s))",
            all_failed.len()
        );
        return Ok(None);
    };

    let saved_id = state
        .with_session(session, |service| {
            service
                .register_l2_anchor_template_with_nonce(
                    chosen_manifest,
                    chosen_tickets,
                    Some(&anchor_nonce),
                    password,
                )
                .map_err(FrontendError::from)
        })?
        .ok_or_else(|| {
            FrontendError::from("Active wallet session changed before anchor save".to_string())
        })?;

    Ok(Some(saved_id))
}

pub(super) async fn gather_committee_candidates(
    state: &AppState,
    session: &crate::session::SessionToken,
    client: &reqwest::Client,
    req_quarter: u16,
    force_reprobe: bool,
    password: Option<&str>,
) -> Result<
    (
        Vec<(ServerEntry, LockTicketAuth, bool, u32)>,
        [u8; 32],
        [u8; 32],
    ),
    FrontendError,
> {
    let (sources, policy, lifecycle, offenders) = state.with_session_required(
        session,
        "Wallet session changed before preparing lock committee candidates",
        |service| {
            let policy = state
                .get_or_load_security_policy(service, password)
                .map_err(FrontendError::from)?;
            let lifecycle = state
                .get_or_load_internal_lifecycle(service, password)
                .map_err(FrontendError::from)?;
            let offenders = state.get_or_load_server_offender_list(service, password)?;
            let sources = collect_known_sync_sources(state, service, &policy, password);
            Ok((sources, policy, lifecycle, offenders))
        },
    )?;

    let now_secs = sync_client::current_unix_timestamp();
    let cached_urls: HashMap<String, &FrontendLockServerProbeResult> = lifecycle
        .l2_probe_cache
        .values()
        .map(|p| (normalize_sync_url(&p.write_url), p))
        .collect();
    let need_probe: Vec<KnownSyncSource> = if force_reprobe {
        sources.clone()
    } else {
        sources
            .iter()
            .filter(|src| {
                let norm = normalize_sync_url(&src.write_url);
                match cached_urls.get(&norm) {
                    None => true,
                    Some(p) => !p.passed && now_secs.saturating_sub(p.probed_at_secs) >= 60,
                }
            })
            .cloned()
            .collect()
    };
    if !need_probe.is_empty() {
        probe_known_sync_sources_into_cache(state, session, client, &need_probe, password).await?;
    }

    let mut anchor_nonce = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut anchor_nonce);

    let (creator_root_pub, ranked_pairs) = state.with_session_required(
        session,
        "Wallet session changed while assembling lock committee",
        |service| {
            let creator_root_pub = service
                .with_wallet_and_identity(|_, id| {
                    l2_gateway::derive_anchor_root_signing_key(id, &anchor_nonce)
                        .map(|k| k.verifying_key().to_bytes())
                })
                .map_err(FrontendError::from)?
                .map_err(FrontendError::from)?;

            let fresh_lc = state
                .get_or_load_internal_lifecycle(service, password)
                .map_err(FrontendError::from)?;
            let expected = select_expected_candidates_from_lifecycle(
                state,
                service,
                &policy,
                &fresh_lc,
                &offenders,
                &sources,
                req_quarter,
                password,
            )?;
            let mut out = Vec::with_capacity(expected.len());
            for (srv, probe) in expected {
                if let Some(auth) =
                    resolve_ticket_auth_for_server(service, &policy, &probe, password)?
                {
                    out.push((srv, auth, probe.allow_pow_tickets, probe.ticket_pow_bits));
                }
            }
            Ok((creator_root_pub, out))
        },
    )?;

    Ok((ranked_pairs, creator_root_pub, anchor_nonce))
}

pub(crate) async fn assemble_auto_committee_for_voucher(
    state: &AppState,
    session: &crate::session::SessionToken,
    deletable_ms: u64,
    selected_lock_pubs: Option<&[String]>,
    force_reprobe: bool,
    password: Option<&str>,
) -> Result<Option<AssembledAutoCommittee>, FrontendError> {
    let parsed_selection = parse_selected_lock_pubs(selected_lock_pubs)?;
    let req_quarter = required_retention_quarter(deletable_ms)?;
    let client = sync_client::create_sync_probe_client();

    let (mut candidates, creator_root_pub, anchor_nonce) = gather_committee_candidates(
        state,
        session,
        &client,
        req_quarter,
        force_reprobe,
        password,
    )
    .await?;

    let strict_selection_set: Option<HashSet<[u8; 32]>> = if let Some(ref chosen) = parsed_selection
    {
        let mut by_lock: HashMap<[u8; 32], (ServerEntry, LockTicketAuth, bool, u32)> = candidates
            .into_iter()
            .map(|item| (item.0.lock_pub, item))
            .collect();
        let mut ordered_chosen = Vec::with_capacity(chosen.len());
        let mut missing = Vec::new();
        for pk in chosen {
            if let Some(item) = by_lock.remove(pk) {
                ordered_chosen.push(item);
            } else {
                missing.push(hex::encode(pk));
            }
        }
        if !missing.is_empty() {
            return Err(selected_lock_server_unavailable_err(&missing));
        }
        candidates = ordered_chosen;
        Some(chosen.iter().copied().collect())
    } else {
        None
    };

    if !candidates.is_empty() {
        let min_active = tiered_committee_size_and_threshold(candidates.len())
            .map(|(n, _)| n)
            .unwrap_or(0);
        if let Ok(Some(reused)) = state.with_session_required(
            session,
            "Wallet session changed during online series anchor reuse check",
            |service| {
                let policy = state
                    .get_or_load_security_policy(service, password)
                    .map_err(FrontendError::from)?;
                let lifecycle = state
                    .get_or_load_internal_lifecycle(service, password)
                    .map_err(FrontendError::from)?;
                let offenders = state.get_or_load_server_offender_list(service, password)?;
                Ok(find_reusable_online_series_anchor(
                    service,
                    &policy,
                    &lifecycle,
                    &offenders,
                    deletable_ms,
                    min_active,
                    strict_selection_set.as_ref(),
                    password,
                )
                .map(|(aid, m)| {
                    let mut pks: Vec<String> =
                        m.servers.iter().map(|s| hex::encode(s.lock_pub)).collect();
                    pks.sort();
                    AssembledAutoCommittee {
                        anchor_id: aid,
                        lock_pubs: pks,
                        threshold: m.threshold,
                        source: "live",
                    }
                }))
            },
        ) {
            return Ok(Some(reused));
        }

        if let Some(aid) = mint_and_register_committee(
            state,
            session,
            &client,
            AutoCommitteeSpec {
                creator_root_pub,
                anchor_nonce,
                retain_until_quarter: req_quarter,
                strict_exact_selection: strict_selection_set.is_some(),
            },
            candidates,
            password,
        )
        .await?
        {
            let meta = state.with_session_required(
                session,
                "Wallet session changed after registering live L2 committee",
                |service| {
                    let aid_hex = hex::encode(aid);
                    service
                        .with_wallet(|w| {
                            w.profile.l2_anchor_manifests.get(&aid_hex).map(|m| {
                                let mut pks: Vec<String> =
                                    m.servers.iter().map(|s| hex::encode(s.lock_pub)).collect();
                                pks.sort();
                                (pks, m.threshold)
                            })
                        })
                        .map_err(FrontendError::from)
                },
            )?;
            if let Some((lock_pubs, threshold)) = meta {
                return Ok(Some(AssembledAutoCommittee {
                    anchor_id: aid,
                    lock_pubs,
                    threshold,
                    source: "live",
                }));
            }
        }
    }

    if let Some(chosen) = parsed_selection {
        let missing: Vec<String> = chosen.iter().map(hex::encode).collect();
        return Err(selected_lock_server_unavailable_err(&missing));
    }

    // Offline / unreachable fallback (auto mode only): reuse any cached unbound creator-owned anchor
    let fallback = state.with_session_required(
        session,
        "Wallet session changed during offline anchor fallback lookup",
        |service| {
            let policy = state
                .get_or_load_security_policy(service, password)
                .map_err(FrontendError::from)?;
            let offenders = state.get_or_load_server_offender_list(service, password)?;
            Ok(find_reusable_offline_anchor(
                service,
                &policy,
                &offenders,
                deletable_ms,
                None,
                password,
            )
            .map(|(aid, m)| {
                let mut pks: Vec<String> =
                    m.servers.iter().map(|s| hex::encode(s.lock_pub)).collect();
                pks.sort();
                AssembledAutoCommittee {
                    anchor_id: aid,
                    lock_pubs: pks,
                    threshold: m.threshold,
                    source: "cached",
                }
            }))
        },
    )?;
    Ok(fallback)
}

pub(crate) async fn prewarm_offline_anchor_if_missing(
    state: &AppState,
    session: &crate::session::SessionToken,
    client: &reqwest::Client,
    password: Option<&str>,
) {
    let horizon_ms = sync_client::current_unix_timestamp()
        .saturating_add(5 * 365 * 86_400)
        .saturating_mul(1000);
    let Ok(req_quarter) = required_retention_quarter(horizon_ms) else {
        return;
    };

    let already_cached = state
        .with_session(session, |service| {
            let policy = state
                .get_or_load_security_policy(service, password)
                .map_err(FrontendError::from)?;
            let offenders = state.get_or_load_server_offender_list(service, password)?;
            Ok(find_reusable_offline_anchor(
                service, &policy, &offenders, horizon_ms, None, password,
            )
            .is_some())
        })
        .ok()
        .flatten()
        .unwrap_or(true);
    if already_cached {
        return;
    }

    if let Ok((candidates, creator_root_pub, anchor_nonce)) =
        gather_committee_candidates(state, session, client, req_quarter, false, password).await
    {
        if !candidates.is_empty() {
            let _ = mint_and_register_committee(
                state,
                session,
                client,
                AutoCommitteeSpec {
                    creator_root_pub,
                    anchor_nonce,
                    retain_until_quarter: req_quarter,
                    strict_exact_selection: false,
                },
                candidates,
                password,
            )
            .await;
        }
    }
}

pub(crate) async fn prewarm_l2_checkout_impl(state: &AppState) -> Result<(), FrontendError> {
    state.authorize(crate::state::RequiredAccess::Unlocked, None)?;
    let policy = state.get_or_load_security_policy_locked(None)?;
    let lifecycle = state.get_or_load_internal_lifecycle_locked(None)?;
    let mut urls = Vec::new();
    for s in &policy.public_syncs {
        if s.enabled && s.status != "revoked" {
            urls.push(s.write_url.clone());
        }
    }
    for d in &policy.market_selected_syncs {
        urls.push(d.write_url.clone());
    }
    for probe in lifecycle.l2_probe_cache.values() {
        if probe.passed {
            urls.push(probe.write_url.clone());
        }
    }
    let client = sync_client::create_sync_probe_client();
    crate::gateway_resolver::prewarm_lock_urls(&client, &urls).await;
    Ok(())
}

/// Builds and registers a fresh bound static `AnchorManifest` (`N = 1..=5`) for a co-signed voucher.
/// NEVER reuses a series anchor. Probes co-signer contact sync servers alongside the creator's
/// known servers; supports `N = 1` (e.g., a single neutral regional server) and explicit
/// `selected_lock_pubs` (fail-closed if any chosen server is unavailable).
pub(crate) async fn assemble_bound_cosigner_committee_manifest(
    state: &AppState,
    session: &crate::session::SessionToken,
    deletable_ms: u64,
    cosigner_dids: &[String],
    selected_lock_pubs: Option<&[String]>,
    force_reprobe: bool,
    password: Option<&str>,
) -> Result<Option<BoundCosignerCommitteeSetup>, FrontendError> {
    use crate::gateway_resolver::{sybil_fold_committee, SybilServerCandidate};

    let parsed_selection = parse_selected_lock_pubs(selected_lock_pubs)?;
    let req_quarter = required_retention_quarter(deletable_ms)?;
    let client = sync_client::create_sync_probe_client();

    let (cosigner_sources, cosigner_sync_pairs) = state.with_session_required(
        session,
        "Wallet session changed while resolving co-signer sync servers",
        |service| {
            let book: crate::models::FrontendAddressBook = crate::state::load_store_or_default(
                service,
                crate::state::STORE_ADDRESS_BOOK,
                password,
            )
            .map_err(FrontendError::from)?;
            let mut extra_sources: Vec<KnownSyncSource> = Vec::new();
            let mut sync_pairs: Vec<(String, String)> = Vec::new();

            for did in cosigner_dids {
                let contact = crate::state::find_contact_in_book(&book, did).ok_or_else(|| {
                    FrontendError::with_code(
                        "error.voucher.cosignerNotFound",
                        format!("Selected co-signer {} was not found in contacts.", did),
                    )
                })?;

                for d in &contact.syncs {
                    let wu = d.write_url.trim().to_string();
                    if wu.is_empty() {
                        continue;
                    }
                    let dp = d.drop_pub.trim().to_ascii_lowercase();
                    sync_pairs.push((dp.clone(), wu.clone()));
                    extra_sources.push(KnownSyncSource {
                        write_url: wu,
                        read_url: d.read_url.trim().to_string(),
                        admin_pub: dp,
                        source: "circle",
                        priority: 1,
                    });
                }
            }
            Ok((extra_sources, sync_pairs))
        },
    )?;

    if !cosigner_sources.is_empty() {
        let _ = probe_known_sync_sources_into_cache(
            state,
            session,
            &client,
            &cosigner_sources,
            password,
        )
        .await;
    }

    let (creator_candidates, creator_root_pub, anchor_nonce) = gather_committee_candidates(
        state,
        session,
        &client,
        req_quarter,
        force_reprobe,
        password,
    )
    .await?;

    type BoundCosignerLookup = (
        Vec<ServerEntry>,
        HashMap<[u8; 32], (LockTicketAuth, bool, u32)>,
        Option<humoco_market::DropDescriptor>,
    );
    let (combined_servers, auth_by_lock, own_sync_opt): BoundCosignerLookup = state
        .with_session_required(
            session,
            "Wallet session changed while assembling co-signer committee",
            |service| {
                let policy = state
                    .get_or_load_security_policy(service, password)
                    .map_err(FrontendError::from)?;
                let own_sync_opt = state
                    .get_or_load_own_sync_descriptor(service, password)
                    .ok()
                    .flatten();
                let fresh_lc = state
                    .get_or_load_internal_lifecycle(service, password)
                    .map_err(FrontendError::from)?;
                let offenders = state.get_or_load_server_offender_list(service, password)?;

                let mut auth_map: HashMap<[u8; 32], (LockTicketAuth, bool, u32)> = HashMap::new();
                let mut entries: Vec<ServerEntry> = Vec::new();
                let mut seen_locks: HashSet<[u8; 32]> = HashSet::new();

                // 1. Prioritize healthy non-distrusted co-signer contact servers
                for probe in fresh_lc.l2_probe_cache.values() {
                    if !probe.passed
                        || !probe.delegation_valid
                        || probe.max_retention_quarter < req_quarter
                        || crate::settings::lock_admin_trust_override(&policy, &probe.admin_pub)
                            == crate::settings::LockAdminTrustOverride::ExplicitlyDistrusted
                    {
                        continue;
                    }
                    let matches_contact = cosigner_sync_pairs.iter().any(|(dp, wu)| {
                        matches_sync_endpoint(dp, wu, &probe.admin_pub, &probe.write_url)
                    });
                    if !matches_contact {
                        continue;
                    }
                    let Ok(lp) =
                        human_money_core::humoco_proto::decode_hex_fixed::<32>(&probe.lock_pub)
                    else {
                        continue;
                    };
                    let Ok(ap) =
                        human_money_core::humoco_proto::decode_hex_fixed::<32>(&probe.admin_pub)
                    else {
                        continue;
                    };
                    if crate::l2_lifecycle::is_server_key_revoked(&offenders, &lp, Some(&ap))
                        || !seen_locks.insert(lp)
                    {
                        continue;
                    }
                    if let Some(srv) = probe.to_server_entry() {
                        if let Ok(Some(auth)) =
                            resolve_ticket_auth_for_server(service, &policy, probe, password)
                        {
                            auth_map
                                .insert(lp, (auth, probe.allow_pow_tickets, probe.ticket_pow_bits));
                        }
                        entries.push(srv);
                    }
                }

                // 2. Append creator/community candidates
                for (srv, auth, allow_pow, pow_bits) in creator_candidates {
                    if seen_locks.insert(srv.lock_pub) {
                        auth_map.insert(srv.lock_pub, (auth, allow_pow, pow_bits));
                        entries.push(srv);
                    }
                }

                if let Some(ref chosen) = parsed_selection {
                    let mut by_lock: HashMap<[u8; 32], ServerEntry> =
                        entries.into_iter().map(|s| (s.lock_pub, s)).collect();
                    let mut selected_entries = Vec::with_capacity(chosen.len());
                    let mut missing = Vec::new();
                    for pk in chosen {
                        if let Some(srv) = by_lock.remove(pk) {
                            selected_entries.push(srv);
                        } else {
                            missing.push(hex::encode(pk));
                        }
                    }
                    if !missing.is_empty() {
                        return Err(selected_lock_server_unavailable_err(&missing));
                    }
                    return Ok((selected_entries, auth_map, own_sync_opt));
                }

                let cands: Vec<SybilServerCandidate> = entries
                    .iter()
                    .map(|s| SybilServerCandidate {
                        write_url: s.write_url.clone(),
                        lock_pub: s.lock_pub,
                        admin_pub: Some(s.admin_pub),
                        asn: None,
                    })
                    .collect();
                let folded = sybil_fold_committee(&cands);
                let allowed: HashSet<[u8; 32]> = folded.into_iter().map(|c| c.lock_pub).collect();
                let filtered: Vec<ServerEntry> = entries
                    .into_iter()
                    .filter(|s| allowed.contains(&s.lock_pub))
                    .take(5)
                    .collect();
                Ok((filtered, auth_map, own_sync_opt))
            },
        )?;

    let Some((servers, final_threshold)) = select_active_committee(combined_servers) else {
        return Ok(None);
    };
    if parsed_selection.is_none() {
        if let Some(ref own) = own_sync_opt {
            let own_only_count = servers
                .iter()
                .filter(|s| {
                    let admin_hex = hex::encode(s.admin_pub);
                    let on_own = matches_sync_endpoint(
                        &own.drop_pub,
                        &own.write_url,
                        &admin_hex,
                        &s.write_url,
                    );
                    let on_cosigner = cosigner_sync_pairs
                        .iter()
                        .any(|(dp, wu)| matches_sync_endpoint(dp, wu, &admin_hex, &s.write_url));
                    on_own && !on_cosigner
                })
                .count();
            if own_only_count >= usize::from(final_threshold) {
                return Err(FrontendError::with_code(
                    "error.voucher.ownSyncOnlyCosignerCommittee",
                    "Cannot create an online vouched voucher using only your own sync server. Add an independent community or co-signer sync server, or create an offline (N=0) voucher instead.".to_string(),
                ));
            }
        }
    }

    let now_secs = sync_client::current_unix_timestamp();
    let manifest = AnchorManifest {
        threshold: final_threshold,
        servers,
        creator_root_pub,
        issued_at_ms: now_secs.saturating_mul(1000),
        retain_until_quarter: req_quarter,
    };
    let anchor_id = manifest
        .anchor_id()
        .map_err(|e| FrontendError::from(format!("Invalid bound cosigner manifest: {}", e)))?;
    manifest
        .validate()
        .map_err(|e| FrontendError::from(format!("Co-signer manifest validation failed: {}", e)))?;

    let mut lock_pubs: Vec<String> = manifest
        .servers
        .iter()
        .map(|s| hex::encode(s.lock_pub))
        .collect();
    lock_pubs.sort();

    let auth_candidates: Vec<(ServerEntry, LockTicketAuth, bool, u32)> = manifest
        .servers
        .iter()
        .filter_map(|srv| {
            auth_by_lock
                .get(&srv.lock_pub)
                .map(|(auth, allow_pow, pow_bits)| {
                    (srv.clone(), auth.clone(), *allow_pow, *pow_bits)
                })
        })
        .collect();

    state.with_session_required(
        session,
        "Active wallet session changed before saving co-signer manifest",
        |service| {
            service
                .register_l2_anchor_template_with_nonce(
                    manifest.clone(),
                    Vec::new(),
                    Some(&anchor_nonce),
                    password,
                )
                .map_err(FrontendError::from)?;
            Ok(())
        },
    )?;

    Ok(Some(BoundCosignerCommitteeSetup {
        anchor_id,
        anchor_nonce,
        manifest,
        lock_pubs,
        threshold: final_threshold,
        auth_candidates,
    }))
}

pub(crate) async fn fetch_and_register_bound_tickets_for_voucher(
    state: &AppState,
    session: &crate::session::SessionToken,
    setup: BoundCosignerCommitteeSetup,
    init_t_id: &str,
    password: Option<&str>,
) {
    if setup.auth_candidates.is_empty() {
        return;
    }
    let Ok(ds) =
        human_money_core::services::crypto::decode_bs58_fixed::<32>(init_t_id, "init.t_id")
    else {
        return;
    };
    let root_slot = human_money_core::humoco_proto::derive_slot(&setup.anchor_id, &ds);
    let client = sync_client::create_sync_probe_client();
    let (tickets, _, _, _) = fetch_tickets_for_server_subset(
        &client,
        setup.anchor_id,
        setup.manifest.retain_until_quarter,
        Some(root_slot),
        setup.auth_candidates,
    )
    .await;
    if tickets.is_empty() {
        return;
    }
    let _ = state.with_session(session, |service| {
        let _ = service.register_l2_anchor_template_with_nonce(
            setup.manifest,
            tickets,
            Some(&setup.anchor_nonce),
            password,
        );
        Ok::<(), FrontendError>(())
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_selected_lock_pubs_validates_count_hex_and_dedup() {
        assert_eq!(parse_selected_lock_pubs(None).unwrap(), None);
        assert_eq!(parse_selected_lock_pubs(Some(&[])).unwrap(), None);

        let k1 = hex::encode([0x11u8; 32]);
        let k2 = hex::encode([0x22u8; 32]);
        let parsed = parse_selected_lock_pubs(Some(&[k1.clone(), k1.clone(), k2.clone()]))
            .unwrap()
            .unwrap();
        assert_eq!(parsed, vec![[0x11u8; 32], [0x22u8; 32]]);

        let bad_hex = parse_selected_lock_pubs(Some(&["not-hex".to_string()])).unwrap_err();
        assert_eq!(bad_hex.code, "error.voucher.invalidSelectedLockServers");

        let six: Vec<String> = (1u8..=6u8).map(|b| hex::encode([b; 32])).collect();
        let too_many = parse_selected_lock_pubs(Some(&six)).unwrap_err();
        assert_eq!(too_many.code, "error.voucher.invalidSelectedLockServers");
    }

    #[test]
    fn tiered_committee_supports_n1_through_n5() {
        assert_eq!(tiered_committee_size_and_threshold(0), None);
        assert_eq!(tiered_committee_size_and_threshold(1), Some((1, 1)));
        assert_eq!(tiered_committee_size_and_threshold(2), Some((2, 2)));
        assert_eq!(tiered_committee_size_and_threshold(3), Some((3, 2)));
        assert_eq!(tiered_committee_size_and_threshold(4), Some((4, 3)));
        assert_eq!(tiered_committee_size_and_threshold(5), Some((5, 4)));
        assert_eq!(tiered_committee_size_and_threshold(7), Some((5, 4)));
    }
}
