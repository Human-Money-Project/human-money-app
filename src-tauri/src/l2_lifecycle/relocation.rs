//! Pubkey-pinned domain relocation without committee rotation.
//!
//! A lock server keeps its immutable `(admin_pub, lock_pub)` identity in the static
//! `AnchorManifest` and may relocate to a new domain by signing a newer
//! `HUMOCO-LOCK-DELEGATE-V1` delegation (and optionally publishing a signed
//! `SyncRevocationNotice` with `replacement` pointing to the new domain).

use std::collections::{BTreeMap, HashSet};

use human_money_core::humoco_proto::{AnchorManifest, ServerEntry};
use humoco_market::CardStore;

use crate::models::{FrontendAddressBook, FrontendError};
use crate::services::common::{
    normalize_sync_url, resolve_best_verified_delegation, upsert_verified_lock_probe,
};
use crate::state::{
    load_store_opt, load_store_or_default, AppState, STORE_ADDRESS_BOOK, STORE_MARKET_CARDS,
};
use crate::sync_client::{self, FrontendLockServerProbeResult, SyncRevocationNotice};

use super::offenders::is_server_key_revoked;

/// Verifies that `notice` was signed by `admin_hex` for either the currently resolved server URL
/// `cur_w` (required for 2-hop relocations `v1 -> v2 -> v3`) or the original manifest URL
/// `expected_srv.write_url` (for 1-hop notices from Genesis).
fn verify_relocation_notice_for_server(
    notice: &SyncRevocationNotice,
    admin_hex: &str,
    cur_w: &str,
    genesis_w: &str,
) -> bool {
    if sync_client::verify_revocation_notice(notice, admin_hex, cur_w).is_ok() {
        return true;
    }
    normalize_sync_url(cur_w) != normalize_sync_url(genesis_w)
        && sync_client::verify_revocation_notice(notice, admin_hex, genesis_w).is_ok()
}

const MAX_RELOCATION_HOPS: usize = 3;

fn try_apply_relocation_inner(
    probe_cache: &mut BTreeMap<String, FrontendLockServerProbeResult>,
    expected_srv: &ServerEntry,
    notice: &SyncRevocationNotice,
    cur_w: &str,
    cur_r: &str,
    cur_issued_at: u64,
    replacement_probe: FrontendLockServerProbeResult,
) -> Option<FrontendLockServerProbeResult> {
    let admin_hex = hex::encode(expected_srv.admin_pub);
    let lock_hex = hex::encode(expected_srv.lock_pub);
    if !verify_relocation_notice_for_server(notice, &admin_hex, cur_w, &expected_srv.write_url) {
        return None;
    }
    let rep = notice.replacement.as_ref()?;
    if !rep.drop_pub.trim().eq_ignore_ascii_case(&admin_hex)
        || sync_client::validate_sync_url(rep.write_url.trim()).is_err()
        || sync_client::validate_sync_read_url(rep.read_url.trim()).is_err()
    {
        return None;
    }
    if !replacement_probe.delegation_valid || !replacement_probe.passed {
        return None;
    }
    if !replacement_probe
        .lock_pub
        .trim()
        .eq_ignore_ascii_case(&lock_hex)
        || !replacement_probe
            .admin_pub
            .trim()
            .eq_ignore_ascii_case(&admin_hex)
    {
        return None;
    }
    let rep_w = normalize_sync_url(&rep.write_url);
    let rep_r = normalize_sync_url(&rep.read_url);
    if rep_w.is_empty()
        || rep_r.is_empty()
        || (rep_w == normalize_sync_url(cur_w) && rep_r == normalize_sync_url(cur_r))
        || normalize_sync_url(&replacement_probe.write_url) != rep_w
        || normalize_sync_url(&replacement_probe.read_url) != rep_r
    {
        return None;
    }
    if !replacement_probe.delegation.as_ref().is_some_and(|d| {
        normalize_sync_url(&d.write_url) == rep_w
            && normalize_sync_url(&d.read_url) == rep_r
            && d.issued_at > cur_issued_at
            && crate::services::common::is_valid_delegation_for_entry(expected_srv, d)
    }) {
        return None;
    }
    upsert_verified_lock_probe(probe_cache, replacement_probe);
    probe_cache
        .get(&lock_hex)
        .filter(|c| {
            c.passed
                && c.delegation_valid
                && normalize_sync_url(&c.write_url) == rep_w
                && normalize_sync_url(&c.read_url) == rep_r
        })
        .cloned()
}

