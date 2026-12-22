use crate::models::FrontendError;
use crate::services::fs_helpers::collect_custom_standards;
use crate::settings::InternalLifecycleState;
use crate::AppState;
use human_money_core::app_service::AppService;
use human_money_core::humoco_proto::crypto::DEFAULT_LOCK_POW_BASE_BITS;
use human_money_core::models::voucher_standard_definition::VoucherStandardDefinition;
use human_money_core::FileVoucherArchive;
use std::collections::HashMap;
use tauri::Manager;

/// Extracted wallet identity components frequently needed by sync/post/backup operations.
pub(crate) struct SyncIdentityContext {
    pub my_did: String,
    pub my_ed_sk: ed25519_dalek::SigningKey,
    pub master_seed: zeroize::Zeroizing<[u8; 32]>,
}

impl SyncIdentityContext {
    pub(crate) fn from_service(
        service: &AppService,
        password: Option<&str>,
    ) -> Result<Self, FrontendError> {
        service
            .with_authorized_identity(
                human_money_core::AccessMode::DailyPay,
                password,
                |_w, id| {
                    let my_ed_sk = id.signing_key.clone();
                    let master_seed = zeroize::Zeroizing::new(my_ed_sk.to_bytes());
                    Self {
                        my_did: id.user_id.clone(),
                        my_ed_sk,
                        master_seed,
                    }
                },
            )
            .map_err(FrontendError::from)
    }
}

/// Returns the 32-byte wallet Ed25519 master seed from an authorized `AppService`.
pub(crate) fn get_wallet_master_seed(
    service: &mut AppService,
    password: Option<&str>,
) -> Result<zeroize::Zeroizing<[u8; 32]>, FrontendError> {
    let signing_key = service
        .with_authorized_identity(
            human_money_core::AccessMode::DailyPay,
            password,
            |_w, id| id.signing_key.clone(),
        )
        .map_err(FrontendError::from)?;
    Ok(zeroize::Zeroizing::new(signing_key.to_bytes()))
}

pub(crate) use crate::services::sync_endpoints::{canonical_drop_pub_hex, normalize_sync_url};

/// Canonical deletable user-data blob slot channels hosted on a Postbox endpoint (`DELETE ?channel=...`).
/// Excludes `"post"`, which uses queue/ACK lifecycle (`POST ?post_ack`) and rejects `DELETE` with HTTP 400.
pub(crate) const DELETABLE_BLOB_SLOT_CHANNELS: [&str; 5] =
    ["card", "card_delta", "wot", "backup", "backup_delta"];

/// Capability probe channels (`HEAD ?channel=<ch>`) supported by Drop/Sync endpoints.
pub(crate) const AUTH_CAPABILITY_CHANNELS: [&str; 5] = ["card", "wot", "backup", "post", "lock"];

/// Unifies direct public-sync and stealth drop-channel signing across `sync`, `post`, and `backup`.
pub(crate) struct DropChannelSigner<'a> {
    pub master_seed: &'a [u8; 32],
    pub my_ed_sk: &'a ed25519_dalek::SigningKey,
    pub drop_desc: &'a humoco_market::DropDescriptor,
}

impl<'a> DropChannelSigner<'a> {
    pub(crate) fn new(
        master_seed: &'a [u8; 32],
        my_ed_sk: &'a ed25519_dalek::SigningKey,
        drop_desc: &'a humoco_market::DropDescriptor,
    ) -> Self {
        Self {
            master_seed,
            my_ed_sk,
            drop_desc,
        }
    }

    pub(crate) fn from_identity(
        id: &'a SyncIdentityContext,
        drop_desc: &'a humoco_market::DropDescriptor,
    ) -> Self {
        Self::new(&id.master_seed, &id.my_ed_sk, drop_desc)
    }

    pub(crate) fn is_public_slot(&self) -> bool {
        self.drop_desc
            .slot_id
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
    }

    pub(crate) fn derive_slot_pubkey(&self) -> Result<String, String> {
        if self.is_public_slot() {
            let (_, r_vk, _) = humoco_market::derive_public_drop_keypair(
                self.master_seed,
                &self.drop_desc.drop_pub,
            )
            .map_err(|e| format!("Public sync key derivation error: {}", e))?;
            Ok(hex::encode(r_vk.as_bytes()))
        } else {
            humoco_market::derive_member_stealth_pubkey(self.my_ed_sk, &self.drop_desc.drop_pub)
                .map_err(|e| format!("Stealth pubkey derivation error: {}", e))
        }
    }

    pub(crate) fn sign_request_now(
        &self,
        method: &str,
        channel: &str,
        nonce: &str,
        payload: &[u8],
    ) -> Result<humoco_market::SignedDropHeaders, String> {
        self.sign_request(
            method,
            channel,
            crate::sync_client::current_unix_timestamp(),
            nonce,
            payload,
        )
    }

    pub(crate) fn sign_request(
        &self,
        method: &str,
        channel: &str,
        now_secs: u64,
        nonce: &str,
        payload: &[u8],
    ) -> Result<humoco_market::SignedDropHeaders, String> {
        if self.is_public_slot() {
            let (r_sk, _, _) = humoco_market::derive_public_drop_keypair(
                self.master_seed,
                &self.drop_desc.drop_pub,
            )
            .map_err(|e| format!("Public drop key derivation error: {}", e))?;
            humoco_market::sign_member_request_direct(
                &r_sk, method, channel, now_secs, nonce, payload,
            )
            .map_err(|e| format!("Direct signing error: {}", e))
        } else {
            humoco_market::sign_member_request_stealth(
                self.my_ed_sk,
                &self.drop_desc.drop_pub,
                method,
                channel,
                now_secs,
                nonce,
                payload,
            )
            .map_err(|e| format!("Stealth signing error: {}", e))
        }
    }
}

/// Compares two User IDs after strict syntax/checksum validation.
pub(crate) fn are_dids_equal(a: &str, b: &str) -> bool {
    match (
        human_money_core::ValidatedUserId::parse(a),
        human_money_core::ValidatedUserId::parse(b),
    ) {
        (Ok(va), Ok(vb)) => va.as_str() == vb.as_str(),
        _ => false,
    }
}

/// Built-in voucher standard TOMLs embedded directly in the binary (works identically on Desktop & Android).
pub(crate) const BUNDLED_VOUCHER_STANDARD_ENTRIES: &[(&str, &str)] = &[
    (
        "freetaler_v1",
        include_str!("../../../voucher_standards/freetaler_v1/standard.toml"),
    ),
    (
        "freetalent_v1",
        include_str!("../../../voucher_standards/freetalent_v1/standard.toml"),
    ),
];

/// Single source of truth determining whether a bundled voucher standard should replace an
/// installed/supplied definition with the same UUID:
/// - Same immutable `logic_hash`: replace only when `bundled_revision > installed_revision`.
/// - Different immutable `logic_hash`: replace only when both definitions are `test_only`.
pub(crate) fn should_bundled_replace_installed(
    installed_logic_hash: &str,
    installed_revision: u64,
    installed_test_only: bool,
    bundled_logic_hash: &str,
    bundled_revision: u64,
    bundled_test_only: bool,
) -> bool {
    if installed_logic_hash == bundled_logic_hash {
        bundled_revision > installed_revision
    } else {
        installed_test_only && bundled_test_only
    }
}

