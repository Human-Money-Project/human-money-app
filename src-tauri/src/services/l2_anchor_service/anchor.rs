use super::sources::*;
use crate::{
    models::FrontendError,
    settings::{lock_admin_trust_override, LockAdminTrustOverride},
    sync_client::{self, LockTicketAuth},
    AppState,
};
use human_money_core::models::layer2_api::{AnchorManifest, GenesisTicket, ServerEntry};
use rand::RngCore;

#[derive(Debug, Clone)]
pub(crate) struct AssembledSingleAnchor {
    pub anchor_id: [u8; 32],
}

#[derive(Debug, Clone)]
pub(crate) struct BoundSingleAnchorSetup {
    pub anchor_id: [u8; 32],
    pub manifest: AnchorManifest,
    pub auth: LockTicketAuth,
    pub allow_pow_tickets: bool,
    pub ticket_pow_bits: u32,
    pub offline_deferred: bool,
}

pub(super) fn is_transient_lock_error(err: &sync_client::SyncClientError) -> bool {
    matches!(
        err,
        sync_client::SyncClientError::Transport(_)
            | sync_client::SyncClientError::RateLimited { .. }
            | sync_client::SyncClientError::HttpStatus {
                status: 408 | 500 | 502 | 503 | 504,
                ..
            }
    )
}

/// Validates and decodes an optional explicit `selected_lock_pub` (64-char hex Ed25519 key).
/// Empty/blank inputs return `Ok(None)` (automatic regional-first server selection).
pub(crate) fn parse_selected_lock_pub(
    selected_lock_pub: Option<&str>,
) -> Result<Option<[u8; 32]>, FrontendError> {
    let Some(trimmed) = selected_lock_pub.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let bytes = hex::decode(trimmed).map_err(|_| {
        FrontendError::with_code(
            "error.voucher.invalidSelectedLockPub",
            format!("Invalid selected_lock_pub hex key: {trimmed}"),
        )
    })?;
    let decoded: [u8; 32] = bytes.try_into().map_err(|_| {
        FrontendError::with_code(
            "error.voucher.invalidSelectedLockPub",
            format!("Invalid selected_lock_pub hex key length: {trimmed}"),
        )
    })?;
    Ok(Some(decoded))
}

fn should_retry_ticket_with_pow(err: &sync_client::SyncClientError) -> bool {
    err.http_status()
        .is_some_and(|status| status == 401 || status == 403 || status >= 500)
        || matches!(err, sync_client::SyncClientError::Transport(_))
}

/// Fetches a `GenesisTicket` from the pinned single server, falling back to PoW if permitted.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn fetch_ticket_for_server(
    client: &reqwest::Client,
    srv: &ServerEntry,
    anchor_id: [u8; 32],
    retain_until_quarter: u16,
    bound_root_slot: Option<[u8; 32]>,
    auth: LockTicketAuth,
    allow_pow_fallback: bool,
    ticket_pow_bits: u32,
) -> Result<GenesisTicket, sync_client::SyncClientError> {
    let used_pow_initially = matches!(auth, LockTicketAuth::Pow { .. });
    match sync_client::request_genesis_ticket_with_slot(
        client,
        &srv.write_url,
        srv.lock_pub,
        &anchor_id,
        retain_until_quarter,
        auth,
        bound_root_slot,
    )
    .await
    {
        Ok(ticket) => Ok(ticket),
        Err(err)
            if !used_pow_initially
                && allow_pow_fallback
                && ticket_pow_bits <= human_money_core::humoco_proto::crypto::MAX_LOCK_POW_BITS
                && should_retry_ticket_with_pow(&err) =>
        {
            sync_client::request_genesis_ticket_with_slot(
                client,
                &srv.write_url,
                srv.lock_pub,
                &anchor_id,
                retain_until_quarter,
                LockTicketAuth::Pow {
                    pow_bits: ticket_pow_bits,
                },
                bound_root_slot,
            )
            .await
        }
        Err(err) => Err(err),
    }
}

pub(super) struct CandidateWithAuth {
    pub(super) server: ServerEntry,
    auth: LockTicketAuth,
    allow_pow_tickets: bool,
    ticket_pow_bits: u32,
}