/// Validates a signed same-`lock_pub` relocation notice and replacement probe, updating `probe_cache`
/// without revoking `expected_srv.lock_pub`, and returning the normalized verified probe on update.
///
/// Supports arbitrary multi-hop relocations (`v1 -> v2 -> v3`) by verifying `notice` against the
/// currently resolved locator `cur_w` from `probe_cache` (as well as Genesis `expected_srv.write_url`).
#[cfg(test)]
pub(crate) fn try_apply_relocation_from_notice(
    probe_cache: &mut BTreeMap<String, FrontendLockServerProbeResult>,
    expected_srv: &ServerEntry,
    notice: &SyncRevocationNotice,
    replacement_probe: FrontendLockServerProbeResult,
) -> Option<FrontendLockServerProbeResult> {
    let (cur_w, cur_r, cur_issued_at) =
        match resolve_best_verified_delegation(expected_srv, probe_cache, None) {
            Some(d) => (d.write_url, d.read_url, d.issued_at),
            None => (
                expected_srv.write_url.clone(),
                expected_srv.read_url.clone(),
                expected_srv.locator_issued_at,
            ),
        };
    try_apply_relocation_inner(
        probe_cache,
        expected_srv,
        notice,
        &cur_w,
        &cur_r,
        cur_issued_at,
        replacement_probe,
    )
}

pub(crate) async fn try_follow_relocation_notice(
    client: &reqwest::Client,
    probe_cache: &mut BTreeMap<String, FrontendLockServerProbeResult>,
    expected_srv: &ServerEntry,
    notice: &SyncRevocationNotice,
) -> Option<FrontendLockServerProbeResult> {
    let admin_hex = hex::encode(expected_srv.admin_pub);
    let lock_hex = hex::encode(expected_srv.lock_pub);
    let (mut cur_old_w, mut cur_r, cur_issued_at) =
        match resolve_best_verified_delegation(expected_srv, probe_cache, None) {
            Some(d) => (d.write_url, d.read_url, d.issued_at),
            None => (
                expected_srv.write_url.clone(),
                expected_srv.read_url.clone(),
                expected_srv.locator_issued_at,
            ),
        };
    let mut cur_notice = notice.clone();
    let mut seen_urls: HashSet<String> = HashSet::from([normalize_sync_url(&cur_old_w)]);

    for _hop in 0..MAX_RELOCATION_HOPS {
        if !verify_relocation_notice_for_server(
            &cur_notice,
            &admin_hex,
            &cur_old_w,
            &expected_srv.write_url,
        ) {
            return None;
        }
        let rep = cur_notice.replacement.as_ref()?;
        if !rep.drop_pub.trim().eq_ignore_ascii_case(&admin_hex)
            || sync_client::validate_sync_url(rep.write_url.trim()).is_err()
            || sync_client::validate_sync_read_url(rep.read_url.trim()).is_err()
        {
            return None;
        }
        let rep_w = normalize_sync_url(&rep.write_url);
        let rep_r = normalize_sync_url(&rep.read_url);
        if rep_w.is_empty()
            || rep_r.is_empty()
            || (rep_w == normalize_sync_url(&cur_old_w) && rep_r == normalize_sync_url(&cur_r))
            || !seen_urls.insert(rep_w.clone())
        {
            return None;
        }
        let max_allowed_issued_at = sync_client::current_unix_timestamp()
            .saturating_add(sync_client::MAX_LOCK_DELEGATION_FUTURE_SKEW_SECS);
        if let Some(cached) = probe_cache.get(&lock_hex) {
            if cached.passed
                && cached.delegation_valid
                && normalize_sync_url(&cached.write_url) == rep_w
                && normalize_sync_url(&cached.read_url) == rep_r
                && cached.delegation.as_ref().is_some_and(|d| {
                    d.issued_at > cur_issued_at
                        && d.issued_at <= max_allowed_issued_at
                        && crate::services::common::is_valid_delegation_for_entry(expected_srv, d)
                })
            {
                return Some(cached.clone());
            }
        }
        let Ok(rep_probe) = tokio::time::timeout(
            std::time::Duration::from_secs(3),
            sync_client::probe_lock_server(client, &rep.write_url, Some(&admin_hex)),
        )
        .await
        else {
            return None;
        };
        if let Some(applied) = try_apply_relocation_inner(
            probe_cache,
            expected_srv,
            &cur_notice,
            &cur_old_w,
            &cur_r,
            cur_issued_at,
            rep_probe,
        ) {
            return Some(applied);
        }
        // Intermediate hop may itself have relocated: inspect ?info once for a chained revocation notice.
        let Ok(Ok(info)) = tokio::time::timeout(
            std::time::Duration::from_secs(3),
            sync_client::fetch_sync_info(client, &rep.write_url),
        )
        .await
        else {
            return None;
        };
        let Some(next_notice) = info.revocation.filter(|r| r.replacement.is_some()) else {
            return None;
        };
        cur_old_w = rep.write_url.trim().to_string();
        cur_r = rep.read_url.trim().to_string();
        cur_notice = next_notice;
    }
    None
}