/// Loads built-in (`freetaler_v1`), caller-supplied, and custom voucher standard TOMLs.
pub(crate) fn load_all_standard_tomls(
    app: Option<&tauri::AppHandle>,
    extra: Option<&HashMap<String, String>>,
) -> HashMap<String, String> {
    let mut map: HashMap<String, String> = HashMap::new();
    let mut bundled_meta: HashMap<String, (String, u64, bool)> = HashMap::new();
    for &(_slug, raw_toml) in BUNDLED_VOUCHER_STANDARD_ENTRIES {
        if let Ok((std, logic_hash)) = VoucherStandardDefinition::from_toml(raw_toml) {
            let uuid = std.immutable.identity.uuid.clone();
            bundled_meta.insert(
                uuid.clone(),
                (
                    logic_hash,
                    std.mutable.revision,
                    std.immutable.features.test_only,
                ),
            );
            map.insert(uuid, raw_toml.to_string());
        }
    }
    #[cfg(test)]
    {
        if let Ok((minuto_def, logic_hash)) =
            VoucherStandardDefinition::from_toml(human_money_core::BUILTIN_MINUTO_V1_TOML)
        {
            let uuid = minuto_def.immutable.identity.uuid.clone();
            if let std::collections::hash_map::Entry::Vacant(e) = map.entry(uuid) {
                bundled_meta.insert(
                    e.key().clone(),
                    (
                        logic_hash,
                        minuto_def.mutable.revision,
                        minuto_def.immutable.features.test_only,
                    ),
                );
                e.insert(human_money_core::BUILTIN_MINUTO_V1_TOML.to_string());
            }
        }
        let reg_uuid = human_money_core::test_utils::REGULAR_TEST_STANDARD
            .0
            .immutable
            .identity
            .uuid
            .clone();
        if let std::collections::hash_map::Entry::Vacant(e) = map.entry(reg_uuid) {
            let reg_toml = human_money_core::test_utils::REGULAR_TEST_STANDARD_TOML.clone();
            if let Ok((reg_def, logic_hash)) = VoucherStandardDefinition::from_toml(&reg_toml) {
                bundled_meta.insert(
                    e.key().clone(),
                    (
                        logic_hash,
                        reg_def.mutable.revision,
                        reg_def.immutable.features.test_only,
                    ),
                );
                e.insert(reg_toml);
            }
        }
    }
    let maybe_insert_candidate = |map: &mut HashMap<String, String>, uuid: String, toml: String| {
        if let Some((b_hash, b_rev, b_test_only)) = bundled_meta.get(&uuid) {
            if let Ok((cand_def, cand_hash)) = VoucherStandardDefinition::from_toml(&toml) {
                if !should_bundled_replace_installed(
                    &cand_hash,
                    cand_def.mutable.revision,
                    cand_def.immutable.features.test_only,
                    b_hash,
                    *b_rev,
                    *b_test_only,
                ) {
                    map.insert(uuid, toml);
                }
            }
        } else {
            map.entry(uuid).or_insert(toml);
        }
    };
    if let Some(extra_map) = extra {
        let mut extra_entries: Vec<(&String, &String)> = extra_map.iter().collect();
        extra_entries.sort_by(|a, b| a.0.cmp(b.0));
        for (uuid, toml) in extra_entries {
            maybe_insert_candidate(&mut map, uuid.clone(), toml.clone());
        }
    }
    if let Some(a) = app {
        let mut custom: Vec<(String, String)> = collect_custom_standards(a).into_iter().collect();
        custom.sort_by(|a, b| a.0.cmp(&b.0));
        for (_id, toml) in custom {
            if let Ok((std, _)) = VoucherStandardDefinition::from_toml(&toml) {
                maybe_insert_candidate(&mut map, std.immutable.identity.uuid, toml);
            }
        }
    }
    map
}

/// Builds per-standard [`human_money_core::wallet::coin_selection::StandardSelectionRules`] from
/// all available standards (bundled + optional extra + optional custom standards on disk) so
/// balance aggregation and coin selection share one canonical rule map (`#20` / Law 4).
pub(crate) fn load_standard_selection_rules(
    app: Option<&tauri::AppHandle>,
    extra: Option<&HashMap<String, String>>,
) -> HashMap<String, human_money_core::wallet::coin_selection::StandardSelectionRules> {
    let combined_tomls = load_all_standard_tomls(app, extra);
    let mut standard_rules = HashMap::with_capacity(combined_tomls.len());
    for (uuid, toml_str) in combined_tomls {
        if let Ok((def, _)) = VoucherStandardDefinition::from_toml(&toml_str) {
            if let Ok(rules) =
                human_money_core::wallet::coin_selection::StandardSelectionRules::from_standard(
                    &def,
                )
            {
                standard_rules.insert(uuid, rules);
            }
        }
    }
    standard_rules
}

pub(crate) fn own_sync_to_frontend_descriptor(
    d: &humoco_market::DropDescriptor,
    own_sunset_at: Option<u64>,
) -> Option<crate::models::FrontendSyncDescriptor> {
    let now_secs = crate::sync_client::current_unix_timestamp();
    let mut fe: crate::models::FrontendSyncDescriptor = d.clone().into();
    if let Some(ts) = own_sunset_at {
        if ts <= now_secs {
            return None;
        }
        fe.status = "deprecating".to_string();
        fe.sunset_at = Some(ts);
    } else if fe.status.trim().is_empty() || fe.status.eq_ignore_ascii_case("unverified") {
        fe.status = "active".to_string();
    }
    Some(fe)
}

/// Loads the active or future-sunset own sync descriptor normalized for priority resolution.
pub(crate) fn load_active_own_sync_descriptor(
    state: &AppState,
    service: &mut AppService,
    password: Option<&str>,
) -> Option<crate::models::FrontendSyncDescriptor> {
    let desc = state
        .get_or_load_own_sync_descriptor(service, password)
        .ok()
        .flatten()?;
    let sunset = state
        .get_or_load_own_sync_sunset_at(service, password)
        .ok()
        .flatten();
    own_sync_to_frontend_descriptor(&desc, sunset)
}

/// Loads the own Postbox descriptor for inbox polling/ACK, preserving effectively revoked
/// endpoints (`status = "revoked"`, `sunset_at = Some(effective_at)`) so the 20-day relocation
/// grace window continues polling remaining inbound mail.
pub(crate) fn load_own_sync_descriptor_for_inbox_poll(
    service: &mut AppService,
    password: Option<&str>,
) -> Option<crate::models::FrontendSyncDescriptor> {
    let admin = crate::services::sync_engine::admin::load_stored_sync_admin_opt(service, password)
        .ok()
        .flatten()?;
    let now_secs = crate::sync_client::current_unix_timestamp();
    let mut fe: crate::models::FrontendSyncDescriptor = admin.descriptor.into();
    if let Some(rev) = admin.revocation {
        fe.sunset_at = Some(rev.effective_at);
        fe.status = if rev.effective_at <= now_secs {
            "revoked".to_string()
        } else {
            "deprecating".to_string()
        };
    } else if fe.status.trim().is_empty() || fe.status.eq_ignore_ascii_case("unverified") {
        fe.status = "active".to_string();
    }
    Some(fe)
}

/// Collects active/deprecating, non-revoked, non-paused URL-validated backup sync descriptors in
/// deterministic priority order (`sync_priority_urls` if customized, else healthy before `deprecating`,
/// `own` -> `market_selected_syncs` -> `public_syncs`), deduplicated by normalized `write_url`.
#[cfg(test)]
pub(crate) fn collect_backup_sync_targets(
    security_policy: &crate::settings::SecurityPolicy,
    own_sync_descriptor: Option<&humoco_market::DropDescriptor>,
    max_count: Option<usize>,
) -> Vec<humoco_market::DropDescriptor> {
    collect_backup_sync_targets_with_sunset(security_policy, own_sync_descriptor, None, max_count)
}

pub(crate) fn collect_backup_sync_targets_with_sunset(
    security_policy: &crate::settings::SecurityPolicy,
    own_sync_descriptor: Option<&humoco_market::DropDescriptor>,
    own_sunset_at: Option<u64>,
    max_count: Option<usize>,
) -> Vec<humoco_market::DropDescriptor> {
    let own_fe: Option<crate::models::FrontendSyncDescriptor> =
        own_sync_descriptor.and_then(|d| own_sync_to_frontend_descriptor(d, own_sunset_at));
    let resolved = crate::services::sync_endpoints::resolve_active_prioritized_sync_descriptors(
        security_policy,
        own_fe.as_ref(),
        &[],
        Some("backup"),
        max_count,
    );
    let mut targets = Vec::new();
    let mut seen_write_urls = std::collections::HashSet::new();
    for d in resolved {
        let norm_write = normalize_sync_url(&d.write_url);
        if norm_write.is_empty() || !seen_write_urls.insert(norm_write) {
            continue;
        }
        targets.push(d.into());
    }
    targets
}

/// Collects active backup sync targets for the current profile using cached policy/descriptor getters.
pub(crate) fn collect_backup_sync_targets_with_service(
    state: &AppState,
    service: &mut AppService,
    password: Option<&str>,
    max_count: Option<usize>,
) -> Result<Vec<humoco_market::DropDescriptor>, FrontendError> {
    let security_policy = state
        .get_or_load_security_policy(service, password)
        .map_err(FrontendError::from)?;
    let own_desc = state.get_or_load_own_sync_descriptor(service, password)?;
    let own_sunset = state.get_or_load_own_sync_sunset_at(service, password)?;
    Ok(collect_backup_sync_targets_with_sunset(
        &security_policy,
        own_desc.as_ref(),
        own_sunset,
        max_count,
    ))
}