async fn probe_known_syncs_for_anchor(
    state: &AppState,
    session: &crate::session::SessionToken,
    client: &reqwest::Client,
    password: Option<&str>,
) -> Result<(), FrontendError> {
    let sources = state.with_session_required(
        session,
        "Wallet session changed before lock reprobe",
        |service| {
            let policy = state
                .get_or_load_security_policy(service, password)
                .map_err(FrontendError::from)?;
            Ok(collect_known_sync_sources(
                state, service, &policy, password,
            ))
        },
    )?;
    let _ = super::overview::probe_known_sync_sources_into_cache(
        state, session, client, &sources, password,
    )
    .await;
    Ok(())
}

pub(super) fn collect_ordered_candidates_from_cache(
    state: &AppState,
    session: &crate::session::SessionToken,
    req_quarter: u16,
    selected_lock_pub: Option<[u8; 32]>,
    allow_cached_offline: bool,
    password: Option<&str>,
) -> Result<Vec<CandidateWithAuth>, FrontendError> {
    state.with_session_required(
        session,
        "Wallet session changed while selecting Sync Lock server",
        |service| {
            let policy = state
                .get_or_load_security_policy(service, password)
                .map_err(FrontendError::from)?;
            let lifecycle = state
                .get_or_load_internal_lifecycle(service, password)
                .map_err(FrontendError::from)?;
            let offenders = state.get_or_load_server_offender_list(service, password)?;
            let own_desc_opt = state.get_or_load_own_sync_descriptor(service, password)?;
            let own_sunset_opt = state
                .get_or_load_own_sync_sunset_at(service, password)
                .ok()
                .flatten();
            let sources = collect_known_sync_sources(state, service, &policy, password);

            let mut best_prio_by_url: std::collections::HashMap<String, u8> =
                std::collections::HashMap::new();
            let mut best_prio_by_admin: std::collections::HashMap<String, u8> =
                std::collections::HashMap::new();
            for s in &sources {
                let p = lock_selection_priority(s.source);
                best_prio_by_url
                    .entry(crate::services::common::normalize_sync_url(&s.write_url))
                    .and_modify(|cur| *cur = (*cur).min(p))
                    .or_insert(p);
                if !s.admin_pub.is_empty() {
                    best_prio_by_admin
                        .entry(s.admin_pub.clone())
                        .and_modify(|cur| *cur = (*cur).min(p))
                        .or_insert(p);
                }
            }

            let mut ordered: Vec<(u8, u8, u64, CandidateWithAuth)> = Vec::new();
            for probe in lifecycle.l2_probe_cache.values() {
                if is_probe_draining_or_revoked(
                    probe,
                    &policy,
                    own_desc_opt.as_ref(),
                    own_sunset_opt,
                ) {
                    continue;
                }
                let Some(srv) = probe.to_server_entry() else {
                    continue;
                };
                if let Some(target_pk) = selected_lock_pub {
                    if srv.lock_pub != target_pk {
                        continue;
                    }
                }
                let is_live = probe.passed && probe.delegation_valid;
                let is_usable = if allow_cached_offline {
                    is_live || probe.is_cached_offline_eligible()
                } else {
                    is_live
                };
                if !is_usable || probe.max_retention_quarter < req_quarter {
                    continue;
                }
                let trust_override = lock_admin_trust_override(&policy, &probe.admin_pub);
                if trust_override == LockAdminTrustOverride::ExplicitlyDistrusted
                    || crate::l2_lifecycle::is_server_key_revoked(
                        &offenders,
                        &srv.lock_pub,
                        Some(&srv.admin_pub),
                    )
                {
                    continue;
                }
                let Some(auth) = resolve_ticket_auth_for_server(service, &policy, probe, password)?
                else {
                    continue;
                };
                let Some(prio) = resolve_probe_priority(
                    &best_prio_by_url,
                    &best_prio_by_admin,
                    probe,
                    trust_override,
                ) else {
                    continue;
                };
                ordered.push((
                    u8::from(!is_live),
                    prio,
                    probe.latency_ms,
                    CandidateWithAuth {
                        server: srv,
                        auth,
                        allow_pow_tickets: probe.allow_pow_tickets,
                        ticket_pow_bits: probe.ticket_pow_bits,
                    },
                ));
            }
            ordered.sort_by(|a, b| {
                a.0.cmp(&b.0)
                    .then(a.1.cmp(&b.1))
                    .then(a.2.cmp(&b.2))
                    .then_with(|| a.3.server.lock_pub.cmp(&b.3.server.lock_pub))
            });
            Ok(ordered.into_iter().map(|(_, _, _, c)| c).collect())
        },
    )
}

