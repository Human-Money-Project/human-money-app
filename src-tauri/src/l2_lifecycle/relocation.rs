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
    normalize_sync_url, resolve_server_locator, upsert_verified_lock_probe,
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

/// Validates a signed same-`lock_pub` relocation notice and replacement probe, updating `probe_cache`
/// without revoking `expected_srv.lock_pub`, and returning the normalized verified probe on update.
///
/// Supports arbitrary multi-hop relocations (`v1 -> v2 -> v3`) by verifying `notice` against the
/// currently resolved locator `cur_w` from `probe_cache` (as well as Genesis `expected_srv.write_url`).
pub(crate) fn try_apply_relocation_from_notice(
    probe_cache: &mut BTreeMap<String, FrontendLockServerProbeResult>,
    expected_srv: &ServerEntry,
    notice: &SyncRevocationNotice,
    replacement_probe: FrontendLockServerProbeResult,
) -> Option<FrontendLockServerProbeResult> {
    let admin_hex = hex::encode(expected_srv.admin_pub);
    let lock_hex = hex::encode(expected_srv.lock_pub);
    let (cur_w, cur_r) = resolve_server_locator(expected_srv, probe_cache);
    if !verify_relocation_notice_for_server(notice, &admin_hex, &cur_w, &expected_srv.write_url) {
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
        || (rep_w == normalize_sync_url(&cur_w) && rep_r == normalize_sync_url(&cur_r))
        || normalize_sync_url(&replacement_probe.write_url) != rep_w
        || normalize_sync_url(&replacement_probe.read_url) != rep_r
    {
        return None;
    }
    let cur_issued_at = probe_cache
        .get(&lock_hex)
        .and_then(|c| c.delegation.as_ref())
        .map(|d| d.issued_at)
        .unwrap_or(expected_srv.locator_issued_at)
        .max(expected_srv.locator_issued_at);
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

pub(crate) async fn try_follow_relocation_notice(
    client: &reqwest::Client,
    probe_cache: &mut BTreeMap<String, FrontendLockServerProbeResult>,
    expected_srv: &ServerEntry,
    notice: &SyncRevocationNotice,
) -> Option<FrontendLockServerProbeResult> {
    let admin_hex = hex::encode(expected_srv.admin_pub);
    let lock_hex = hex::encode(expected_srv.lock_pub);
    let (cur_w, cur_r) = resolve_server_locator(expected_srv, probe_cache);
    if !verify_relocation_notice_for_server(notice, &admin_hex, &cur_w, &expected_srv.write_url) {
        return None;
    }
    let rep = notice.replacement.as_ref()?;
    if !rep.drop_pub.trim().eq_ignore_ascii_case(&admin_hex)
        || sync_client::validate_sync_url(rep.write_url.trim()).is_err()
        || sync_client::validate_sync_read_url(rep.read_url.trim()).is_err()
    {
        return None;
    }
    let rep_w = normalize_sync_url(&rep.write_url);
    let rep_r = normalize_sync_url(&rep.read_url);
    if rep_w == normalize_sync_url(&cur_w) && rep_r == normalize_sync_url(&cur_r) {
        return None;
    }
    let cur_issued_at = probe_cache
        .get(&lock_hex)
        .and_then(|c| c.delegation.as_ref())
        .map(|d| d.issued_at)
        .unwrap_or(expected_srv.locator_issued_at)
        .max(expected_srv.locator_issued_at);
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
    try_apply_relocation_from_notice(probe_cache, expected_srv, notice, rep_probe)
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
    password: Option<&str>,
) -> Result<Option<AnchorManifest>, FrontendError> {
    let anchor_hex = hex::encode(anchor_id);
    let (base_opt, security_policy, lifecycle, offenders, card_store, address_book_opt) = state
        .with_session_required(
            session,
            "Wallet session changed during locator refresh",
            |service| {
                let security_policy = state
                    .get_or_load_security_policy(service, password)
                    .map_err(FrontendError::from)?;
                let lifecycle = state
                    .get_or_load_internal_lifecycle(service, password)
                    .map_err(FrontendError::from)?;
                let offenders = state.get_or_load_server_offender_list(service, password)?;
                let local_manifest = service
                    .with_wallet(|w| w.profile.l2_anchor_manifests.get(&anchor_hex).cloned())
                    .map_err(FrontendError::from)?
                    .filter(|m| m.verify_anchor_id(anchor_id).is_ok());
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
                    local_manifest,
                    security_policy,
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

    if updated || !probe_cache_deltas.is_empty() {
        state.with_session_required(
            session,
            "Wallet session changed before saving relocated anchor manifest",
            |service| {
                if updated {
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
}