/// Upserts a lock server probe keyed by lowercase 64-hex `lock_pub`, keeping verified
/// delegation metadata independent from live health/liveness observations so a newer failure or
/// revocation cannot be dropped while signed locators are never downgraded.
pub(crate) fn upsert_verified_lock_probe(
    cache: &mut std::collections::BTreeMap<
        String,
        crate::sync_client::FrontendLockServerProbeResult,
    >,
    mut probe: crate::sync_client::FrontendLockServerProbeResult,
) -> bool {
    let lock_key = probe.lock_pub.trim().to_ascii_lowercase();
    if human_money_core::humoco_proto::decode_hex_fixed::<32>(&lock_key).is_err() {
        return false;
    }
    probe.lock_pub = lock_key.clone();
    probe.admin_pub = probe.admin_pub.trim().to_ascii_lowercase();
    probe.drop_pub = probe.drop_pub.trim().to_ascii_lowercase();
    probe.pow_base_bits = probe
        .pow_base_bits
        .min(human_money_core::humoco_proto::crypto::MAX_LOCK_POW_BITS);
    probe.ticket_pow_bits = probe
        .ticket_pow_bits
        .min(human_money_core::humoco_proto::crypto::MAX_LOCK_POW_BITS);

    let Some(existing) = cache.get_mut(&lock_key) else {
        if probe.passed && probe.last_passed_at_secs == 0 {
            probe.last_passed_at_secs = probe.probed_at_secs.max(1);
        }
        cache.insert(lock_key, probe);
        return true;
    };

    let before = existing.clone();
    let incoming_del_valid = probe.delegation_valid && probe.delegation.is_some();
    let incoming_issued_at = probe.delegation.as_ref().map(|d| d.issued_at).unwrap_or(0);
    let existing_issued_at = existing
        .delegation
        .as_ref()
        .map(|d| d.issued_at)
        .unwrap_or(0);

    let update_delegation = if existing.delegation_valid {
        incoming_del_valid && incoming_issued_at >= existing_issued_at
    } else {
        incoming_del_valid
            || (!probe.delegation_valid && probe.probed_at_secs >= existing.probed_at_secs)
    };

    let server_responded_with_failure = !probe.passed
        && (!probe.read_url.trim().is_empty()
            || !probe.drop_pub.trim().is_empty()
            || probe.sunset_at.is_some()
            || probe.error.as_deref().is_some_and(|e| {
                let lower = e.to_ascii_lowercase();
                lower.contains("revoked")
                    || lower.contains("not enabled")
                    || [
                        "http 400", "http 401", "http 403", "http 404", "http 410", "http 422",
                    ]
                    .iter()
                    .any(|code| lower.contains(code))
            }));

    if update_delegation {
        if !probe.write_url.trim().is_empty() {
            existing.write_url = probe.write_url;
        }
        if !probe.read_url.trim().is_empty() {
            existing.read_url = probe.read_url;
        }
        if !probe.drop_pub.is_empty() {
            existing.drop_pub = probe.drop_pub;
        }
        if !probe.admin_pub.is_empty() {
            existing.admin_pub = probe.admin_pub;
        }
        existing.delegation_valid = probe.delegation_valid;
        existing.delegation = probe.delegation;
    }

    let update_health = if probe.probed_at_secs > existing.probed_at_secs {
        true
    } else if probe.probed_at_secs == existing.probed_at_secs {
        let existing_revoked_or_errored = !existing.passed && existing.error.is_some();
        if existing_revoked_or_errored && probe.passed {
            false
        } else {
            probe.passed || probe.error.is_some() || !existing.passed
        }
    } else {
        false
    };

    if update_health {
        existing.waf_probe_passed = probe.waf_probe_passed;
        existing.selftest_passed = probe.selftest_passed;
        existing.key_leak_safe = probe.key_leak_safe;
        existing.passed = probe.passed;
        existing.latency_ms = probe.latency_ms;
        if probe.max_retention_quarter > 0 || probe.delegation_valid {
            existing.max_retention_quarter = probe.max_retention_quarter;
            existing.pow_base_bits = probe.pow_base_bits;
            existing.allow_pow_tickets = probe.allow_pow_tickets;
            existing.ticket_pow_bits = probe.ticket_pow_bits;
            existing.inode_warning = probe.inode_warning;
            existing.used_inodes = probe.used_inodes;
            existing.max_inodes = probe.max_inodes;
        }
        existing.probed_at_secs = probe.probed_at_secs;
        existing.sunset_at = probe.sunset_at;
        existing.error = probe.error.clone();
        if probe.passed {
            existing.last_passed_at_secs = existing
                .last_passed_at_secs
                .max(probe.last_passed_at_secs.max(probe.probed_at_secs.max(1)));
        } else if server_responded_with_failure {
            existing.last_passed_at_secs = 0;
        }
    }

    *existing != before
}

/// Inserts or updates ONLY cryptographically verified locator/parameter metadata (`write_url`,
/// `read_url`, `drop_pub`, `admin_pub`, `delegation`, `max_retention_quarter`, `pow_base_bits`,
/// `allow_pow_tickets`, `ticket_pow_bits`, inode quotas) for a `lock_pub` without touching full
/// health-probe verdicts (`passed`, `waf_probe_passed`, `selftest_passed`, `key_leak_safe`, `error`).
pub(crate) fn upsert_verified_locator_only(
    cache: &mut std::collections::BTreeMap<
        String,
        crate::sync_client::FrontendLockServerProbeResult,
    >,
    mut probe: crate::sync_client::FrontendLockServerProbeResult,
) -> bool {
    let lock_key = probe.lock_pub.trim().to_ascii_lowercase();
    if human_money_core::humoco_proto::decode_hex_fixed::<32>(&lock_key).is_err()
        || !probe.delegation_valid
    {
        return false;
    }
    let Some(ref del) = probe.delegation else {
        return false;
    };
    probe.lock_pub = lock_key.clone();
    probe.admin_pub = probe.admin_pub.trim().to_ascii_lowercase();
    probe.drop_pub = probe.drop_pub.trim().to_ascii_lowercase();
    probe.pow_base_bits = probe
        .pow_base_bits
        .min(human_money_core::humoco_proto::crypto::MAX_LOCK_POW_BITS);
    probe.ticket_pow_bits = probe
        .ticket_pow_bits
        .min(human_money_core::humoco_proto::crypto::MAX_LOCK_POW_BITS);

    let expected_admin = (!probe.admin_pub.is_empty()).then_some(probe.admin_pub.as_str());
    if !del.lock_pub.trim().eq_ignore_ascii_case(&lock_key)
        || !crate::sync_client::verify_lock_delegation(&lock_key, del, expected_admin)
        || crate::sync_client::validate_sync_url(del.write_url.trim()).is_err()
        || crate::sync_client::validate_sync_read_url(del.read_url.trim()).is_err()
        || normalize_sync_url(&del.write_url) != normalize_sync_url(&probe.write_url)
        || normalize_sync_url(&del.read_url) != normalize_sync_url(&probe.read_url)
    {
        return false;
    }
    if probe.admin_pub.is_empty() {
        probe.admin_pub = del.admin_pub.trim().to_ascii_lowercase();
    }

    let Some(existing) = cache.get_mut(&lock_key) else {
        cache.insert(lock_key, probe);
        return true;
    };

    let before = existing.clone();
    let incoming_issued_at = probe.delegation.as_ref().map(|d| d.issued_at).unwrap_or(0);
    let existing_issued_at = existing
        .delegation
        .as_ref()
        .map(|d| d.issued_at)
        .unwrap_or(0);

    let delegation_fresh = !existing.delegation_valid || incoming_issued_at >= existing_issued_at;
    if delegation_fresh {
        if !probe.write_url.trim().is_empty() {
            existing.write_url = probe.write_url;
        }
        if !probe.read_url.trim().is_empty() {
            existing.read_url = probe.read_url;
        }
        if !probe.drop_pub.is_empty() {
            existing.drop_pub = probe.drop_pub;
        }
        if !probe.admin_pub.is_empty() {
            existing.admin_pub = probe.admin_pub;
        }
        existing.delegation_valid = probe.delegation_valid;
        existing.delegation = probe.delegation;
    }
    let can_update_caps = probe.max_retention_quarter > 0
        && probe.probed_at_secs >= existing.probed_at_secs
        && delegation_fresh
        && !(existing.passed && !probe.passed && existing.max_retention_quarter > 0);
    if can_update_caps {
        existing.max_retention_quarter = probe.max_retention_quarter;
        existing.pow_base_bits = probe.pow_base_bits;
        existing.allow_pow_tickets = probe.allow_pow_tickets;
        existing.ticket_pow_bits = probe.ticket_pow_bits;
        existing.inode_warning = probe.inode_warning;
        existing.used_inodes = probe.used_inodes;
        existing.max_inodes = probe.max_inodes;
    }
    if probe.probed_at_secs >= existing.probed_at_secs || probe.sunset_at.is_some() {
        existing.sunset_at = probe.sunset_at;
    }

    *existing != before
}