async fn gather_ordered_candidates(
    state: &AppState,
    session: &crate::session::SessionToken,
    client: &reqwest::Client,
    req_quarter: u16,
    selected_lock_pub: Option<[u8; 32]>,
    force_reprobe: bool,
    password: Option<&str>,
) -> Result<Vec<CandidateWithAuth>, FrontendError> {
    if !state.sync_control_snapshot().is_online && !force_reprobe {
        return collect_ordered_candidates_from_cache(
            state,
            session,
            req_quarter,
            selected_lock_pub,
            false,
            password,
        );
    }

    if force_reprobe {
        probe_known_syncs_for_anchor(state, session, client, password).await?;
        return collect_ordered_candidates_from_cache(
            state,
            session,
            req_quarter,
            selected_lock_pub,
            false,
            password,
        );
    }

    let cached = collect_ordered_candidates_from_cache(
        state,
        session,
        req_quarter,
        selected_lock_pub,
        false,
        password,
    )?;
    if !cached.is_empty() {
        return Ok(cached);
    }

    probe_known_syncs_for_anchor(state, session, client, password).await?;
    collect_ordered_candidates_from_cache(
        state,
        session,
        req_quarter,
        selected_lock_pub,
        false,
        password,
    )
}

async fn mint_and_register_single_anchor(
    state: &AppState,
    session: &crate::session::SessionToken,
    client: &reqwest::Client,
    req_quarter: u16,
    candidates: Vec<CandidateWithAuth>,
    password: Option<&str>,
) -> Result<(Option<AssembledSingleAnchor>, bool), FrontendError> {
    let issued_at_ms = sync_client::current_unix_timestamp()
        .saturating_mul(1000)
        .max(1);
    let (anchor_nonce, creator_root_pub) = state.with_session_required(
        session,
        "Wallet session changed before deriving anchor root key",
        |service| {
            service
                .with_wallet_and_identity(|_, identity| {
                    let mut nonce = [0u8; 32];
                    rand::rngs::OsRng.fill_bytes(&mut nonce);
                    let mig_sk =
                        human_money_core::services::l2_gateway::derive_anchor_root_signing_key(
                            identity, &nonce,
                        )?;
                    Ok::<_, human_money_core::Error>((nonce, mig_sk.verifying_key().to_bytes()))
                })
                .map_err(FrontendError::from)?
                .map_err(FrontendError::from)
        },
    )?;

    let mut saw_permanent_rejection = false;
    let mut saw_transient_failure = false;
    for cand in candidates {
        let manifest = AnchorManifest {
            server: cand.server.clone(),
            creator_root_pub,
            issued_at_ms,
            retain_until_quarter: req_quarter,
        };
        let Ok(anchor_id) = manifest.anchor_id() else {
            continue;
        };
        match fetch_ticket_for_server(
            client,
            &cand.server,
            anchor_id,
            req_quarter,
            None,
            cand.auth,
            cand.allow_pow_tickets,
            cand.ticket_pow_bits,
        )
        .await
        {
            Ok(ticket) => {
                let registered = state.with_session_required(
                    session,
                    "Wallet session changed before registering anchor template",
                    |service| {
                        service
                            .register_l2_anchor_template_with_nonce(
                                manifest.clone(),
                                vec![ticket],
                                Some(&anchor_nonce),
                                password,
                            )
                            .map_err(FrontendError::from)
                    },
                )?;
                return Ok((
                    Some(AssembledSingleAnchor {
                        anchor_id: registered,
                    }),
                    false,
                ));
            }
            Err(err) => {
                if is_transient_lock_error(&err) {
                    saw_transient_failure = true;
                } else {
                    saw_permanent_rejection = true;
                }
                log::debug!(
                    "Single Sync-Lock ticket request failed on {}: {}",
                    cand.server.write_url,
                    err
                );
            }
        }
    }
    Ok((None, saw_permanent_rejection && !saw_transient_failure))
}