/// Applies a verified newer `FrontendLockServerProbeResult` (carrying a signed
/// `HUMOCO-LOCK-DELEGATE-V1` delegation with strictly higher `locator_issued_at`) onto a matching
/// server entry in `manifest`, returning `Some(updated_manifest)` only when a locator actually
/// advanced and `updated_manifest.verify_anchor_id(&anchor_id)` succeeds.
pub(crate) fn apply_probe_to_manifest_locator(
    manifest: &AnchorManifest,
    probe: &FrontendLockServerProbeResult,
) -> Option<AnchorManifest> {
    let candidate_entry = probe.to_server_entry()?;
    let max_allowed_issued_at = sync_client::current_unix_timestamp()
        .saturating_add(sync_client::MAX_LOCK_DELEGATION_FUTURE_SKEW_SECS);
    if candidate_entry.locator_issued_at > max_allowed_issued_at {
        return None;
    }
    let anchor_id = manifest.anchor_id().ok()?;
    let mut updated = manifest.clone();
    let mut changed = false;
    for srv in &mut updated.servers {
        if srv.lock_pub == candidate_entry.lock_pub
            && srv.admin_pub == candidate_entry.admin_pub
            && candidate_entry.locator_issued_at > srv.locator_issued_at
        {
            *srv = candidate_entry.clone();
            changed = true;
            break;
        }
    }
    if !changed {
        return None;
    }
    updated.verify_anchor_id(&anchor_id).ok()?;
    Some(updated)
}

fn push_unique_write_url(out: &mut Vec<String>, seen: &mut HashSet<String>, raw: &str) {
    let trimmed = raw.trim();
    if trimmed.is_empty() || sync_client::validate_sync_url(trimmed).is_err() {
        return;
    }
    let norm = normalize_sync_url(trimmed);
    if seen.insert(norm) {
        out.push(trimmed.to_string());
    }
}