/// Verified 5-field lock delegation derived from a signed `ServerEntry`, `SyncLockDelegationDto`,
/// or `FrontendLockServerProbeResult`. Cannot be constructed without passing signature, key-binding,
/// timestamp, and SSRF URL checks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct VerifiedLockDelegation {
    pub admin_pub: [u8; 32],
    pub lock_pub: [u8; 32],
    pub write_url: String,
    pub read_url: String,
    pub issued_at: u64,
    pub sig: [u8; 64],
}

impl VerifiedLockDelegation {
    /// Verifies a `SyncLockDelegationDto` against `(expected_lock, expected_admin)`, timestamp
    /// bounds, and SSRF/URL policy.
    pub(crate) fn from_dto(
        del: &crate::sync_client::SyncLockDelegationDto,
        expected_lock: [u8; 32],
        expected_admin: [u8; 32],
    ) -> Option<Self> {
        let lock_hex = hex::encode(expected_lock);
        let admin_hex = hex::encode(expected_admin);
        if !crate::sync_client::verify_lock_delegation(&lock_hex, del, Some(&admin_hex)) {
            return None;
        }
        let sig = human_money_core::humoco_proto::decode_hex_fixed::<64>(del.sig.trim()).ok()?;
        Some(Self {
            admin_pub: expected_admin,
            lock_pub: expected_lock,
            write_url: del.write_url.trim().to_string(),
            read_url: del.read_url.trim().to_string(),
            issued_at: del.issued_at,
            sig,
        })
    }

    /// Verifies the embedded `HUMOCO-LOCK-DELEGATE-V1` delegation on a manifest `ServerEntry`.
    pub(crate) fn from_server_entry(
        entry: &human_money_core::humoco_proto::manifest::ServerEntry,
    ) -> Option<Self> {
        let dto = crate::sync_client::SyncLockDelegationDto {
            lock_pub: hex::encode(entry.lock_pub),
            admin_pub: hex::encode(entry.admin_pub),
            write_url: entry.write_url.clone(),
            read_url: entry.read_url.clone(),
            issued_at: entry.locator_issued_at,
            sig: hex::encode(entry.locator_sig),
        };
        Self::from_dto(&dto, entry.lock_pub, entry.admin_pub)
    }

    pub(crate) fn to_dto(&self) -> crate::sync_client::SyncLockDelegationDto {
        crate::sync_client::SyncLockDelegationDto {
            lock_pub: hex::encode(self.lock_pub),
            admin_pub: hex::encode(self.admin_pub),
            write_url: self.write_url.clone(),
            read_url: self.read_url.clone(),
            issued_at: self.issued_at,
            sig: hex::encode(self.sig),
        }
    }

    pub(crate) fn to_wot(&self) -> humoco_wot::WotLockDelegation {
        humoco_wot::WotLockDelegation {
            admin_pub: self.admin_pub,
            lock_pub: self.lock_pub,
            write_url: self.write_url.clone(),
            read_url: self.read_url.clone(),
            issued_at: self.issued_at,
            sig: self.sig,
        }
    }

    #[allow(dead_code)]
    pub(crate) fn to_server_entry(&self) -> human_money_core::humoco_proto::manifest::ServerEntry {
        human_money_core::humoco_proto::manifest::ServerEntry {
            write_url: self.write_url.clone(),
            read_url: self.read_url.clone(),
            admin_pub: self.admin_pub,
            lock_pub: self.lock_pub,
            locator_issued_at: self.issued_at,
            locator_sig: self.sig,
        }
    }
}

/// Resolves the newest cryptographically verified `VerifiedLockDelegation` across `entry`'s
/// signed locator, an optional extra `SyncLockDelegationDto`, and `probe_cache`.
/// Picks max `issued_at` so stale cache entries cannot downgrade a newer `ServerEntry` or
/// embedded delegation (tie-break: `probe_cache > extra > entry`).
pub(crate) fn resolve_best_verified_delegation(
    entry: &human_money_core::humoco_proto::manifest::ServerEntry,
    probe_cache: &std::collections::BTreeMap<
        String,
        crate::sync_client::FrontendLockServerProbeResult,
    >,
    extra: Option<&crate::sync_client::SyncLockDelegationDto>,
) -> Option<VerifiedLockDelegation> {
    let lock_hex = hex::encode(entry.lock_pub);
    let admin_hex = hex::encode(entry.admin_pub);
    let entry_cand = VerifiedLockDelegation::from_server_entry(entry);
    let extra_cand =
        extra.and_then(|d| VerifiedLockDelegation::from_dto(d, entry.lock_pub, entry.admin_pub));
    let cache_cand = probe_cache.get(&lock_hex).and_then(|probe| {
        if !probe.delegation_valid
            || !probe.lock_pub.trim().eq_ignore_ascii_case(&lock_hex)
            || !probe.admin_pub.trim().eq_ignore_ascii_case(&admin_hex)
        {
            return None;
        }
        let d = probe.delegation.as_ref()?;
        if normalize_sync_url(&d.write_url) != normalize_sync_url(&probe.write_url)
            || normalize_sync_url(&d.read_url) != normalize_sync_url(&probe.read_url)
        {
            return None;
        }
        VerifiedLockDelegation::from_dto(d, entry.lock_pub, entry.admin_pub)
    });

    let mut best: Option<VerifiedLockDelegation> = None;
    for cand in [entry_cand, extra_cand, cache_cand].into_iter().flatten() {
        let replace = best
            .as_ref()
            .is_none_or(|prev| cand.issued_at >= prev.issued_at);
        if replace {
            best = Some(cand);
        }
    }
    best
}

/// Resolves the verified live locator `(write_url, read_url)` for a manifest `ServerEntry` from
/// its signed `HUMOCO-LOCK-DELEGATE-V1` entry or a newer matching entry in `probe_cache`.
pub(crate) fn resolve_verified_server_locator(
    entry: &human_money_core::humoco_proto::manifest::ServerEntry,
    probe_cache: &std::collections::BTreeMap<
        String,
        crate::sync_client::FrontendLockServerProbeResult,
    >,
) -> Option<(String, String)> {
    resolve_best_verified_delegation(entry, probe_cache, None).map(|d| (d.write_url, d.read_url))
}

/// Cryptographically verifies a signed 5-field `LockDelegation` against a manifest `ServerEntry`
/// (`lock_pub`, `admin_pub`) and SSRF/URL validation rules.
pub(crate) fn is_valid_delegation_for_entry(
    entry: &human_money_core::humoco_proto::manifest::ServerEntry,
    del: &crate::sync_client::SyncLockDelegationDto,
) -> bool {
    VerifiedLockDelegation::from_dto(del, entry.lock_pub, entry.admin_pub).is_some()
}

/// Collects all cryptographically verified 5-field `LockDelegation`s from `probe_cache` matching
/// servers in `manifest` and serializes them as compact JSON for embedding in `.ask` / PoST requests.
pub(crate) fn collect_verified_delegations_for_manifest(
    manifest: &human_money_core::humoco_proto::manifest::AnchorManifest,
    probe_cache: &std::collections::BTreeMap<
        String,
        crate::sync_client::FrontendLockServerProbeResult,
    >,
) -> Option<String> {
    let mut delegations = Vec::new();
    let entry = &manifest.server;
    let lock_hex = hex::encode(entry.lock_pub);
    if let Some(probe) = probe_cache.get(&lock_hex) {
        if probe.delegation_valid {
            if let Some(ref del) = probe.delegation {
                if normalize_sync_url(&del.write_url) == normalize_sync_url(&probe.write_url)
                    && normalize_sync_url(&del.read_url) == normalize_sync_url(&probe.read_url)
                {
                    if let Some(verified) =
                        VerifiedLockDelegation::from_dto(del, entry.lock_pub, entry.admin_pub)
                    {
                        delegations.push(verified.to_dto());
                    }
                }
            }
        }
    }
    if delegations.is_empty() {
        None
    } else {
        serde_json::to_string(&delegations).ok()
    }
}