fn assemble_deferred_offline_single_anchor(
    state: &AppState,
    session: &crate::session::SessionToken,
    req_quarter: u16,
    selected_lock_pub: Option<[u8; 32]>,
    password: Option<&str>,
) -> Result<Option<AssembledSingleAnchor>, FrontendError> {
    let offline_candidates = collect_ordered_candidates_from_cache(
        state,
        session,
        req_quarter,
        selected_lock_pub,
        true,
        password,
    )?;
    let Some(chosen) = offline_candidates.into_iter().next() else {
        return Ok(None);
    };
    let issued_at_ms = sync_client::current_unix_timestamp()
        .saturating_mul(1000)
        .max(1);
    let anchor_id = state.with_session_required(
        session,
        "Wallet session changed before registering offline deferred anchor template",
        |service| {
            let (anchor_nonce, creator_root_pub) = service
                .with_wallet_and_identity(|_, identity| {
                    let mut nonce = [0u8; 32];
                    rand::rngs::OsRng.fill_bytes(&mut nonce);
                    let mig_sk =
                        human_money_core::services::l2_gateway::derive_anchor_root_signing_key(
                            identity, &nonce,
                        )?;
                    Ok::<_, human_money_core::Error>((nonce, mig_sk.verifying_key().to_bytes()))
                })
                .map_err(FrontendError::from)?
                .map_err(FrontendError::from)?;
            let manifest = AnchorManifest {
                server: chosen.server.clone(),
                creator_root_pub,
                issued_at_ms,
                retain_until_quarter: req_quarter,
            };
            service
                .register_l2_anchor_template_with_nonce(
                    manifest,
                    Vec::new(),
                    Some(&anchor_nonce),
                    password,
                )
                .map_err(FrontendError::from)
        },
    )?;
    state.wake_sync_coordinator(crate::state::SyncWakeRequest {
        lock_refresh: true,
        ..Default::default()
    });
    Ok(Some(AssembledSingleAnchor { anchor_id }))
}