/// Refreshes outdated server locators in `wallet.profile.l2_anchor_manifests[anchor_id]` by
/// checking cached probes and known Sync URLs (configured syncs, contact cards, address book)
/// for a matching `(admin_pub, lock_pub)` with a newer signed `HUMOCO-LOCK-DELEGATE-V1` delegation.
///
/// Never changes committee membership or `anchor_id`; persists any verified newer locator via
/// `update_l2_anchor_manifest` so outgoing bundles propagate the updated URLs automatically.
pub(crate) async fn refresh_manifest_locators_from_known_sources(
    state: &AppState,
    session: &crate::session::SessionToken,
    client: &reqwest::Client,
    anchor_id: &[u8; 32],
    base_manifest: Option<&AnchorManifest>,
    password: Option<&str>,
) -> Result<Option<AnchorManifest>, FrontendError> {
    let anchor_hex = hex::encode(anchor_id);
    let (
        base_opt,
        had_local_manifest,
        security_policy,
        own_sync_opt,
        lifecycle,
        offenders,
        card_store,
        address_book_opt,
    ) = state.with_session_required(
        session,
        "Wallet session changed during locator refresh",
        |service| {
            let security_policy = state
                .get_or_load_security_policy(service, password)
                .map_err(FrontendError::from)?;
            let own_sync_opt = state
                .get_or_load_own_sync_descriptor(service, password)
                .ok()
                .flatten();
            let lifecycle = state
                .get_or_load_internal_lifecycle(service, password)
                .map_err(FrontendError::from)?;
            let offenders = state.get_or_load_server_offender_list(service, password)?;
            let local_manifest = service
                .with_wallet(|w| w.profile.l2_anchor_manifests.get(&anchor_hex).cloned())
                .map_err(FrontendError::from)?
                .filter(|m| m.verify_anchor_id(anchor_id).is_ok());
            let had_local_manifest = local_manifest.is_some();
            let base_opt = local_manifest.or_else(|| {
                base_manifest
                    .filter(|m| m.verify_anchor_id(anchor_id).is_ok())
                    .cloned()
            });
            let card_store: CardStore =
                load_store_or_default(service, STORE_MARKET_CARDS, password)
                    .map_err(FrontendError::from)?;
            let address_book_opt: Option<FrontendAddressBook> =
                match state.read_cache_slot_for_service(service, |c| &c.contacts) {
                    Some(cached) => Some(cached),
                    None => load_store_opt(service, STORE_ADDRESS_BOOK, password)
                        .map_err(FrontendError::from)?,
                };
            Ok((
                base_opt,
                had_local_manifest,
                security_policy,
                own_sync_opt,
                lifecycle,
                offenders,
                card_store,
                address_book_opt,
            ))
        },
    )?;

    let Some(mut manifest) = base_opt else {
        return Ok(None);
    };
    let mut updated = false;
    let mut probe_cache_deltas: Vec<FrontendLockServerProbeResult> = Vec::new();

    // 1. Fast path: apply any already-verified newer delegation in `l2_probe_cache`.
    for srv in &manifest.servers.clone() {
        if is_server_key_revoked(&offenders, &srv.lock_pub, Some(&srv.admin_pub)) {
            continue;
        }
        let lock_hex = hex::encode(srv.lock_pub);
        if let Some(cached) = lifecycle.l2_probe_cache.get(&lock_hex) {
            if let Some(newer) = apply_probe_to_manifest_locator(&manifest, cached) {
                manifest = newer;
                updated = true;
            }
        }
    }

    // 2. Collect candidate write_urls matching any manifest server's `admin_pub` from known sources.
    let mut urls_by_admin: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut seen_by_admin: BTreeMap<String, HashSet<String>> = BTreeMap::new();
    let manifest_admins: HashSet<String> = manifest
        .servers
        .iter()
        .filter(|s| !is_server_key_revoked(&offenders, &s.lock_pub, Some(&s.admin_pub)))
        .map(|s| hex::encode(s.admin_pub))
        .collect();

    let mut add_candidate = |admin_hex: &str, write_url: &str| {
        let admin_lower = admin_hex.trim().to_ascii_lowercase();
        if !manifest_admins.contains(&admin_lower) {
            return;
        }
        let out = urls_by_admin.entry(admin_lower.clone()).or_default();
        let seen = seen_by_admin.entry(admin_lower).or_default();
        push_unique_write_url(out, seen, write_url);
    };

    if let Some(ref own) = own_sync_opt {
        add_candidate(&own.drop_pub, &own.write_url);
    }
    for s in &security_policy.public_syncs {
        if s.enabled && s.status != "revoked" {
            add_candidate(&s.drop_pub, &s.write_url);
        }
    }
    for d in &security_policy.market_selected_syncs {
        add_candidate(&d.drop_pub, &d.write_url);
    }
    for stored in card_store.cards.values() {
        for d in &stored.card.payload.drops {
            add_candidate(&d.drop_pub, &d.write_url);
        }
    }
    if let Some(ref book) = address_book_opt {
        for contact in book.contacts.values() {
            for sync in &contact.syncs {
                if sync.status != "revoked" {
                    add_candidate(&sync.drop_pub, &sync.write_url);
                }
            }
        }
    }

    // 3. Probe candidate URLs for matching servers when they differ from current manifest URL.
    for srv in &manifest.servers.clone() {
        let admin_hex = hex::encode(srv.admin_pub);
        let cur_norm = normalize_sync_url(&srv.write_url);
        let Some(candidates) = urls_by_admin.get(&admin_hex) else {
            continue;
        };
        for url in candidates {
            if normalize_sync_url(url) == cur_norm {
                continue;
            }
            let Ok(probe) = tokio::time::timeout(
                std::time::Duration::from_secs(3),
                sync_client::probe_lock_server(client, url, Some(&admin_hex)),
            )
            .await
            else {
                continue;
            };
            if probe.passed && probe.delegation_valid {
                if let Some(newer) = apply_probe_to_manifest_locator(&manifest, &probe) {
                    manifest = newer;
                    updated = true;
                    probe_cache_deltas.push(probe);
                }
            }
        }
    }

    if (updated && had_local_manifest) || !probe_cache_deltas.is_empty() {
        state.with_session_required(
            session,
            "Wallet session changed before saving relocated anchor manifest",
            |service| {
                if updated && had_local_manifest {
                    service
                        .update_l2_anchor_manifest(manifest.clone(), password)
                        .map_err(FrontendError::from)?;
                }
                if !probe_cache_deltas.is_empty() {
                    let mut fresh_lc = state
                        .get_or_load_internal_lifecycle(service, password)
                        .map_err(FrontendError::from)?;
                    let mut changed = false;
                    for probe in probe_cache_deltas {
                        changed |= upsert_verified_lock_probe(&mut fresh_lc.l2_probe_cache, probe);
                    }
                    if changed {
                        state
                            .save_internal_lifecycle(service, fresh_lc, password)
                            .map_err(FrontendError::from)?;
                    }
                }
                Ok(())
            },
        )?;
    }

    Ok(Some(manifest))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::SigningKey;
    use human_money_core::humoco_proto::encode_quarter;

    fn make_probe(
        admin_sk: &SigningKey,
        lock_pub: [u8; 32],
        write_url: &str,
        read_url: &str,
        issued_at: u64,
    ) -> FrontendLockServerProbeResult {
        let del = sync_client::signed_lock_delegation_dto_for_test(
            admin_sk, lock_pub, write_url, read_url, issued_at,
        );
        FrontendLockServerProbeResult {
            write_url: write_url.to_string(),
            read_url: read_url.to_string(),
            drop_pub: del.admin_pub.clone(),
            admin_pub: del.admin_pub.clone(),
            lock_pub: del.lock_pub.clone(),
            delegation_valid: true,
            waf_probe_passed: true,
            selftest_passed: true,
            key_leak_safe: true,
            passed: true,
            latency_ms: 5,
            max_retention_quarter: encode_quarter(2035, 4).unwrap(),
            pow_base_bits: 0,
            allow_pow_tickets: false,
            ticket_pow_bits: 0,
            inode_warning: false,
            used_inodes: 0,
            max_inodes: 1000,
            max_entries_per_bucket: None,
            max_entries_per_bound_bucket: None,
            probed_at_secs: issued_at,
            delegation: Some(del),
            error: None,
        }
    }

    #[test]
    fn two_hop_domain_relocation_v1_v2_v3_and_manifest_persistence_succeeds() {
        let admin_sk = SigningKey::from_bytes(&[0x31; 32]);
        let wrong_sk = SigningKey::from_bytes(&[0x32; 32]);
        let lock_sk = SigningKey::from_bytes(&[0x33; 32]);
        let creator_sk = SigningKey::from_bytes(&[0x34; 32]);
        let lock_pub = lock_sk.verifying_key().to_bytes();
        let admin_hex = hex::encode(admin_sk.verifying_key().to_bytes());
        let retain_q = encode_quarter(2035, 4).unwrap();

        let v1_w = "https://v1.verein.example/sync.php";
        let v1_r = "https://v1.verein.example/d";
        let v2_w = "https://v2.verein.example/sync.php";
        let v2_r = "https://v2.verein.example/d";
        let v3_w = "https://v3.verein.example/sync.php";
        let v3_r = "https://v3.verein.example/d";

        let srv_v1 = sync_client::signed_server_entry_for_test(v1_w, v1_r, &admin_sk, lock_pub);
        let manifest_v1 = AnchorManifest {
            threshold: 1,
            servers: vec![srv_v1.clone()],
            creator_root_pub: creator_sk.verifying_key().to_bytes(),
            issued_at_ms: 1_760_000_000_000,
            retain_until_quarter: retain_q,
        };
        let aid = manifest_v1.anchor_id().unwrap();
        let mut cache = BTreeMap::new();

        // Hop 1: v1 -> v2
        let notice_1_to_2 = sync_client::sign_revocation_notice(
            &admin_sk,
            v1_w,
            1_760_100_000,
            1_760_100_000,
            Some("relocated to v2".to_string()),
            Some(sync_client::SyncReplacementTarget {
                write_url: v2_w.to_string(),
                read_url: v2_r.to_string(),
                drop_pub: admin_hex.clone(),
            }),
        )
        .unwrap();
        let probe_v2 = make_probe(&admin_sk, lock_pub, v2_w, v2_r, 1_760_100_010);
        let applied_v2 =
            try_apply_relocation_from_notice(&mut cache, &srv_v1, &notice_1_to_2, probe_v2)
                .expect("1-hop relocation v1 -> v2 must succeed");
        assert_eq!(applied_v2.write_url, v2_w);

        let manifest_v2 = apply_probe_to_manifest_locator(&manifest_v1, &applied_v2)
            .expect("manifest must update to v2");
        assert_eq!(manifest_v2.anchor_id().unwrap(), aid);
        assert_eq!(manifest_v2.servers[0].write_url, v2_w);

        // Negative control: forged notice signed by wrong admin key must be rejected
        let forged_notice = sync_client::sign_revocation_notice(
            &wrong_sk,
            v2_w,
            1_760_200_000,
            1_760_200_000,
            Some("evil hijack".to_string()),
            Some(sync_client::SyncReplacementTarget {
                write_url: "https://evil.example/sync.php".to_string(),
                read_url: "https://evil.example/d".to_string(),
                drop_pub: admin_hex.clone(),
            }),
        )
        .unwrap();
        let probe_evil = make_probe(
            &wrong_sk,
            lock_pub,
            "https://evil.example/sync.php",
            "https://evil.example/d",
            1_760_200_010,
        );
        assert!(
            try_apply_relocation_from_notice(&mut cache, &srv_v1, &forged_notice, probe_evil)
                .is_none(),
            "forged relocation notice must be rejected"
        );

        // Hop 2: v2 -> v3 verified against resolved `cur_w = v2_w` even when caller passes Genesis `srv_v1`!
        let notice_2_to_3 = sync_client::sign_revocation_notice(
            &admin_sk,
            v2_w,
            1_760_300_000,
            1_760_300_000,
            Some("relocated to v3".to_string()),
            Some(sync_client::SyncReplacementTarget {
                write_url: v3_w.to_string(),
                read_url: v3_r.to_string(),
                drop_pub: admin_hex,
            }),
        )
        .unwrap();
        let probe_v3 = make_probe(&admin_sk, lock_pub, v3_w, v3_r, 1_760_300_010);
        let applied_v3 =
            try_apply_relocation_from_notice(&mut cache, &srv_v1, &notice_2_to_3, probe_v3)
                .expect("2-hop relocation v1 -> v2 -> v3 must verify against resolved cur_w = v2");
        assert_eq!(applied_v3.write_url, v3_w);

        let manifest_v3 = apply_probe_to_manifest_locator(&manifest_v2, &applied_v3)
            .expect("manifest must advance to v3 preserving anchor_id");
        assert_eq!(manifest_v3.anchor_id().unwrap(), aid);
        assert_eq!(manifest_v3.servers[0].write_url, v3_w);

        // Finding #2: future-skewed delegation (> now + 7200s) must be rejected in BOTH
        // `verify_lock_delegation` and `apply_probe_to_manifest_locator`.
        let far_future_ts = sync_client::current_unix_timestamp()
            + sync_client::MAX_LOCK_DELEGATION_FUTURE_SKEW_SECS
            + 600;
        let probe_future = make_probe(
            &admin_sk,
            lock_pub,
            "https://future.example/sync.php",
            "https://future.example/d",
            far_future_ts,
        );
        assert!(
            !sync_client::verify_lock_delegation(
                &probe_future.lock_pub,
                probe_future.delegation.as_ref().unwrap(),
                Some(&probe_future.admin_pub),
            ),
            "future-skewed delegation must fail verify_lock_delegation"
        );
        assert!(
            apply_probe_to_manifest_locator(&manifest_v3, &probe_future).is_none(),
            "future-skewed delegation must never poison AnchorManifest locators"
        );
    }

    async fn spawn_bound_info_server<F>(build_info: F) -> (String, tokio::task::JoinHandle<()>)
    where
        F: FnOnce(&str) -> String,
    {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let base_url = format!("http://127.0.0.1:{}/sync.php", port);
        let body_json = build_info(&base_url);
        let handle = tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let body = body_json.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let resp = if req.contains("?info") {
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            body.len(),
                            body
                        )
                    } else {
                        "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                            .to_string()
                    };
                    if let Err(err) = sock.write_all(resp.as_bytes()).await {
                        log::debug!("mock server write failed: {}", err);
                    }
                });
            }
        });
        (base_url, handle)
    }

    fn healthy_c_info_payloads(
        admin_sk: &SigningKey,
        lock_sk: &SigningKey,
        c_write: &str,
        c_read: &str,
        now_ts: u64,
    ) -> (String, String) {
        use ed25519_dalek::Signer;
        use sha2::Digest;

        let lock_pub = lock_sk.verifying_key().to_bytes();
        let lock_hex = hex::encode(lock_pub);
        let admin_hex = hex::encode(admin_sk.verifying_key().as_bytes());
        let retain_q = encode_quarter(2035, 4).unwrap();
        let c_del = sync_client::signed_lock_delegation_dto_for_test(
            admin_sk,
            lock_pub,
            c_write,
            c_read,
            now_ts + 20,
        );
        let checks = sync_client::SyncLockSelftestChecksDto {
            ext_sodium: "pass".into(),
            sha3_256: "pass".into(),
            atomic_link_eexist: "pass".into(),
            fsync: "pass".into(),
            ignore_user_abort: "pass".into(),
            storage_writable: "pass".into(),
            inode_budget: "pass".into(),
            fastcgi_finish_request: "pass".into(),
        };
        let digest = hex::encode(sha2::Sha256::digest(
            b"pass,pass,pass,pass,pass,pass,pass,pass,50000",
        ));
        let st_msg = format!(
            "HUMOCO-LOCK-SELFTEST-V1\nrust\n{}\n{}\n1\n{}",
            now_ts, lock_hex, digest
        );
        let selftest = sync_client::SyncLockSelftestReportDto {
            runtime: "rust".into(),
            checked_at: now_ts,
            lock_pub: lock_hex.clone(),
            php_version: None,
            checks,
            free_inodes: 50_000,
            all_passed: true,
            sig: hex::encode(lock_sk.sign(st_msg.as_bytes()).to_bytes()),
        };
        let info_json = serde_json::to_string(&serde_json::json!({
            "drop_pub": admin_hex,
            "read_url": c_read,
            "lock": {
                "lock_pub": lock_hex,
                "max_retention_quarter": retain_q,
                "pow_base_bits": 12,
                "ticket_pow_bits": 12,
                "delegation": c_del,
                "selftest": selftest,
            }
        }))
        .unwrap();
        let selftest_json = serde_json::to_string(&selftest).unwrap();
        (info_json, selftest_json)
    }

    async fn spawn_healthy_lock_server(
        admin_sk: SigningKey,
        lock_sk: SigningKey,
        now_ts: u64,
    ) -> (String, String, tokio::task::JoinHandle<()>) {
        use ed25519_dalek::Signer;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let write_url = format!("http://127.0.0.1:{}/sync.php", port);
        let read_url = format!("http://127.0.0.1:{}/d", port);
        let (info_json, selftest_json) =
            healthy_c_info_payloads(&admin_sk, &lock_sk, &write_url, &read_url, now_ts);
        let lock_hex = hex::encode(lock_sk.verifying_key().to_bytes());
        let handle = tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let info = info_json.clone();
                let st = selftest_json.clone();
                let lsk = lock_sk.clone();
                let lhex = lock_hex.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let (status, body) = if req.starts_with("POST ") && req.contains("?lock") {
                        let raw_body = req.split("\r\n\r\n").nth(1).unwrap_or("{}");
                        let parsed: serde_json::Value =
                            serde_json::from_str(raw_body).unwrap_or_default();
                        let nonce = parsed["client_nonce"]
                            .as_str()
                            .unwrap_or("")
                            .to_ascii_lowercase();
                        let msg = format!("HUMOCO-LOCK-PROBE-V1\n{}\n{}\n{}", lhex, nonce, now_ts);
                        let sig = hex::encode(lsk.sign(msg.as_bytes()).to_bytes());
                        let json = serde_json::to_string(&serde_json::json!({
                            "probe_ok": true,
                            "lock_pub": lhex,
                            "client_nonce": nonce,
                            "server_time": now_ts,
                            "sig": sig,
                        }))
                        .unwrap();
                        ("200 OK", json)
                    } else if req.contains("?lock_selftest") {
                        ("200 OK", st)
                    } else if req.contains("?info") {
                        ("200 OK", info)
                    } else {
                        ("404 Not Found", String::new())
                    };
                    let resp = format!(
                        "HTTP/1.1 {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        status,
                        body.len(),
                        body
                    );
                    if let Err(err) = sock.write_all(resp.as_bytes()).await {
                        log::debug!("mock server write failed: {}", err);
                    }
                });
            }
        });
        (write_url, read_url, handle)
    }

    #[tokio::test]
    async fn f08a_try_follow_relocation_notice_follows_two_hop_chain() {
        let admin_sk = SigningKey::from_bytes(&[0x51; 32]);
        let lock_sk = SigningKey::from_bytes(&[0x52; 32]);
        let lock_pub = lock_sk.verifying_key().to_bytes();
        let admin_hex = hex::encode(admin_sk.verifying_key().to_bytes());
        let now_ts = sync_client::current_unix_timestamp();

        let (c_write, c_read, c_handle) =
            spawn_healthy_lock_server(admin_sk.clone(), lock_sk.clone(), now_ts).await;
        let (b_write, b_handle) = spawn_bound_info_server(|bw| {
            let notice = sync_client::sign_revocation_notice(
                &admin_sk,
                bw,
                now_ts,
                now_ts,
                Some("hop B->C".to_string()),
                Some(sync_client::SyncReplacementTarget {
                    write_url: c_write.clone(),
                    read_url: c_read.clone(),
                    drop_pub: admin_hex.clone(),
                }),
            )
            .unwrap();
            serde_json::to_string(&serde_json::json!({
                "drop_pub": admin_hex,
                "read_url": "https://hop-b.example/d",
                "revocation": notice,
            }))
            .unwrap()
        })
        .await;

        let srv_a = sync_client::signed_server_entry_for_test(
            "https://origin-a.example/sync.php",
            "https://origin-a.example/d",
            &admin_sk,
            lock_pub,
        );
        let a_to_b = sync_client::sign_revocation_notice(
            &admin_sk,
            &srv_a.write_url,
            now_ts,
            now_ts,
            Some("hop A->B".to_string()),
            Some(sync_client::SyncReplacementTarget {
                write_url: b_write,
                read_url: "https://hop-b.example/d".to_string(),
                drop_pub: admin_hex,
            }),
        )
        .unwrap();

        let client = sync_client::create_sync_probe_client();
        let mut cache = BTreeMap::new();
        let resolved = try_follow_relocation_notice(&client, &mut cache, &srv_a, &a_to_b)
            .await
            .expect("F08a: two-hop relocation A->B->C must resolve to C");
        assert_eq!(resolved.write_url, c_write);
        assert_eq!(resolved.read_url, c_read);

        c_handle.abort();
        b_handle.abort();
    }

    #[tokio::test]
    async fn f08a_try_follow_relocation_notice_breaks_cycles() {
        let admin_sk = SigningKey::from_bytes(&[0x53; 32]);
        let lock_pub = SigningKey::from_bytes(&[0x54; 32])
            .verifying_key()
            .to_bytes();
        let admin_hex = hex::encode(admin_sk.verifying_key().to_bytes());
        let now_ts = sync_client::current_unix_timestamp();

        let (x_write, x_handle) = spawn_bound_info_server(|_| {
            serde_json::to_string(&serde_json::json!({
                "drop_pub": admin_hex,
                "read_url": "https://cyc-x.example/d",
            }))
            .unwrap()
        })
        .await;
        let srv_x = sync_client::signed_server_entry_for_test(
            &x_write,
            "https://cyc-x.example/d",
            &admin_sk,
            lock_pub,
        );
        let (y_write, y_handle) = spawn_bound_info_server(|yw| {
            let notice = sync_client::sign_revocation_notice(
                &admin_sk,
                yw,
                now_ts,
                now_ts,
                Some("cycle Y->X".to_string()),
                Some(sync_client::SyncReplacementTarget {
                    write_url: x_write.clone(),
                    read_url: "https://cyc-x.example/d".to_string(),
                    drop_pub: admin_hex.clone(),
                }),
            )
            .unwrap();
            serde_json::to_string(&serde_json::json!({
                "drop_pub": admin_hex,
                "read_url": "https://cyc-y.example/d",
                "revocation": notice,
            }))
            .unwrap()
        })
        .await;
        let x_to_y = sync_client::sign_revocation_notice(
            &admin_sk,
            &x_write,
            now_ts,
            now_ts,
            Some("cycle X->Y".to_string()),
            Some(sync_client::SyncReplacementTarget {
                write_url: y_write,
                read_url: "https://cyc-y.example/d".to_string(),
                drop_pub: admin_hex,
            }),
        )
        .unwrap();

        let client = sync_client::create_sync_probe_client();
        let mut cyc_cache = BTreeMap::new();
        assert!(
            try_follow_relocation_notice(&client, &mut cyc_cache, &srv_x, &x_to_y)
                .await
                .is_none(),
            "F08a: relocation cycle X->Y->X must break cleanly and return None"
        );

        x_handle.abort();
        y_handle.abort();
    }

    #[tokio::test]
    async fn f08b_refresh_manifest_locators_uses_base_manifest_fallback_and_own_sync_without_saving_absent_manifest(
    ) {
        let dir = crate::services::fs_helpers::TempDirGuard(crate::test_support::temp_test_dir(
            "f08b_refresh",
        ));
        let pw = "pw";
        let (mut svc, _) = human_money_core::test_utils::setup_service_with_profile(
            &dir.0,
            &human_money_core::test_utils::ACTORS.alice,
            "Alice",
            pw,
        );
        svc.unlock_session(pw, 600).unwrap();

        let admin_sk = SigningKey::from_bytes(&[0x61; 32]);
        let lock_sk = SigningKey::from_bytes(&[0x62; 32]);
        let lock_pub = lock_sk.verifying_key().to_bytes();
        let retain_q = encode_quarter(2035, 4).unwrap();
        let old_srv = sync_client::signed_server_entry_for_test(
            "https://old-own.example/sync.php",
            "https://old-own.example/d",
            &admin_sk,
            lock_pub,
        );
        let base_manifest = AnchorManifest {
            threshold: 1,
            servers: vec![old_srv],
            creator_root_pub: SigningKey::from_bytes(&[0x12; 32])
                .verifying_key()
                .to_bytes(),
            issued_at_ms: 1_760_000_000_000,
            retain_until_quarter: retain_q,
        };
        let aid = base_manifest.anchor_id().unwrap();
        let aid_hex = hex::encode(aid);

        // Pre-populate probe cache with newer delegation while wallet does NOT yet store the manifest
        let newer_probe = make_probe(
            &admin_sk,
            lock_pub,
            "https://new-own.example/sync.php",
            "https://new-own.example/d",
            sync_client::current_unix_timestamp(),
        );
        let state = AppState::new(svc);
        let session = {
            let mut s = state.lock_service().unwrap();
            let mut lc = state
                .get_or_load_internal_lifecycle(&mut s, Some(pw))
                .unwrap();
            upsert_verified_lock_probe(&mut lc.l2_probe_cache, newer_probe);
            state.save_internal_lifecycle(&mut s, lc, Some(pw)).unwrap();
            assert!(s
                .with_wallet(|w| !w.profile.l2_anchor_manifests.contains_key(&aid_hex))
                .unwrap());
            state.session_token_for_service(&s).unwrap()
        };

        let client = sync_client::create_sync_probe_client();
        let refreshed = refresh_manifest_locators_from_known_sources(
            &state,
            &session,
            &client,
            &aid,
            Some(&base_manifest),
            Some(pw),
        )
        .await
        .unwrap()
        .expect("F08b: base_manifest fallback must yield updated manifest");
        assert_eq!(
            refreshed.servers[0].write_url,
            "https://new-own.example/sync.php"
        );
        assert_eq!(refreshed.anchor_id().unwrap(), aid);

        // Must NOT persist absent manifest into wallet.profile.l2_anchor_manifests
        let stored_in_wallet = state
            .lock_service()
            .unwrap()
            .with_wallet(|w| w.profile.l2_anchor_manifests.contains_key(&aid_hex))
            .unwrap();
        assert!(
            !stored_in_wallet,
            "F08b: base_manifest fallback must not inject an unowned manifest into wallet storage"
        );
    }
}