/// Parses and cryptographically verifies embedded 5-field `LockDelegation`s from JSON against `manifest.server`.
pub(crate) fn parse_and_verify_embedded_delegations(
    raw_json: Option<&str>,
    manifest: &human_money_core::humoco_proto::manifest::AnchorManifest,
) -> std::collections::BTreeMap<String, crate::sync_client::SyncLockDelegationDto> {
    let mut verified = std::collections::BTreeMap::new();
    let Some(raw) = raw_json
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 65_536)
    else {
        return verified;
    };
    let Ok(list) = serde_json::from_str::<Vec<crate::sync_client::SyncLockDelegationDto>>(raw)
    else {
        return verified;
    };
    let entry = &manifest.server;
    let entry_lock_hex = hex::encode(entry.lock_pub);
    for del in list {
        if entry_lock_hex.eq_ignore_ascii_case(del.lock_pub.trim()) {
            if let Some(v) = VerifiedLockDelegation::from_dto(&del, entry.lock_pub, entry.admin_pub)
            {
                let replace = verified.get(&entry_lock_hex).is_none_or(
                    |prev: &crate::sync_client::SyncLockDelegationDto| v.issued_at > prev.issued_at,
                );
                if replace {
                    verified.insert(entry_lock_hex.clone(), v.to_dto());
                }
            }
        }
    }
    verified
}

/// Resolves a verified server `(write_url, read_url)` using `ServerEntry`, local `probe_cache`,
/// and embedded delegations carried alongside an offline `.ask` request (highest `issued_at` wins).
pub(crate) fn resolve_locator_with_delegations(
    entry: &human_money_core::humoco_proto::manifest::ServerEntry,
    probe_cache: &std::collections::BTreeMap<
        String,
        crate::sync_client::FrontendLockServerProbeResult,
    >,
    embedded_delegations: &std::collections::BTreeMap<
        String,
        crate::sync_client::SyncLockDelegationDto,
    >,
) -> Option<(String, String)> {
    let extra = embedded_delegations.get(&hex::encode(entry.lock_pub));
    resolve_best_verified_delegation(entry, probe_cache, extra).map(|d| (d.write_url, d.read_url))
}

/// Resolves the live locator `(write_url, read_url)` for a manifest `ServerEntry`, preferring
/// any newer verified delegation/probe entry matching `(lock_pub, admin_pub)` in `probe_cache`.
pub(crate) fn resolve_server_locator(
    entry: &human_money_core::humoco_proto::manifest::ServerEntry,
    probe_cache: &std::collections::BTreeMap<
        String,
        crate::sync_client::FrontendLockServerProbeResult,
    >,
) -> (String, String) {
    resolve_verified_server_locator(entry, probe_cache)
        .unwrap_or_else(|| (entry.write_url.clone(), entry.read_url.clone()))
}

/// Computes the maximum `pow_base_bits` across verified probed lock servers identified by
/// `lock_pub`, clamped to `MAX_LOCK_POW_BITS`.
pub(crate) fn max_pow_base_bits_for_servers(
    lifecycle: &InternalLifecycleState,
    lock_pubs: impl IntoIterator<Item = [u8; 32]>,
) -> u32 {
    let mut bits = DEFAULT_LOCK_POW_BASE_BITS;
    for lp in lock_pubs {
        let key = hex::encode(lp);
        if let Some(probe) = lifecycle.l2_probe_cache.get(&key) {
            if probe.passed && probe.delegation_valid {
                bits = bits.max(probe.pow_base_bits);
            }
        }
    }
    bits.min(human_money_core::humoco_proto::crypto::MAX_LOCK_POW_BITS)
}

/// Opens the profile-scoped encrypted `FileVoucherArchive` in `app_data_dir/voucher_archives/<hash>`.
pub(crate) fn open_wallet_archive(
    app: &tauri::AppHandle,
    service: &AppService,
) -> Option<FileVoucherArchive> {
    let app_data_dir = app.path().app_data_dir().ok()?;
    let (user_id, key) = service
        .with_wallet_and_identity(|w, id| {
            let uid = w.get_user_id().to_string();
            let sk_bytes = zeroize::Zeroizing::new(id.signing_key.to_bytes());
            let derived = zeroize::Zeroizing::new(blake3::derive_key(
                "HUMOCO_APP_ARCHIVE_KEY_V1",
                sk_bytes.as_slice(),
            ));
            (uid, derived)
        })
        .ok()?;
    if key.iter().all(|&b| b == 0) {
        return None;
    }
    let folder_hash = &blake3::hash(user_id.as_bytes()).to_hex()[..32];
    let archive_dir = app_data_dir.join("voucher_archives").join(folder_hash);
    Some(FileVoucherArchive::with_key(archive_dir, *key))
}

/// Blocks voucher spending operations until the mandatory post-restore L2 reconciliation completes.
pub(crate) fn ensure_restore_l2_reconciled(
    state: &crate::state::AppState,
    service: &mut AppService,
    password: Option<&str>,
) -> Result<(), FrontendError> {
    let lifecycle = state
        .get_or_load_internal_lifecycle(service, password)
        .map_err(FrontendError::from)?;
    if lifecycle.pending_restore_l2_reconciliation {
        return Err(FrontendError::from(
            "Nach einer Wiederherstellung aus der Sicherung ist vor dem Ausgeben von Gutscheinen ein einmaliger Online-Sicherheitsabgleich erforderlich.".to_string(),
        ));
    }
    Ok(())
}