/// Resolves or mints a single fixed `N = 1` Sync-Lock anchor for an unbound voucher.
/// Priority:
/// 1. Explicit `selected_lock_pub`: reuses healthy matching online series anchor -> live mint ->
///    reuses offline cached series anchor -> fails closed if unavailable.
/// 2. Automatic: prefers regional/public club server -> circle server -> own server;
///    online series reuse -> live mint -> offline cached series reuse -> `Ok(None)`.
pub(crate) async fn assemble_single_anchor_for_voucher(
    state: &AppState,
    session: &crate::session::SessionToken,
    deletable_ms: u64,
    selected_lock_pub: Option<&str>,
    force_reprobe: bool,
    password: Option<&str>,
) -> Result<Option<AssembledSingleAnchor>, FrontendError> {
    let explicit_lock_pub = parse_selected_lock_pub(selected_lock_pub)?;
    let req_quarter = required_retention_quarter(deletable_ms)?;
    let client = sync_client::create_sync_probe_client();

    let candidates = gather_ordered_candidates(
        state,
        session,
        &client,
        req_quarter,
        explicit_lock_pub,
        force_reprobe,
        password,
    )
    .await?;

    if let Some(target_pk) = explicit_lock_pub {
        if let Some(aid) = state.with_session_required(
            session,
            "Wallet session changed while inspecting reusable online anchor",
            |service| {
                let policy = state
                    .get_or_load_security_policy(service, password)
                    .map_err(FrontendError::from)?;
                let lifecycle = state
                    .get_or_load_internal_lifecycle(service, password)
                    .map_err(FrontendError::from)?;
                let offenders = state.get_or_load_server_offender_list(service, password)?;
                let reused = find_reusable_online_series_anchor(
                    service,
                    &policy,
                    &lifecycle,
                    &offenders,
                    deletable_ms,
                    Some(target_pk),
                    password,
                );
                Ok(reused.map(|(aid, _)| aid))
            },
        )? {
            return Ok(Some(AssembledSingleAnchor { anchor_id: aid }));
        }

        let is_online = state.sync_control_snapshot().is_online;
        let saw_permanent_rejection = if is_online || force_reprobe {
            let (minted_opt, rejected) = mint_and_register_single_anchor(
                state,
                session,
                &client,
                req_quarter,
                candidates,
                password,
            )
            .await?;
            if let Some(minted) = minted_opt {
                return Ok(Some(minted));
            }
            rejected
        } else {
            false
        };

        if let Some(aid) = state.with_session_required(
            session,
            "Wallet session changed while checking offline reusable anchor",
            |service| {
                let policy = state
                    .get_or_load_security_policy(service, password)
                    .map_err(FrontendError::from)?;
                let lifecycle = state
                    .get_or_load_internal_lifecycle(service, password)
                    .map_err(FrontendError::from)?;
                let offenders = state.get_or_load_server_offender_list(service, password)?;
                let reused = find_reusable_offline_anchor(
                    service,
                    &policy,
                    &lifecycle,
                    &offenders,
                    deletable_ms,
                    Some(target_pk),
                    password,
                );
                Ok(reused.map(|(aid, _)| aid))
            },
        )? {
            return Ok(Some(AssembledSingleAnchor { anchor_id: aid }));
        }

        if !saw_permanent_rejection {
            if let Some(deferred) = assemble_deferred_offline_single_anchor(
                state,
                session,
                req_quarter,
                Some(target_pk),
                password,
            )? {
                return Ok(Some(deferred));
            }
        }

        return Err(FrontendError::with_code(
            "error.voucher.selectedLockServerUnavailable",
            "Selected protection server is unavailable or does not cover voucher lifetime",
        ));
    }

    if let Some(aid) = state.with_session_required(
        session,
        "Wallet session changed while inspecting reusable anchor",
        |service| {
            let policy = state
                .get_or_load_security_policy(service, password)
                .map_err(FrontendError::from)?;
            let lifecycle = state
                .get_or_load_internal_lifecycle(service, password)
                .map_err(FrontendError::from)?;
            let offenders = state.get_or_load_server_offender_list(service, password)?;
            let top_pk = candidates.first().map(|c| c.server.lock_pub);
            let reused = top_pk.and_then(|pk| {
                find_reusable_online_series_anchor(
                    service,
                    &policy,
                    &lifecycle,
                    &offenders,
                    deletable_ms,
                    Some(pk),
                    password,
                )
            });
            Ok(reused.map(|(aid, _)| aid))
        },
    )? {
        return Ok(Some(AssembledSingleAnchor { anchor_id: aid }));
    }

    let is_online = state.sync_control_snapshot().is_online;
    let saw_permanent_rejection = if is_online || force_reprobe {
        let (minted_opt, rejected) = mint_and_register_single_anchor(
            state,
            session,
            &client,
            req_quarter,
            candidates,
            password,
        )
        .await?;
        if let Some(minted) = minted_opt {
            return Ok(Some(minted));
        }
        rejected
    } else {
        false
    };

    let offline_reused = state.with_session_required(
        session,
        "Wallet session changed while checking offline reusable anchor",
        |service| {
            let policy = state
                .get_or_load_security_policy(service, password)
                .map_err(FrontendError::from)?;
            let lifecycle = state
                .get_or_load_internal_lifecycle(service, password)
                .map_err(FrontendError::from)?;
            let offenders = state.get_or_load_server_offender_list(service, password)?;
            Ok(find_reusable_offline_anchor(
                service,
                &policy,
                &lifecycle,
                &offenders,
                deletable_ms,
                None,
                password,
            )
            .map(|(aid, _)| aid))
        },
    )?;
    if let Some(aid) = offline_reused {
        return Ok(Some(AssembledSingleAnchor { anchor_id: aid }));
    }
    if !saw_permanent_rejection {
        return assemble_deferred_offline_single_anchor(
            state,
            session,
            req_quarter,
            None,
            password,
        );
    }
    Ok(None)
}

/// Assembles a fresh single-server `AnchorManifest` for a guaranteed voucher (`bound_root_slot`).
/// Own private servers remain selectable (surfaced via `is_creator_own_server`); the guarantor
/// independently verifies anchor trust upon signature request.
pub(crate) async fn assemble_bound_single_anchor_manifest(
    state: &AppState,
    session: &crate::session::SessionToken,
    deletable_ms: u64,
    selected_lock_pub: Option<&str>,
    force_reprobe: bool,
    password: Option<&str>,
) -> Result<Option<BoundSingleAnchorSetup>, FrontendError> {
    let explicit_lock_pub = parse_selected_lock_pub(selected_lock_pub)?;
    let req_quarter = required_retention_quarter(deletable_ms)?;
    let client = sync_client::create_sync_probe_client();

    let is_online = state.sync_control_snapshot().is_online;
    let mut offline_deferred = false;
    let chosen = if !is_online && !force_reprobe {
        let fallback = collect_ordered_candidates_from_cache(
            state,
            session,
            req_quarter,
            explicit_lock_pub,
            true,
            password,
        )?
        .into_iter()
        .next();
        match fallback {
            Some(cached) => {
                offline_deferred = true;
                cached
            }
            None => {
                if explicit_lock_pub.is_some() {
                    return Err(FrontendError::with_code(
                        "error.voucher.selectedLockServerUnavailable",
                        "Selected protection server is unavailable or does not cover voucher lifetime",
                    ));
                }
                return Ok(None);
            }
        }
    } else {
        let candidates = gather_ordered_candidates(
            state,
            session,
            &client,
            req_quarter,
            explicit_lock_pub,
            force_reprobe,
            password,
        )
        .await?;
        match candidates.into_iter().next() {
            Some(live) => live,
            None => {
                let fallback = collect_ordered_candidates_from_cache(
                    state,
                    session,
                    req_quarter,
                    explicit_lock_pub,
                    true,
                    password,
                )?
                .into_iter()
                .next();
                match fallback {
                    Some(cached) => {
                        offline_deferred = true;
                        cached
                    }
                    None => {
                        if explicit_lock_pub.is_some() {
                            return Err(FrontendError::with_code(
                                "error.voucher.selectedLockServerUnavailable",
                                "Selected protection server is unavailable or does not cover voucher lifetime",
                            ));
                        }
                        return Ok(None);
                    }
                }
            }
        }
    };

    let issued_at_ms = sync_client::current_unix_timestamp()
        .saturating_mul(1000)
        .max(1);
    let (anchor_nonce, creator_root_pub) = state.with_session_required(
        session,
        "Wallet session changed before deriving bound anchor root key",
        |service| {
            service
                .with_wallet_and_identity(|_, identity| {
                    let mut nonce = [0u8; 32];
                    rand::rngs::OsRng.fill_bytes(&mut nonce);
                    let mig_sk =
                        human_money_core::services::l2_gateway::derive_anchor_root_signing_key(
                            identity, &nonce,
                        )?;
                    Ok::<_, human_money_core::Error>((nonce, mig_sk.verifying_key().to_bytes()))
                })
                .map_err(FrontendError::from)?
                .map_err(FrontendError::from)
        },
    )?;

    let manifest = AnchorManifest {
        server: chosen.server.clone(),
        creator_root_pub,
        issued_at_ms,
        retain_until_quarter: req_quarter,
    };
    let anchor_id = state.with_session_required(
        session,
        "Wallet session changed before registering bound anchor template",
        |service| {
            service
                .register_l2_anchor_template_with_nonce(
                    manifest.clone(),
                    Vec::new(),
                    Some(&anchor_nonce),
                    password,
                )
                .map_err(FrontendError::from)
        },
    )?;

    if offline_deferred {
        state.wake_sync_coordinator(crate::state::SyncWakeRequest {
            lock_refresh: true,
            ..Default::default()
        });
    }

    Ok(Some(BoundSingleAnchorSetup {
        anchor_id,
        manifest,
        auth: chosen.auth,
        allow_pow_tickets: chosen.allow_pow_tickets,
        ticket_pow_bits: chosen.ticket_pow_bits,
        offline_deferred,
    }))
}