/// Spawns asynchronous static-lock L2 reconciliation if a restored wallet still has pending checks.
pub(crate) fn spawn_pending_l2_reconciliation(
    app: &tauri::AppHandle,
    session: crate::session::SessionToken,
    secret: &str,
) {
    let app_handle = app.clone();
    let owned_secret = zeroize::Zeroizing::new(secret.to_string());
    tauri::async_runtime::spawn(async move {
        let app_state = app_handle.state::<AppState>();
        let _ = crate::services::l2_anchor_service::reconcile_restored_wallet_if_pending(
            &app_state,
            &session,
            Some(owned_secret.as_str()),
        )
        .await;
        let _ = crate::intent_reconciliation::reconcile_due_intents_with_password(
            &app_state,
            Some(owned_secret.as_str()),
            true,
        )
        .await;
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};
    use human_money_core::humoco_proto::crypto::MAX_LOCK_POW_BITS;
    use human_money_core::humoco_proto::manifest::AnchorManifest;

    fn make_signed_delegation(
        admin_sk: &SigningKey,
        lock_pub: &str,
        write_url: &str,
        read_url: &str,
        issued_at: u64,
    ) -> crate::sync_client::SyncLockDelegationDto {
        let admin_hex = hex::encode(admin_sk.verifying_key().as_bytes());
        let lock_lower = lock_pub.to_ascii_lowercase();
        let msg = humoco_market::format_lock_delegate_signature_message(
            &admin_hex,
            &lock_lower,
            write_url,
            read_url,
            issued_at,
        );
        let sig = admin_sk.sign(msg.as_bytes());
        crate::sync_client::SyncLockDelegationDto {
            admin_pub: admin_hex,
            lock_pub: lock_lower,
            write_url: write_url.to_string(),
            read_url: read_url.to_string(),
            issued_at,
            sig: hex::encode(sig.to_bytes()),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn make_probe(
        lock_pub: &str,
        admin_pub: &str,
        write_url: &str,
        read_url: &str,
        passed: bool,
        probed_at_secs: u64,
        max_retention_quarter: u16,
        pow_base_bits: u32,
        ticket_pow_bits: u32,
        delegation: Option<crate::sync_client::SyncLockDelegationDto>,
    ) -> crate::sync_client::FrontendLockServerProbeResult {
        crate::sync_client::FrontendLockServerProbeResult {
            write_url: write_url.to_string(),
            read_url: read_url.to_string(),
            drop_pub: admin_pub.to_string(),
            lock_pub: lock_pub.to_string(),
            admin_pub: admin_pub.to_string(),
            delegation_valid: delegation.is_some(),
            waf_probe_passed: passed,
            selftest_passed: passed,
            key_leak_safe: passed,
            passed,
            latency_ms: 10,
            max_retention_quarter,
            pow_base_bits,
            allow_pow_tickets: true,
            ticket_pow_bits,
            inode_warning: false,
            used_inodes: 1,
            max_inodes: 100,
            probed_at_secs,
            last_passed_at_secs: 0,
            delegation,
            sunset_at: None,
            error: None,
            max_entries_per_bucket: None,
            max_entries_per_bound_bucket: None,
        }
    }

    #[test]
    fn s07_f6_probe_cache_clamps_pow_verifies_delegation_and_prevents_downgrade() {
        let admin_sk = SigningKey::from_bytes(&[0x33u8; 32]);
        let admin_hex = hex::encode(admin_sk.verifying_key().as_bytes());
        let lock_bytes = SigningKey::from_bytes(&[0x44u8; 32])
            .verifying_key()
            .to_bytes();
        let lock_hex = hex::encode(lock_bytes);
        let write_url = "https://sync.example.org/sync.php";
        let read_url = "https://sync.example.org/data";

        let valid_del_v2 = make_signed_delegation(&admin_sk, &lock_hex, write_url, read_url, 200);
        let valid_del_v1 = make_signed_delegation(&admin_sk, &lock_hex, write_url, read_url, 100);

        let mut cache = std::collections::BTreeMap::new();

        // 1. upsert_verified_lock_probe must clamp excessive PoW bits on insert
        let high_pow_probe = make_probe(
            &lock_hex,
            &admin_hex,
            write_url,
            read_url,
            true,
            500,
            20304,
            MAX_LOCK_POW_BITS + 12,
            MAX_LOCK_POW_BITS + 9,
            Some(valid_del_v2.clone()),
        );
        assert!(upsert_verified_lock_probe(&mut cache, high_pow_probe));
        let stored = cache.get(&lock_hex).unwrap();
        assert_eq!(stored.pow_base_bits, MAX_LOCK_POW_BITS);
        assert_eq!(stored.ticket_pow_bits, MAX_LOCK_POW_BITS);

        // 2. upsert_verified_locator_only must reject forged delegation even with delegation_valid=true
        let mut forged_del = valid_del_v2.clone();
        forged_del.sig = "00".repeat(64);
        let mut forged_cache = std::collections::BTreeMap::new();
        let forged_probe = make_probe(
            &lock_hex,
            &admin_hex,
            write_url,
            read_url,
            false,
            600,
            20304,
            12,
            12,
            Some(forged_del),
        );
        assert!(
            !upsert_verified_locator_only(&mut forged_cache, forged_probe),
            "S07-F6: upsert_verified_locator_only must cryptographically verify delegation"
        );
        assert!(forged_cache.is_empty());

        // 3. upsert_verified_locator_only must NOT overwrite capability metadata of a full-probed entry
        let locator_probe = make_probe(
            &lock_hex,
            &admin_hex,
            write_url,
            read_url,
            false,
            600,
            20261,
            8,
            8,
            Some(valid_del_v2.clone()),
        );
        upsert_verified_locator_only(&mut cache, locator_probe);
        assert_eq!(
            cache.get(&lock_hex).unwrap().max_retention_quarter,
            20304,
            "S07-F6: locator-only probe must not overwrite full-probed capability metadata"
        );

        // 4. parse_and_verify_embedded_delegations must keep highest issued_at (no downgrade)
        let manifest = AnchorManifest {
            server: crate::sync_client::signed_server_entry_for_test(
                write_url, read_url, &admin_sk, lock_bytes,
            ),
            creator_root_pub: [0x11u8; 32],
            issued_at_ms: 1_760_000_000_000,
            retain_until_quarter: 20284,
        };
        let raw_json = serde_json::to_string(&vec![valid_del_v2.clone(), valid_del_v1]).unwrap();
        let parsed = parse_and_verify_embedded_delegations(Some(&raw_json), &manifest);
        assert_eq!(
            parsed.get(&lock_hex).map(|d| d.issued_at),
            Some(200),
            "S07-F6: embedded delegations must keep highest issued_at and reject downgrade"
        );
    }

    #[test]
    fn s07_f12_collect_backup_sync_targets_prioritizes_dedups_filters_revoked_and_caps() {
        use crate::test_support::test_ed25519_pub_hex;

        let pub1 = test_ed25519_pub_hex(0x11);
        let pub2 = test_ed25519_pub_hex(0x22);
        let pub3 = test_ed25519_pub_hex(0x23);
        let pub4 = test_ed25519_pub_hex(0x33);
        let pub5 = test_ed25519_pub_hex(0x44);
        let pub6 = test_ed25519_pub_hex(0x55);
        let acc1 = test_ed25519_pub_hex(0xaa);
        let acc2 = test_ed25519_pub_hex(0xbb);

        let mut policy = crate::settings::SecurityPolicy::default();
        let own = humoco_market::DropDescriptor {
            write_url: "https://OWN.example.org/sync.php/".to_string(),
            read_url: "https://own.example.org/data".to_string(),
            slot_id: None,
            drop_pub: pub1.clone(),
        };
        // Duplicate of own with different casing/slash + revoked friend + valid friends
        policy.market_selected_syncs = vec![
            crate::models::FrontendSyncDescriptor {
                write_url: "https://own.example.org/sync.php".to_string(),
                read_url: "https://own.example.org/data".to_string(),
                drop_pub: pub1,
                ..Default::default()
            },
            crate::models::FrontendSyncDescriptor {
                write_url: "https://revoked-friend.example.org/sync.php".to_string(),
                read_url: "https://revoked-friend.example.org/data".to_string(),
                drop_pub: pub2,
                status: "revoked".to_string(),
                ..Default::default()
            },
            crate::models::FrontendSyncDescriptor {
                write_url: "http://evil-non-https.example.org/sync.php".to_string(),
                read_url: "http://evil-non-https.example.org/data".to_string(),
                drop_pub: pub3,
                ..Default::default()
            },
            crate::models::FrontendSyncDescriptor {
                write_url: "https://friend1.example.org/sync.php".to_string(),
                read_url: "https://friend1.example.org/data".to_string(),
                drop_pub: pub4,
                status: "active".to_string(),
                ..Default::default()
            },
        ];
        // Add 10 public syncs (1 revoked, 1 disabled, 8 active)
        policy.public_syncs.push(crate::settings::StoredPublicSync {
            write_url: "https://revoked-pub.example.org/sync.php".to_string(),
            read_url: "https://revoked-pub.example.org/data".to_string(),
            drop_pub: pub5,
            register_url: None,
            access_pubkey: acc1,
            enabled: true,
            authorized_channels: vec![],
            status: "revoked".to_string(),
            sunset_at: None,
            revocation_reason: None,
            replacement: None,
            ..Default::default()
        });
        for i in 0..9 {
            policy.public_syncs.push(crate::settings::StoredPublicSync {
                write_url: format!("https://pub{}.example.org/sync.php", i),
                read_url: format!("https://pub{}.example.org/data", i),
                drop_pub: pub6.clone(),
                register_url: None,
                access_pubkey: acc2.clone(),
                enabled: i > 0, // pub0 disabled
                authorized_channels: vec![],
                status: "active".to_string(),
                sunset_at: None,
                revocation_reason: None,
                replacement: None,
                ..Default::default()
            });
        }

        let capped = collect_backup_sync_targets(
            &policy,
            Some(&own),
            Some(humoco_market::MAX_RECOVERY_SYNC_DESCRIPTORS),
        );
        assert_eq!(
            capped.len(),
            humoco_market::MAX_RECOVERY_SYNC_DESCRIPTORS,
            "S07-F12: recovery targets must be capped at MAX_RECOVERY_SYNC_DESCRIPTORS (8)"
        );
        assert_eq!(
            normalize_sync_url(&capped[0].write_url),
            "https://own.example.org/sync.php",
            "S07-F12: own sync must be prioritized first"
        );
        assert_eq!(capped[1].write_url, "https://friend1.example.org/sync.php");
        assert!(capped
            .iter()
            .all(|d| !d.write_url.contains("revoked") && !d.write_url.contains("evil")));
        assert_eq!(capped[2].slot_id.as_deref(), Some(acc2.as_str()));
    }

    #[test]
    fn s11_x3_collect_backup_sync_targets_skips_invalid_own_drop_pub_and_public_slot_id() {
        use crate::test_support::test_ed25519_pub_hex;

        let valid_pub = test_ed25519_pub_hex(0x61);
        let valid_acc = test_ed25519_pub_hex(0x62);

        let bad_own = humoco_market::DropDescriptor {
            write_url: "https://own.example.org/sync.php".to_string(),
            read_url: "https://own.example.org/data".to_string(),
            slot_id: None,
            drop_pub: "00".repeat(32), // weak small-order key
        };

        let policy = crate::settings::SecurityPolicy {
            public_syncs: vec![
                crate::settings::StoredPublicSync {
                    write_url: "https://bad-acc.example.org/sync.php".to_string(),
                    read_url: "https://bad-acc.example.org/data".to_string(),
                    drop_pub: valid_pub.clone(),
                    access_pubkey: "not-a-valid-key".to_string(),
                    enabled: true,
                    status: "active".to_string(),
                    ..Default::default()
                },
                crate::settings::StoredPublicSync {
                    write_url: "https://bad-drop-pub.example.org/sync.php".to_string(),
                    read_url: "https://bad-drop-pub.example.org/data".to_string(),
                    drop_pub: "not-hex".to_string(),
                    access_pubkey: valid_acc.clone(),
                    enabled: true,
                    status: "active".to_string(),
                    ..Default::default()
                },
                crate::settings::StoredPublicSync {
                    write_url: "https://good.example.org/sync.php".to_string(),
                    read_url: "https://good.example.org/data".to_string(),
                    drop_pub: valid_pub.clone(),
                    access_pubkey: valid_acc.clone(),
                    enabled: true,
                    status: "active".to_string(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };

        // Invalid own/public targets are skipped and only good.example.org remains
        let targets = collect_backup_sync_targets(&policy, Some(&bad_own), None);
        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0].write_url, "https://good.example.org/sync.php");
        assert_eq!(targets[0].slot_id, Some(valid_acc));
        assert_eq!(targets[0].drop_pub, valid_pub);
    }

    #[test]
    fn test_common_did_equality_and_pow_bits() {
        let sk1 = SigningKey::from_bytes(&[0x15u8; 32]);
        let sk2 = SigningKey::from_bytes(&[0x16u8; 32]);
        let did1 = human_money_core::crypto::create_user_id(&sk1.verifying_key()).unwrap();
        let did2 = human_money_core::crypto::create_user_id(&sk2.verifying_key()).unwrap();
        assert!(are_dids_equal(&did1, &did1));
        assert!(!are_dids_equal(&did1, &did2));
        assert!(!are_dids_equal(&did1, "not-a-did"));

        let admin_sk = SigningKey::from_bytes(&[0x33u8; 32]);
        let admin_hex = hex::encode(admin_sk.verifying_key().as_bytes());
        let lock_bytes = SigningKey::from_bytes(&[0x44u8; 32])
            .verifying_key()
            .to_bytes();
        let lock_hex = hex::encode(lock_bytes);
        let lock2_bytes = SigningKey::from_bytes(&[0x45u8; 32])
            .verifying_key()
            .to_bytes();
        let lock2_hex = hex::encode(lock2_bytes);
        let lock3_bytes = SigningKey::from_bytes(&[0x46u8; 32])
            .verifying_key()
            .to_bytes();
        let lock3_hex = hex::encode(lock3_bytes);
        let w_url = "https://sync.example.org/sync.php";
        let r_url = "https://sync.example.org/data";
        let valid_del = make_signed_delegation(&admin_sk, &lock_hex, w_url, r_url, 1_760_000_500);

        // max_pow_base_bits_for_servers: ignores !passed or !delegation_valid, clamps at MAX_LOCK_POW_BITS
        let mut lc = InternalLifecycleState::default();
        assert_eq!(
            max_pow_base_bits_for_servers(&lc, [lock_bytes]),
            DEFAULT_LOCK_POW_BASE_BITS
        );
        lc.l2_probe_cache.insert(
            lock_hex.clone(),
            make_probe(
                &lock_hex,
                &admin_hex,
                w_url,
                r_url,
                true,
                1,
                1,
                14,
                8,
                Some(valid_del.clone()),
            ),
        );
        let mut no_del = make_probe(
            &lock2_hex, &admin_hex, w_url, r_url, true, 1, 1, 20, 8, None,
        );
        no_del.delegation_valid = false;
        lc.l2_probe_cache.insert(lock2_hex, no_del);
        lc.l2_probe_cache.insert(
            lock3_hex.clone(),
            make_probe(
                &lock3_hex,
                &admin_hex,
                w_url,
                r_url,
                false,
                1,
                1,
                20,
                8,
                Some(valid_del),
            ),
        );
        assert_eq!(
            max_pow_base_bits_for_servers(&lc, [lock_bytes, lock2_bytes, lock3_bytes]),
            14
        );
    }

    #[test]
    fn test_locator_delegation_verifies_inputs_and_embedded_list() {
        let admin_sk = SigningKey::from_bytes(&[0x33u8; 32]);
        let lock_bytes = SigningKey::from_bytes(&[0x44u8; 32])
            .verifying_key()
            .to_bytes();
        let lock_hex = hex::encode(lock_bytes);
        let lock2_hex = hex::encode(
            SigningKey::from_bytes(&[0x45u8; 32])
                .verifying_key()
                .to_bytes(),
        );
        let w_url = "https://sync.example.org/sync.php";
        let r_url = "https://sync.example.org/data";

        let valid_del = make_signed_delegation(&admin_sk, &lock_hex, w_url, r_url, 1_760_000_500);
        let manifest_entry = crate::sync_client::signed_server_entry_for_test(
            "https://fallback.example/sync.php",
            "https://fallback.example/data",
            &admin_sk,
            lock_bytes,
        );

        assert!(is_valid_delegation_for_entry(&manifest_entry, &valid_del));
        let mut bad_lock = valid_del.clone();
        bad_lock.lock_pub = lock2_hex.clone();
        assert!(!is_valid_delegation_for_entry(&manifest_entry, &bad_lock));
        let mut bad_admin = valid_del.clone();
        bad_admin.admin_pub = lock2_hex;
        assert!(!is_valid_delegation_for_entry(&manifest_entry, &bad_admin));
        let mut bad_sig = valid_del.clone();
        bad_sig.sig = "00".repeat(64);
        assert!(!is_valid_delegation_for_entry(&manifest_entry, &bad_sig));
        assert!(!is_valid_delegation_for_entry(
            &manifest_entry,
            &make_signed_delegation(&admin_sk, &lock_hex, "http://10.0.0.1/s", r_url, 200)
        ));
        assert!(!is_valid_delegation_for_entry(
            &manifest_entry,
            &make_signed_delegation(&admin_sk, &lock_hex, w_url, "http://10.0.0.1/d", 200)
        ));

        let cache = std::collections::BTreeMap::new();
        let embedded = std::collections::BTreeMap::from([(lock_hex, valid_del)]);
        assert_eq!(
            resolve_locator_with_delegations(&manifest_entry, &cache, &embedded),
            Some((w_url.to_string(), r_url.to_string()))
        );
    }

    #[test]
    fn test_locator_delegation_downgrade_and_tamper_guards() {
        let admin_sk = SigningKey::from_bytes(&[0x33u8; 32]);
        let admin_hex = hex::encode(admin_sk.verifying_key().as_bytes());
        let lock_bytes = SigningKey::from_bytes(&[0x44u8; 32])
            .verifying_key()
            .to_bytes();
        let lock_hex = hex::encode(lock_bytes);
        let w_url = "https://sync.example.org/sync.php";
        let r_url = "https://sync.example.org/data";
        let valid_del = make_signed_delegation(&admin_sk, &lock_hex, w_url, r_url, 1_760_000_500);
        let manifest_entry = crate::sync_client::signed_server_entry_for_test(
            "https://fallback.example/sync.php",
            "https://fallback.example/data",
            &admin_sk,
            lock_bytes,
        );
        let mut tampered_entry = manifest_entry.clone();
        tampered_entry.locator_sig = [0u8; 64];
        let manifest = AnchorManifest {
            server: manifest_entry.clone(),
            creator_root_pub: [0x11u8; 32],
            issued_at_ms: 1_760_000_000_000,
            retain_until_quarter: 20284,
        };

        let mut cache = std::collections::BTreeMap::new();
        assert_eq!(
            collect_verified_delegations_for_manifest(&manifest, &cache),
            None
        );
        assert_eq!(
            resolve_verified_server_locator(&tampered_entry, &cache),
            None
        );
        assert_eq!(
            resolve_verified_server_locator(&manifest_entry, &cache),
            Some((
                "https://fallback.example/sync.php".to_string(),
                "https://fallback.example/data".to_string()
            ))
        );
        assert_eq!(
            resolve_server_locator(&manifest_entry, &cache),
            (
                "https://fallback.example/sync.php".to_string(),
                "https://fallback.example/data".to_string()
            )
        );

        // Stale cache delegation MUST NOT downgrade newer ServerEntry (1_760_000_000).
        let stale_del = make_signed_delegation(
            &admin_sk,
            &lock_hex,
            "https://stale-old.example/sync.php",
            "https://stale-old.example/data",
            1_759_999_000,
        );
        let stale_cache = std::collections::BTreeMap::from([(
            lock_hex.clone(),
            make_probe(
                &lock_hex,
                &admin_hex,
                "https://stale-old.example/sync.php",
                "https://stale-old.example/data",
                true,
                500,
                20304,
                14,
                8,
                Some(stale_del),
            ),
        )]);
        assert_eq!(
            resolve_verified_server_locator(&manifest_entry, &stale_cache),
            Some((
                "https://fallback.example/sync.php".to_string(),
                "https://fallback.example/data".to_string()
            ))
        );

        cache.insert(
            lock_hex.clone(),
            make_probe(
                &lock_hex,
                &admin_hex,
                w_url,
                r_url,
                true,
                500,
                20304,
                14,
                8,
                Some(valid_del),
            ),
        );
        assert_eq!(
            resolve_verified_server_locator(&manifest_entry, &cache),
            Some((w_url.to_string(), r_url.to_string()))
        );
        let collected = collect_verified_delegations_for_manifest(&manifest, &cache)
            .expect("valid probe yields delegation JSON");
        assert!(collected.contains(w_url));

        let mut url_mismatch_cache = cache.clone();
        url_mismatch_cache.get_mut(&lock_hex).unwrap().write_url =
            "https://other.example/sync.php".into();
        assert_eq!(
            resolve_verified_server_locator(&tampered_entry, &url_mismatch_cache),
            None
        );
        assert_eq!(
            resolve_verified_server_locator(&manifest_entry, &url_mismatch_cache),
            Some((
                "https://fallback.example/sync.php".to_string(),
                "https://fallback.example/data".to_string()
            ))
        );
        assert_eq!(
            collect_verified_delegations_for_manifest(&manifest, &url_mismatch_cache),
            None
        );

        let mut del_invalid_cache = cache;
        del_invalid_cache
            .get_mut(&lock_hex)
            .unwrap()
            .delegation_valid = false;
        assert_eq!(
            resolve_verified_server_locator(&tampered_entry, &del_invalid_cache),
            None
        );
        assert_eq!(
            resolve_verified_server_locator(&manifest_entry, &del_invalid_cache),
            Some((
                "https://fallback.example/sync.php".to_string(),
                "https://fallback.example/data".to_string()
            ))
        );
        assert_eq!(
            collect_verified_delegations_for_manifest(&manifest, &del_invalid_cache),
            None
        );
    }

    #[test]
    fn test_should_bundled_replace_installed_and_load_all_standard_tomls_precedence() {
        // Same immutable hash: only strictly higher bundled revision replaces installed.
        assert!(!should_bundled_replace_installed(
            "h1", 2, false, "h1", 1, false
        ));
        assert!(!should_bundled_replace_installed(
            "h1", 2, false, "h1", 2, false
        ));
        assert!(should_bundled_replace_installed(
            "h1", 1, false, "h1", 2, false
        ));
        // Different immutable hash: only (test_only, test_only) replaces installed.
        assert!(should_bundled_replace_installed(
            "h1", 9, true, "h2", 1, true
        ));
        assert!(!should_bundled_replace_installed(
            "h1", 1, false, "h2", 9, true
        ));
        assert!(!should_bundled_replace_installed(
            "h1", 1, true, "h2", 9, false
        ));
        assert!(!should_bundled_replace_installed(
            "h1", 1, false, "h2", 9, false
        ));

        // load_all_standard_tomls must preserve a higher mutable revision of a bundled UUID supplied in extra.
        let (base_def, base_hash) =
            VoucherStandardDefinition::from_toml(human_money_core::BUILTIN_FREETALER_V1_TOML)
                .unwrap();
        let (rev_up_def, rev_up_hash) =
            human_money_core::test_utils::create_custom_standard(&base_def, |s| {
                s.mutable.revision = base_def.mutable.revision + 5;
            });
        assert_eq!(rev_up_hash, base_hash);
        let sig = &rev_up_def.signature.as_ref().unwrap().signature;
        let rev_up_toml = human_money_core::BUILTIN_FREETALER_V1_TOML
            .lines()
            .map(|l| {
                if l.starts_with("revision = ") {
                    format!("revision = {}", rev_up_def.mutable.revision)
                } else if l.starts_with("signature = ") {
                    format!("signature = \"{}\"", sig)
                } else {
                    l.to_string()
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        let mut extra = HashMap::new();
        extra.insert(base_def.immutable.identity.uuid.clone(), rev_up_toml);
        let loaded = load_all_standard_tomls(None, Some(&extra));
        let (got_def, _) =
            VoucherStandardDefinition::from_toml(&loaded[&base_def.immutable.identity.uuid])
                .unwrap();
        assert_eq!(got_def.mutable.revision, base_def.mutable.revision + 5);
    }

    #[test]
    fn test_app_builtin_standard_tomls_match_core_bytes_and_parse_v1() {
        assert_eq!(
            BUNDLED_VOUCHER_STANDARD_ENTRIES.len(),
            2,
            "App must bundle the neutral freetaler_v1 and freetalent_v1 test standards"
        );
        let (slug, app_freetaler) = BUNDLED_VOUCHER_STANDARD_ENTRIES[0];
        assert_eq!(slug, "freetaler_v1");
        assert_eq!(
            app_freetaler,
            human_money_core::BUILTIN_FREETALER_V1_TOML,
            "App freetaler_v1/standard.toml must stay byte-identical to Core"
        );
        let (talent_slug, app_freetalent) = BUNDLED_VOUCHER_STANDARD_ENTRIES[1];
        assert_eq!(talent_slug, "freetalent_v1");
        assert_eq!(
            app_freetalent,
            human_money_core::BUILTIN_FREETALENT_V1_TOML,
            "App freetalent_v1/standard.toml must stay byte-identical to Core"
        );
        let (freetalent_def, _) = VoucherStandardDefinition::from_toml(app_freetalent)
            .expect("bundled freetalent_v1 TOML must verify cleanly");
        assert!(freetalent_def.immutable.features.test_only);
        assert_eq!(freetalent_def.immutable.blueprint.unit, "Talent");
        assert_eq!(
            freetalent_def.immutable.issuance.validity_duration_range,
            vec!["P7D".to_string(), "P3M".to_string()]
        );
        let (freetaler_def, _) = VoucherStandardDefinition::from_toml(app_freetaler)
            .expect("bundled freetaler_v1 TOML must verify cleanly");
        assert!(freetaler_def.immutable.features.test_only);
        assert_eq!(freetaler_def.mutable.revision, 1);
        assert_eq!(
            freetaler_def.immutable.issuance.validity_duration_range,
            vec!["P7D".to_string(), "P3M".to_string()]
        );
        assert_eq!(
            freetaler_def
                .immutable
                .issuance
                .issuance_minimum_validity_duration,
            "P1D"
        );
        assert_eq!(
            freetaler_def
                .mutable
                .app_config
                .default_validity_duration
                .as_deref(),
            Some("P3M")
        );
    }

    #[test]
    fn m9_drop_channel_signer_sign_request_now_uses_fresh_unix_timestamp() {
        let master_seed = [0x42u8; 32];
        let my_ed_sk = ed25519_dalek::SigningKey::from_bytes(&[0x13u8; 32]);
        let drop_desc = humoco_market::DropDescriptor {
            write_url: "https://postbox.example.org/sync.php".to_string(),
            read_url: "https://postbox.example.org/d".to_string(),
            slot_id: Some("placeholder".to_string()),
            drop_pub: crate::test_support::test_ed25519_pub_hex(0x55),
        };
        let signer = DropChannelSigner::new(&master_seed, &my_ed_sk, &drop_desc);
        let before = crate::sync_client::current_unix_timestamp();
        let signed = signer
            .sign_request_now(
                "PUT",
                "card",
                "0123456789abcdef0123456789abcdef",
                b"hello-postbox",
            )
            .expect("sign_request_now must succeed");
        let after = crate::sync_client::current_unix_timestamp();
        assert!(
            signed.timestamp >= before && signed.timestamp <= after,
            "signed timestamp {} must fall within [{}, {}]",
            signed.timestamp,
            before,
            after
        );
        let expected_pk = signer.derive_slot_pubkey().unwrap();
        assert_eq!(signed.pubkey_hex, expected_pk);
        let pk_bytes: [u8; 32] = hex::decode(&signed.pubkey_hex).unwrap().try_into().unwrap();
        let sig_bytes: [u8; 64] = hex::decode(&signed.signature_hex)
            .unwrap()
            .try_into()
            .unwrap();
        let vk = ed25519_dalek::VerifyingKey::from_bytes(&pk_bytes).unwrap();
        let sig = ed25519_dalek::Signature::from_bytes(&sig_bytes);
        let msg = humoco_market::format_member_request_message(
            "PUT",
            "card",
            signed.timestamp,
            "0123456789abcdef0123456789abcdef",
            b"hello-postbox",
        );
        vk.verify_strict(msg.as_bytes(), &sig)
            .expect("sign_request_now signature must verify against derived slot pubkey");
    }
}