/// Fetches and registers the bound `GenesisTicket` after the guaranteed voucher's `init.t_id`
/// exists, binding the ticket strictly to `root_slot`.
pub(crate) async fn fetch_and_register_bound_ticket_for_voucher(
    state: &AppState,
    session: &crate::session::SessionToken,
    setup: BoundSingleAnchorSetup,
    init_t_id: &str,
    password: Option<&str>,
) {
    let Ok(init_ds) =
        human_money_core::services::crypto::decode_bs58_fixed::<32>(init_t_id, "init.t_id")
    else {
        return;
    };
    let root_slot = human_money_core::humoco_proto::derive_slot(&setup.anchor_id, &init_ds);
    let client = sync_client::create_sync_probe_client();
    let Ok(ticket) = fetch_ticket_for_server(
        &client,
        &setup.manifest.server,
        setup.anchor_id,
        setup.manifest.retain_until_quarter,
        Some(root_slot),
        setup.auth,
        setup.allow_pow_tickets,
        setup.ticket_pow_bits,
    )
    .await
    else {
        state.wake_sync_coordinator(crate::state::SyncWakeRequest {
            lock_refresh: true,
            ..Default::default()
        });
        return;
    };

    let _ = state.with_session(session, |service| {
        service
            .register_l2_genesis_tickets(setup.anchor_id, vec![ticket], password)
            .map_err(FrontendError::from)
    });
}

pub(crate) async fn prewarm_offline_anchor_if_missing(
    state: &AppState,
    session: &crate::session::SessionToken,
    client: &reqwest::Client,
    password: Option<&str>,
) {
    let deletable_ms = sync_client::current_unix_timestamp()
        .saturating_add(365 * 86_400)
        .saturating_mul(1000);
    let Ok(req_quarter) = required_retention_quarter(deletable_ms) else {
        return;
    };
    let already_ready = state
        .with_session(session, |service| {
            let policy = state
                .get_or_load_security_policy(service, password)
                .map_err(FrontendError::from)?;
            let lifecycle = state
                .get_or_load_internal_lifecycle(service, password)
                .map_err(FrontendError::from)?;
            let offenders = state.get_or_load_server_offender_list(service, password)?;
            Ok::<bool, FrontendError>(
                find_reusable_online_series_anchor(
                    service,
                    &policy,
                    &lifecycle,
                    &offenders,
                    deletable_ms,
                    None,
                    password,
                )
                .is_some(),
            )
        })
        .ok()
        .flatten()
        .unwrap_or(false);
    if already_ready {
        return;
    }
    let Ok(candidates) =
        gather_ordered_candidates(state, session, client, req_quarter, None, false, password).await
    else {
        return;
    };
    let _ =
        mint_and_register_single_anchor(state, session, client, req_quarter, candidates, password)
            .await;
}

/// Fetches missing bound `GenesisTicket`s for creator-owned active/incomplete vouchers
/// created offline without a ticket. Bounded to 10 vouchers per pass and 5s per fetch.
/// Returns the number of vouchers that still need a ticket after this pass.
pub(crate) async fn backfill_missing_genesis_tickets_for_owned_vouchers(
    state: &AppState,
    session: &crate::session::SessionToken,
    client: &reqwest::Client,
    password: Option<&str>,
) -> usize {
    const MAX_BACKFILL_PER_PASS: usize = 10;
    let plan = state.with_session(session, |service| {
        let policy = state
            .get_or_load_security_policy(service, password)
            .map_err(FrontendError::from)?;
        let lifecycle = state
            .get_or_load_internal_lifecycle(service, password)
            .map_err(FrontendError::from)?;
        let offenders = state.get_or_load_server_offender_list(service, password)?;
        let own_desc_opt = state.get_or_load_own_sync_descriptor(service, password)?;
        let own_sunset_opt = state
            .get_or_load_own_sync_sunset_at(service, password)
            .ok()
            .flatten();

        let pending = service
            .with_wallet(|w| {
                let mut seen_anchors = std::collections::HashSet::new();
                let mut items = Vec::new();
                for inst in w.voucher_store.vouchers.values() {
                    if !matches!(
                        inst.status,
                        human_money_core::wallet::instance::VoucherStatus::Active
                            | human_money_core::wallet::instance::VoucherStatus::Incomplete { .. }
                    ) {
                        continue;
                    }
                    let Some(anchor_id) = inst.voucher.layer2_anchor else {
                        continue;
                    };
                    let anchor_hex = hex::encode(anchor_id);
                    if !seen_anchors.insert(anchor_hex.clone()) {
                        continue;
                    }
                    if !w.profile.l2_anchor_nonces.contains_key(&anchor_hex) {
                        continue;
                    }
                    let Some(manifest) = w.profile.l2_anchor_manifests.get(&anchor_hex).cloned()
                    else {
                        continue;
                    };
                    let Some(init_tx) = inst.voucher.transactions.first() else {
                        continue;
                    };
                    let Ok(ds) =
                        human_money_core::services::l2_gateway::derive_challenge_tag_bytes(init_tx)
                    else {
                        continue;
                    };
                    let root_slot = human_money_core::humoco_proto::derive_slot(&anchor_id, &ds);
                    let already_covered = w
                        .profile
                        .l2_genesis_tickets
                        .get(&anchor_hex)
                        .is_some_and(|tickets| {
                            tickets.iter().any(|t| {
                                human_money_core::services::l2_gateway::is_valid_genesis_ticket_for_manifest_and_slots(
                                    t,
                                    &anchor_id,
                                    &manifest,
                                    &[root_slot],
                                )
                            })
                        });
                    if already_covered {
                        continue;
                    }
                    items.push((anchor_id, manifest, root_slot));
                }
                items
            })
            .map_err(FrontendError::from)?;

        let mut deferred_offline_remaining = 0usize;
        let mut runnable_jobs = Vec::new();
        for (anchor_id, manifest, root_slot) in pending {
            let lock_hex = hex::encode(manifest.server.lock_pub);
            if crate::l2_lifecycle::is_server_key_revoked(
                &offenders,
                &manifest.server.lock_pub,
                Some(&manifest.server.admin_pub),
            ) {
                continue;
            }
            let Some(probe) = lifecycle.l2_probe_cache.get(&lock_hex) else {
                continue;
            };
            if is_probe_draining_or_revoked(probe, &policy, own_desc_opt.as_ref(), own_sunset_opt) {
                continue;
            }
            if !probe.passed {
                if probe.is_cached_offline_eligible() {
                    deferred_offline_remaining += 1;
                }
                continue;
            }
            if !probe.delegation_valid {
                continue;
            }
            let Ok(Some(auth)) = resolve_ticket_auth_for_server(service, &policy, probe, password)
            else {
                continue;
            };
            runnable_jobs.push((
                anchor_id,
                manifest,
                root_slot,
                auth,
                probe.allow_pow_tickets,
                probe.ticket_pow_bits,
            ));
        }
        let runnable_total = runnable_jobs.len();
        Ok::<_, FrontendError>((deferred_offline_remaining, runnable_total, runnable_jobs))
    });

    let Ok(Some((deferred_offline_remaining, runnable_total, runnable_jobs))) = plan else {
        return 0;
    };
    let mut fetched = 0usize;
    for (anchor_id, manifest, root_slot, auth, allow_pow, pow_bits) in
        runnable_jobs.into_iter().take(MAX_BACKFILL_PER_PASS)
    {
        let res = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            fetch_ticket_for_server(
                client,
                &manifest.server,
                anchor_id,
                manifest.retain_until_quarter,
                Some(root_slot),
                auth,
                allow_pow,
                pow_bits,
            ),
        )
        .await;
        if let Ok(Ok(ticket)) = res {
            if matches!(
                state.with_session(session, |service| {
                    service
                        .register_l2_genesis_tickets(anchor_id, vec![ticket], password)
                        .map_err(FrontendError::from)
                }),
                Ok(Some(_))
            ) {
                fetched += 1;
            }
        }
    }
    deferred_offline_remaining.saturating_add(runnable_total.saturating_sub(fetched))
}

pub(crate) async fn prewarm_l2_checkout_impl(state: &AppState) -> Result<(), FrontendError> {
    let (session, resolved_pw) =
        state.authorize_and_begin_session_secret(crate::state::RequiredAccess::Unlocked, None)?;
    let pw = resolved_pw.as_deref().map(String::as_str);
    let sources = state.with_session_required(
        &session,
        "Wallet session changed before L2 prewarm",
        |service| {
            let policy = state
                .get_or_load_security_policy(service, pw)
                .map_err(FrontendError::from)?;
            Ok(collect_known_sync_sources(state, service, &policy, pw))
        },
    )?;
    let client = sync_client::create_sync_probe_client();
    let _ = super::overview::probe_known_sync_sources_into_cache(
        state, &session, &client, &sources, pw,
    )
    .await;
    prewarm_offline_anchor_if_missing(state, &session, &client, pw).await;
    Ok(())
}
