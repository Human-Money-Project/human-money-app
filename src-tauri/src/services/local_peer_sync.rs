use std::collections::HashSet;

use human_money_core::models::conflict::TrustStatus;
use humoco_market::local_peer::{PeerTransferItem, MAX_PEER_RAW_PAYLOAD_BYTES};
use humoco_market::{
    build_card_bundle, decode_and_verify_card_bundle, encode_signed_card_bundle,
    parse_coordinates_pair, render_wire, sign_card_bundle, verify_sd_card, AcceptOutcome,
    CardEnvelope, CardStore, StoredCard, WireFilter,
};
use humoco_wot::{SyncScope, WotSyncPackage};
use serde::{Deserialize, Serialize};

use crate::models::{FrontendAddressBook, FrontendError};
use crate::services::local_peer::{LocalPeerExchangeResultDto, LocalPeerSyncSummaryDto};
use crate::services::market_service::load_own_market_profile_state;
use crate::services::sync_engine::card_sync::collect_forwardable_cards;
use crate::state::{
    canonicalize_did, ingest_card_envelope_in_memory, load_store_or_default, AppState,
    ProfileBatchCommit, RequiredAccess, STORE_ADDRESS_BOOK, STORE_MARKET_CARDS,
};

const LOCAL_PEER_CARD_BUNDLE_COMPRESSED_BUDGET: usize = 600_000;
const LOCAL_PEER_CARD_BUNDLE_RAW_MAX_BYTES: usize = 1_800_000;
const LOCAL_PEER_WOT_MAX_BYTES: usize = 1_000_000;

pub const PEER_ITEM_KIND_CARD_OWN: &str = "card_own";
pub const PEER_ITEM_KIND_CARD_BUNDLE: &str = "card_bundle";
pub const PEER_ITEM_KIND_WOT_SYNC: &str = "wot_sync";

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LocalPeerSyncOptionsDto {
    #[serde(default = "default_true")]
    pub share_cards: bool,
    #[serde(default = "default_true")]
    pub share_wot: bool,
}

impl Default for LocalPeerSyncOptionsDto {
    fn default() -> Self {
        Self {
            share_cards: true,
            share_wot: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LocalPeerSyncExchangeResultDto {
    pub exchange: LocalPeerExchangeResultDto,
    pub sync_summary: LocalPeerSyncSummaryDto,
}

fn unix_now_secs() -> u64 {
    chrono::Utc::now().timestamp().max(0) as u64
}

/// Builds outgoing local-peer payloads for an ALREADY authenticated `peer_did` according to
/// the caller's subjective trust gate:
/// - `KnownOffender`: 0 cards and 0 WoT.
/// - `level == 0` (stranger): AT MOST own published card (`card_own`); 0 third-party cards and 0 WoT.
/// - `level >= 1` (trusted friend): own card (incl. valid tombstone) + reachable forwarded cards (`card_bundle`) + WoT (`wot_sync`, incl. server equivocations).
pub fn build_sync_items_for_peer_impl(
    state: &AppState,
    peer_did: &str,
    options: &LocalPeerSyncOptionsDto,
    password: Option<&str>,
) -> Result<(Vec<PeerTransferItem>, LocalPeerSyncSummaryDto), FrontendError> {
    let (mut service, resolved_pw) =
        state.authorize_and_lock_secret(RequiredAccess::DailyPay, password)?;
    let pw = resolved_pw.as_deref().map(String::as_str);

    let peer_can = canonicalize_did(peer_did).map_err(|e| FrontendError::from(e.to_string()))?;
    let mut reg = state
        .get_or_load_wot_register(&mut service, pw)
        .map_err(FrontendError::from)?;
    let peer_trust_level = reg
        .own_contacts
        .get(&peer_can)
        .map(|e| e.level)
        .unwrap_or(0);

    let mut summary = LocalPeerSyncSummaryDto {
        peer_did: peer_can.clone(),
        peer_trust_level,
        ..Default::default()
    };

    let peer_is_offender = service
        .with_wallet(|w| matches!(w.check_reputation(&peer_can), TrustStatus::KnownOffender(_)))
        .unwrap_or(false);
    if peer_is_offender {
        return Ok((Vec::new(), summary));
    }

    let mut items = Vec::new();
    let now_secs = unix_now_secs();
    let allow_own_tombstone = peer_trust_level >= 1;

    let own_wire: Option<String> = if options.share_cards {
        match load_own_market_profile_state(state, &mut service, pw) {
            Ok(own_market) => own_market.last_card.as_ref().and_then(|c| {
                let valid_for_peer = c.payload.valid_until > now_secs
                    && ((own_market.published && !c.disclosures.is_empty())
                        || (allow_own_tombstone && c.disclosures.is_empty()));
                if valid_for_peer {
                    render_wire(c, 1, WireFilter::Full)
                } else {
                    None
                }
            }),
            Err(_) => None,
        }
    } else {
        None
    };

    // Strict Stranger Privacy Gate: untrusted peers never receive third-party cards or WoT lists.
    if peer_trust_level == 0 {
        if let Some(wire) = own_wire {
            let env = CardEnvelope {
                card_wire: wire,
                hops: 1,
            };
            let bytes = serde_json::to_vec(&env)
                .map_err(|e| FrontendError::from(format!("Failed to serialize own card: {e}")))?;
            items.push(PeerTransferItem {
                filename: "my_card.hmcard".to_string(),
                kind: PEER_ITEM_KIND_CARD_OWN.to_string(),
                bytes,
            });
            summary.sent_own_card = true;
            summary.sent_cards_count = 1;
        }
        return Ok((items, summary));
    }

    if options.share_cards {
        let card_store: CardStore = state
            .load_card_store_or_cached(&mut service, pw)
            .unwrap_or_default();
        let ui_prefs = state
            .get_or_load_ui_preferences(&mut service, pw)
            .unwrap_or_default();
        let muted_dids: HashSet<String> = ui_prefs
            .muted_market_dids
            .iter()
            .map(|d| canonicalize_did(d).unwrap_or_else(|_| d.clone()))
            .filter(|d| !d.is_empty())
            .collect();
        let (own_did, own_sk, own_coords) = service
            .with_wallet_and_identity(|w, id| {
                let coords = w
                    .profile
                    .coordinates
                    .as_deref()
                    .and_then(parse_coordinates_pair);
                (
                    id.user_id.trim().to_string(),
                    id.signing_key.clone(),
                    coords,
                )
            })
            .map_err(FrontendError::from)?;
        let own_can = canonicalize_did(&own_did).unwrap_or_else(|_| own_did.clone());

        let other_cards: Vec<&StoredCard> = collect_forwardable_cards(
            &card_store,
            now_secs,
            Some(&own_can),
            Some(&peer_can),
            None,
            &muted_dids,
            &|did| {
                service
                    .with_wallet(|w| {
                        matches!(w.check_reputation(did), TrustStatus::KnownOffender(_))
                    })
                    .unwrap_or(false)
            },
        )
        .into_iter()
        .map(|(sc, _)| sc)
        .collect();

        if own_wire.is_some() || !other_cards.is_empty() {
            let min_keep = usize::from(own_wire.is_some());
            match build_card_bundle(
                own_wire.as_deref(),
                &other_cards,
                own_coords,
                now_secs,
                &|did| {
                    let can = canonicalize_did(did).unwrap_or_else(|_| did.to_string());
                    reg.own_contacts.get(&can).map(|e| e.level).unwrap_or(0)
                },
                1,
                LOCAL_PEER_CARD_BUNDLE_COMPRESSED_BUDGET,
                &own_did,
                &own_sk,
            ) {
                Ok(mut bundle) if !bundle.envelopes.is_empty() => {
                    let mut bytes = encode_signed_card_bundle(&bundle).map_err(|e| {
                        FrontendError::from(format!("Failed to encode CardBundle: {e}"))
                    })?;
                    while bytes.len() > LOCAL_PEER_CARD_BUNDLE_RAW_MAX_BYTES
                        && bundle.envelopes.len() > min_keep
                    {
                        bundle.envelopes.pop();
                        bundle =
                            sign_card_bundle(bundle.envelopes, &own_did, &own_sk).map_err(|e| {
                                FrontendError::from(format!("Failed to re-sign CardBundle: {e}"))
                            })?;
                        bytes = encode_signed_card_bundle(&bundle).map_err(|e| {
                            FrontendError::from(format!("Failed to encode CardBundle: {e}"))
                        })?;
                    }
                    if bytes.len() > MAX_PEER_RAW_PAYLOAD_BYTES {
                        summary
                            .warnings
                            .push("Card bundle exceeds local-peer payload size limit".to_string());
                    } else {
                        let count = bundle.envelopes.len();
                        items.push(PeerTransferItem {
                            filename: "cards_bundle.json".to_string(),
                            kind: PEER_ITEM_KIND_CARD_BUNDLE.to_string(),
                            bytes,
                        });
                        summary.sent_own_card = own_wire.is_some();
                        summary.sent_cards_count = count;
                    }
                }
                Ok(_) => {}
                Err(e) => {
                    summary
                        .warnings
                        .push(format!("Could not prepare card bundle: {e}"));
                }
            }
        }
    }

    if options.share_wot {
        let signed_dirty = state
            .ensure_wot_list_signed(&mut service, &mut reg)
            .map_err(FrontendError::from)?;
        if signed_dirty {
            state
                .save_wot_register(&mut service, &reg, pw)
                .map_err(FrontendError::from)?;
        }
        let server_offenders = state
            .get_or_load_server_offender_list(&mut service, pw)
            .unwrap_or_default();
        let used_raw: usize = items.iter().map(|i| i.bytes.len()).sum();
        let remaining_raw = MAX_PEER_RAW_PAYLOAD_BYTES.saturating_sub(used_raw);
        let wot_budget = LOCAL_PEER_WOT_MAX_BYTES.min(remaining_raw);
        if wot_budget == 0 {
            summary
                .warnings
                .push("No remaining payload budget for trust package".to_string());
        } else {
            match reg.prepare_sync_package(
                Some(&peer_can),
                Some(wot_budget),
                true,
                SyncScope::WithThirdParty,
            ) {
                Ok((mut pkg, _receipt)) => {
                    crate::l2_lifecycle::attach_server_equivocations_to_pkg(
                        &mut pkg,
                        &server_offenders,
                        humoco_wot::MAX_SYNC_SERVER_OFFENDERS,
                    );
                    if !pkg.lists.is_empty() || !pkg.server_equivocations.is_empty() {
                        let mut bytes = serde_json::to_vec(&pkg).map_err(|e| {
                            FrontendError::from(format!("Failed to serialize WoT package: {e}"))
                        })?;
                        while bytes.len() > remaining_raw && !pkg.server_equivocations.is_empty() {
                            pkg.server_equivocations.pop();
                            bytes = serde_json::to_vec(&pkg).map_err(|e| {
                                FrontendError::from(format!("Failed to serialize WoT package: {e}"))
                            })?;
                        }
                        while bytes.len() > remaining_raw && pkg.lists.len() > 1 {
                            pkg.lists.pop();
                            bytes = serde_json::to_vec(&pkg).map_err(|e| {
                                FrontendError::from(format!("Failed to serialize WoT package: {e}"))
                            })?;
                        }
                        if bytes.len() > remaining_raw
                            || (pkg.lists.is_empty() && pkg.server_equivocations.is_empty())
                        {
                            summary.warnings.push(
                                "Trust package exceeds remaining local-peer payload size limit"
                                    .to_string(),
                            );
                        } else {
                            let list_count = pkg.lists.len();
                            items.push(PeerTransferItem {
                                filename: "wot_sync.json".to_string(),
                                kind: PEER_ITEM_KIND_WOT_SYNC.to_string(),
                                bytes,
                            });
                            summary.sent_wot_entries = list_count;
                        }
                    }
                }
                Err(e) => {
                    summary
                        .warnings
                        .push(format!("Could not prepare trust package: {e}"));
                }
            }
        }
    }

    Ok((items, summary))
}

/// Validates and imports incoming local-peer cards (`card_own`, `card_bundle`) and WoT packages (`wot_sync`)
/// using canonical fail-closed verifiers, updating `CardStore`, `FrontendAddressBook`, and `TrustRegister`.
pub fn apply_incoming_sync_items_impl(
    state: &AppState,
    peer_did: &str,
    items: &[PeerTransferItem],
    mut summary: LocalPeerSyncSummaryDto,
    password: Option<&str>,
) -> Result<LocalPeerSyncSummaryDto, FrontendError> {
    let (mut service, resolved_pw) =
        state.authorize_and_lock_secret(RequiredAccess::DailyPay, password)?;
    let pw = resolved_pw.as_deref().map(String::as_str);

    let peer_can = canonicalize_did(peer_did).map_err(|e| FrontendError::from(e.to_string()))?;
    summary.peer_did = peer_can.clone();

    if matches!(
        service.with_wallet(|w| w.check_reputation(&peer_can)),
        Ok(TrustStatus::KnownOffender(_))
    ) {
        summary
            .warnings
            .push("Ignored incoming sync items from known offender".to_string());
        return Ok(summary);
    }

    let own_pk_bytes = service
        .with_wallet_and_identity(|_, id| *id.public_key.as_bytes())
        .ok();
    let ui_prefs = state
        .get_or_load_ui_preferences(&mut service, pw)
        .map_err(FrontendError::from)?;
    let max_stored_cards = ui_prefs.max_stored_cards.clamp(100, 10_000);
    let now_secs = unix_now_secs();

    let mut card_store: CardStore =
        load_store_or_default(&mut service, STORE_MARKET_CARDS, pw).map_err(FrontendError::from)?;
    let before_active_ads =
        crate::services::market_service::collect_active_ads_by_did(&card_store, now_secs);
    let mut address_book: FrontendAddressBook =
        load_store_or_default(&mut service, STORE_ADDRESS_BOOK, pw).map_err(FrontendError::from)?;
    let mut reg = state
        .get_or_load_wot_register(&mut service, pw)
        .map_err(FrontendError::from)?;

    let mut card_store_changed = false;
    let mut address_book_changed = false;
    let mut wot_changed = false;

    for item in items {
        match item.kind.as_str() {
            PEER_ITEM_KIND_CARD_OWN => {
                let env: CardEnvelope = match serde_json::from_slice(&item.bytes) {
                    Ok(v) => v,
                    Err(e) => {
                        summary.warnings.push(format!(
                            "Ignored malformed own card '{}': {e}",
                            item.filename
                        ));
                        continue;
                    }
                };
                let signer_matches_peer = verify_sd_card(&env.card_wire)
                    .ok()
                    .and_then(|c| canonicalize_did(&c.payload.did).ok())
                    .is_some_and(|did| did == peer_can);
                if !signer_matches_peer {
                    summary.warnings.push(format!(
                        "Ignored own card '{}' whose signer does not match peer DID",
                        item.filename
                    ));
                    continue;
                }
                let ingest = ingest_card_envelope_in_memory(
                    &env,
                    None,
                    now_secs,
                    max_stored_cards,
                    &service,
                    own_pk_bytes,
                    &mut card_store,
                    &mut address_book,
                )
                .map_err(FrontendError::from)?;
                card_store_changed |= ingest.card_store_changed;
                address_book_changed |= ingest.address_book_changed;
                if matches!(ingest.accept_outcome, AcceptOutcome::Accepted { .. }) {
                    summary.cards_imported += 1;
                }
            }
            PEER_ITEM_KIND_CARD_BUNDLE => {
                let bundle = match decode_and_verify_card_bundle(&item.bytes) {
                    Ok(b) => b,
                    Err(e) => {
                        summary
                            .warnings
                            .push(format!("Rejected invalid card bundle: {e}"));
                        continue;
                    }
                };
                let writer_matches_peer = canonicalize_did(&bundle.writer_did)
                    .ok()
                    .is_some_and(|did| did == peer_can);
                if !writer_matches_peer {
                    summary.warnings.push(
                        "Rejected card bundle whose writer signature does not match authenticated peer"
                            .to_string(),
                    );
                    continue;
                }
                for env in &bundle.envelopes {
                    let ingest = ingest_card_envelope_in_memory(
                        env,
                        Some(bundle.writer_did.as_str()),
                        now_secs,
                        max_stored_cards,
                        &service,
                        own_pk_bytes,
                        &mut card_store,
                        &mut address_book,
                    )
                    .map_err(FrontendError::from)?;
                    card_store_changed |= ingest.card_store_changed;
                    address_book_changed |= ingest.address_book_changed;
                    if matches!(ingest.accept_outcome, AcceptOutcome::Accepted { .. }) {
                        summary.cards_imported += 1;
                    }
                }
            }
            PEER_ITEM_KIND_WOT_SYNC => {
                let pkg: WotSyncPackage = match serde_json::from_slice(&item.bytes) {
                    Ok(p) => p,
                    Err(e) => {
                        summary
                            .warnings
                            .push(format!("Ignored malformed trust package: {e}"));
                        continue;
                    }
                };
                match state.ingest_wot_sync_package_in_memory(
                    &mut service,
                    &mut reg,
                    &pkg,
                    Some(peer_can.as_str()),
                    now_secs,
                    pw,
                ) {
                    Ok(stats) => {
                        let wot_delta = stats.imported + stats.updated + stats.merged;
                        if wot_delta > 0 || stats.pruned_orphans > 0 {
                            wot_changed = true;
                        }
                        if wot_delta > 0 {
                            summary.wot_lists_imported += wot_delta;
                            summary.wot_entries_updated += wot_delta;
                        }
                    }
                    Err(e) => {
                        summary
                            .warnings
                            .push(format!("Rejected trust package: {}", e.message));
                    }
                }
            }
            _ => {}
        }
    }

    if card_store_changed || address_book_changed || wot_changed {
        let mut next_sync_state: Option<crate::state::StoredSyncState> = None;
        if card_store_changed {
            let mut sync_state =
                load_store_or_default(&mut service, crate::state::STORE_MARKET_SYNC, pw)
                    .map_err(FrontendError::from)?;
            crate::services::market_service::record_newly_arrived_ads_with_service(
                &service,
                &before_active_ads,
                &card_store,
                &mut sync_state,
                Some(&reg),
                &ui_prefs,
                now_secs,
            )?;
            next_sync_state = Some(sync_state);
        }
        let mut batch = ProfileBatchCommit::new();
        if card_store_changed {
            batch.card_store(card_store);
        }
        if address_book_changed {
            batch.contacts(address_book);
        }
        if wot_changed {
            batch.wot(reg);
        }
        if let Some(sync_state) = next_sync_state {
            batch.sync_state(sync_state);
        }
        batch
            .commit(state, &mut service, pw)
            .map_err(FrontendError::from)?;
    }

    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{
        CardFieldVisibility, FieldAudience, FrontendContact, FrontendSaveMyMarketProfileRequest,
        FrontendUserProfile,
    };
    use crate::services::fs_helpers::TempDirGuard;
    use crate::services::local_peer::{
        connect_and_exchange_with_builder, start_host_session, HostSessionMode,
    };
    use crate::services::market_service::save_my_market_profile_impl;
    use ed25519_dalek::{Signer, SigningKey};
    use human_money_core::app_service::AppService;
    use human_money_core::{MnemonicLanguage, ProfileCreationOrigin};
    use humoco_market::accept_envelope_manual;
    use std::path::Path;
    use std::sync::{Arc, Mutex};

    fn temp_dir(name: &str) -> TempDirGuard {
        TempDirGuard(crate::test_support::temp_test_dir(name))
    }

    const ALICE_PHRASE: &str =
        "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
    const BOB_PHRASE: &str = "zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo wrong";
    const CAROL_PHRASE: &str =
        "legal winner thank year wave sausage worth useful legal winner thank yellow";

    fn setup_unlocked_state(
        dir: &Path,
        profile_name: &str,
        phrase: &str,
        password: &str,
    ) -> (Arc<AppState>, String) {
        let mut service = AppService::new(dir).unwrap();
        service
            .create_profile(
                profile_name,
                phrase,
                None,
                password,
                MnemonicLanguage::English,
                format!("dev-{profile_name}"),
                true,
                ProfileCreationOrigin::Fresh,
            )
            .unwrap();
        let folder = service.list_profiles().unwrap()[0].folder_name.clone();
        service
            .login(&folder, password, false, format!("dev-{profile_name}"))
            .unwrap();
        let user_id = service
            .with_wallet(|w| w.get_user_id().to_string())
            .unwrap();
        let state = Arc::new(AppState::new(service));
        (state, canonicalize_did(&user_id).unwrap())
    }

    fn publish_profile_card(state: &AppState, name: &str, skill_name: &str, pw: &str) {
        save_my_market_profile_impl(
            FrontendSaveMyMarketProfileRequest {
                profile: FrontendUserProfile {
                    first_name: Some(name.to_string()),
                    community: Some("Berlin".to_string()),
                    ..Default::default()
                },
                visibility: CardFieldVisibility {
                    name: FieldAudience::Everyone,
                    community: FieldAudience::Everyone,
                    ..Default::default()
                },
                skills: vec![humoco_market::Skill {
                    title: skill_name.to_string(),
                    text: None,
                    pricing: None,
                    is_remote: false,
                }],
                max_hops: 3,
                validity_years: 2,
                allow_inquiries: true,
                published: Some(true),
            },
            Some(pw.to_string()),
            state,
        )
        .unwrap();
    }

    fn add_trusted_contact(
        state: &AppState,
        target_did: &str,
        first_name: &str,
        trust_level: u8,
        pw: &str,
    ) {
        let mut svc = state
            .authorize_and_lock(RequiredAccess::DailyPay, Some(pw))
            .unwrap();
        state
            .save_contact(
                &mut svc,
                FrontendContact {
                    did: target_did.to_string(),
                    profile: FrontendUserProfile {
                        first_name: Some(first_name.to_string()),
                        ..Default::default()
                    },
                    tags: vec![],
                    added_at: unix_now_secs().to_string(),
                    notes: None,
                    trust_level: Some(trust_level),
                    desired_hops: None,
                    has_peer_list: false,
                    peer_list_updated_at: None,
                    is_mutual_contact: false,
                    syncs: vec![],
                    group_id: None,
                    account_label: None,
                    group_name: None,
                },
                Some(pw),
            )
            .unwrap();
    }

    fn seed_third_party_card(host: &AppState, third_party_state: &AppState, pw: &str) -> String {
        let mut svc = third_party_state
            .authorize_and_lock(RequiredAccess::DailyPay, Some(pw))
            .unwrap();
        let third_market = load_own_market_profile_state(third_party_state, &mut svc, Some(pw))
            .unwrap()
            .last_card
            .unwrap();
        drop(svc);
        let third_did = canonicalize_did(&third_market.payload.did).unwrap();
        let wire = render_wire(&third_market, 1, WireFilter::Full).unwrap();
        let env = CardEnvelope {
            card_wire: wire,
            hops: 1,
        };

        let mut host_svc = host
            .authorize_and_lock(RequiredAccess::DailyPay, Some(pw))
            .unwrap();
        let mut store: CardStore =
            load_store_or_default(&mut host_svc, STORE_MARKET_CARDS, Some(pw)).unwrap();
        let outcome =
            accept_envelope_manual(&mut store, &env, unix_now_secs(), 1000, None, &|_| false);
        assert!(matches!(outcome, AcceptOutcome::Accepted { .. }));
        let mut batch = ProfileBatchCommit::new();
        batch.card_store(store);
        batch.commit(host, &mut host_svc, Some(pw)).unwrap();
        third_did
    }

    #[tokio::test]
    async fn stranger_sync_leaks_zero_wot_and_zero_third_party_cards() {
        let pw = "pw-local-sync-test";
        let alice_dir = temp_dir("stranger_alice");
        let bob_dir = temp_dir("stranger_bob");
        let carol_dir = temp_dir("stranger_carol");

        let (alice_state, alice_did) =
            setup_unlocked_state(&alice_dir.0, "Alice", ALICE_PHRASE, pw);
        let (bob_state, bob_did) = setup_unlocked_state(&bob_dir.0, "Bob", BOB_PHRASE, pw);
        let (carol_state, carol_did) =
            setup_unlocked_state(&carol_dir.0, "Carol", CAROL_PHRASE, pw);

        // Positive setup baseline: Alice publishes her own card, knows & trusts Carol (level 2),
        // AND stores Carol's third-party business card + WoT endorsement.
        publish_profile_card(&alice_state, "Alice", "Woodworking", pw);
        publish_profile_card(&carol_state, "Carol", "Organic apples", pw);
        publish_profile_card(&bob_state, "Bob", "Bicycle repair", pw);
        add_trusted_contact(&alice_state, &carol_did, "Carol", 2, pw);
        let seeded_carol_did = seed_third_party_card(&alice_state, &carol_state, pw);
        assert_eq!(seeded_carol_did, carol_did);

        // Verify baseline export TO Carol (level >= 1) WOULD include Carol + WoT, proving
        // the data exists in Alice's store and stranger gating actively suppresses it.
        let (carol_items, _) = build_sync_items_for_peer_impl(
            &alice_state,
            &carol_did,
            &LocalPeerSyncOptionsDto::default(),
            Some(pw),
        )
        .unwrap();
        assert!(carol_items
            .iter()
            .any(|i| i.kind == PEER_ITEM_KIND_WOT_SYNC));

        // Stranger Bob (trust_level == 0 for both Alice and Bob) connects over local loopback peer tunnel.
        let alice_for_host = Arc::clone(&alice_state);
        let captured_bob_items_from_alice: Arc<Mutex<Vec<String>>> =
            Arc::new(Mutex::new(Vec::new()));
        let captured_clone = Arc::clone(&captured_bob_items_from_alice);

        let opts = LocalPeerSyncOptionsDto::default();
        let host_handler: crate::services::local_peer::HostExchangeHandler =
            Arc::new(move |peer_did, incoming| {
                let (reply, mut sum) =
                    build_sync_items_for_peer_impl(&alice_for_host, peer_did, &opts, Some(pw))
                        .map_err(|e| e.message)?;
                for item in &reply {
                    captured_clone.lock().unwrap().push(item.kind.clone());
                }
                sum = apply_incoming_sync_items_impl(
                    &alice_for_host,
                    peer_did,
                    incoming,
                    sum,
                    Some(pw),
                )
                .map_err(|e| e.message)?;
                Ok((reply, Some(sum)))
            });

        let (host_did, host_sk) = {
            let svc = alice_state
                .authorize_and_lock(RequiredAccess::DailyPay, Some(pw))
                .unwrap();
            svc.with_wallet_and_identity(|_, id| (id.user_id.clone(), id.signing_key.clone()))
                .unwrap()
        };
        let handle = start_host_session(
            host_did,
            host_sk,
            "Alice Host".into(),
            HostSessionMode::SyncHandler(host_handler),
            true,
        )
        .await
        .unwrap();

        let (bob_did_raw, bob_sk) = {
            let svc = bob_state
                .authorize_and_lock(RequiredAccess::DailyPay, Some(pw))
                .unwrap();
            svc.with_wallet_and_identity(|_, id| (id.user_id.clone(), id.signing_key.clone()))
                .unwrap()
        };
        let outgoing_summary: Arc<Mutex<Option<LocalPeerSyncSummaryDto>>> =
            Arc::new(Mutex::new(None));
        let sum_slot = Arc::clone(&outgoing_summary);
        let bob_for_client = Arc::clone(&bob_state);

        let exch = connect_and_exchange_with_builder(
            &handle.connect_uri,
            bob_did_raw,
            bob_sk,
            "Bob Phone".into(),
            move |verified_host_did| {
                let (items, sum) = build_sync_items_for_peer_impl(
                    &bob_for_client,
                    verified_host_did,
                    &LocalPeerSyncOptionsDto::default(),
                    Some(pw),
                )
                .map_err(|e| e.message)?;
                *sum_slot.lock().unwrap() = Some(sum);
                Ok(items)
            },
            true,
        )
        .await
        .unwrap();

        // Bob MUST NOT receive any WoT list or Carol's third-party card from Alice:
        assert!(
            exch.received_items
                .iter()
                .all(|i| i.kind == PEER_ITEM_KIND_CARD_OWN),
            "Stranger Bob must receive ONLY own card, got {:?}",
            exch.received_items
                .iter()
                .map(|i| &i.kind)
                .collect::<Vec<_>>()
        );
        assert_eq!(exch.received_items.len(), 1);
        assert_eq!(
            *captured_bob_items_from_alice.lock().unwrap(),
            vec![PEER_ITEM_KIND_CARD_OWN.to_string()]
        );

        let seed = outgoing_summary.lock().unwrap().clone().unwrap();
        assert_eq!(seed.peer_trust_level, 0);
        assert_eq!(seed.sent_wot_entries, 0);
        assert_eq!(seed.sent_cards_count, 1);

        let bob_final = apply_incoming_sync_items_impl(
            &bob_state,
            &exch.peer_did,
            &exch.received_items,
            seed,
            Some(pw),
        )
        .unwrap();
        assert_eq!(bob_final.cards_imported, 1);
        assert_eq!(bob_final.wot_lists_imported, 0);

        // Verify Bob's stores contain Alice's card ONLY (not Carol's) and zero third-party WoT!
        let mut bob_svc = bob_state
            .authorize_and_lock(RequiredAccess::DailyPay, Some(pw))
            .unwrap();
        let bob_cards: CardStore =
            load_store_or_default(&mut bob_svc, STORE_MARKET_CARDS, Some(pw)).unwrap();
        assert!(bob_cards.cards.contains_key(&alice_did));
        assert!(!bob_cards.cards.contains_key(&carol_did));

        let bob_reg = bob_state
            .get_or_load_wot_register(&mut bob_svc, Some(pw))
            .unwrap();
        assert!(bob_reg.raw_list_store.is_empty());

        // And Alice received Bob's own card
        let mut alice_svc = alice_state
            .authorize_and_lock(RequiredAccess::DailyPay, Some(pw))
            .unwrap();
        let alice_cards: CardStore =
            load_store_or_default(&mut alice_svc, STORE_MARKET_CARDS, Some(pw)).unwrap();
        assert!(alice_cards.cards.contains_key(&bob_did));

        handle.stop();
    }

    #[tokio::test]
    async fn trusted_friends_bidirectional_sync_exchanges_cards_and_wot_in_one_shot() {
        let pw = "pw-local-sync-friends";
        let alice_dir = temp_dir("friends_alice");
        let bob_dir = temp_dir("friends_bob");
        let carol_dir = temp_dir("friends_carol");

        let (alice_state, alice_did) =
            setup_unlocked_state(&alice_dir.0, "Alice", ALICE_PHRASE, pw);
        let (bob_state, bob_did) = setup_unlocked_state(&bob_dir.0, "Bob", BOB_PHRASE, pw);
        let (carol_state, carol_did) =
            setup_unlocked_state(&carol_dir.0, "Carol", CAROL_PHRASE, pw);

        // Mutual trust level 2 between Alice & Bob; Alice also trusts Carol + holds Carol's card.
        add_trusted_contact(&alice_state, &bob_did, "Bob", 2, pw);
        add_trusted_contact(&alice_state, &carol_did, "Carol", 2, pw);
        add_trusted_contact(&bob_state, &alice_did, "Alice", 2, pw);

        publish_profile_card(&alice_state, "Alice", "Bread", pw);
        publish_profile_card(&bob_state, "Bob", "Honey", pw);
        publish_profile_card(&carol_state, "Carol", "Apples", pw);
        seed_third_party_card(&alice_state, &carol_state, pw);

        let alice_for_host = Arc::clone(&alice_state);
        let opts = LocalPeerSyncOptionsDto::default();
        let host_handler: crate::services::local_peer::HostExchangeHandler =
            Arc::new(move |peer_did, incoming| {
                let (reply, mut sum) =
                    build_sync_items_for_peer_impl(&alice_for_host, peer_did, &opts, Some(pw))
                        .map_err(|e| e.message)?;
                sum = apply_incoming_sync_items_impl(
                    &alice_for_host,
                    peer_did,
                    incoming,
                    sum,
                    Some(pw),
                )
                .map_err(|e| e.message)?;
                Ok((reply, Some(sum)))
            });

        let (host_did, host_sk) = {
            let svc = alice_state
                .authorize_and_lock(RequiredAccess::DailyPay, Some(pw))
                .unwrap();
            svc.with_wallet_and_identity(|_, id| (id.user_id.clone(), id.signing_key.clone()))
                .unwrap()
        };
        let handle = start_host_session(
            host_did,
            host_sk,
            "Alice Host".into(),
            HostSessionMode::SyncHandler(host_handler),
            true,
        )
        .await
        .unwrap();

        let (bob_did_raw, bob_sk) = {
            let svc = bob_state
                .authorize_and_lock(RequiredAccess::DailyPay, Some(pw))
                .unwrap();
            svc.with_wallet_and_identity(|_, id| (id.user_id.clone(), id.signing_key.clone()))
                .unwrap()
        };
        let outgoing_summary: Arc<Mutex<Option<LocalPeerSyncSummaryDto>>> =
            Arc::new(Mutex::new(None));
        let sum_slot = Arc::clone(&outgoing_summary);
        let bob_for_client = Arc::clone(&bob_state);

        let exch = connect_and_exchange_with_builder(
            &handle.connect_uri,
            bob_did_raw,
            bob_sk,
            "Bob Phone".into(),
            move |verified_host_did| {
                let (items, sum) = build_sync_items_for_peer_impl(
                    &bob_for_client,
                    verified_host_did,
                    &LocalPeerSyncOptionsDto::default(),
                    Some(pw),
                )
                .map_err(|e| e.message)?;
                *sum_slot.lock().unwrap() = Some(sum);
                Ok(items)
            },
            true,
        )
        .await
        .unwrap();

        let seed = outgoing_summary.lock().unwrap().clone().unwrap();
        assert_eq!(seed.peer_trust_level, 2);
        assert!(seed.sent_wot_entries >= 1);

        let bob_final = apply_incoming_sync_items_impl(
            &bob_state,
            &exch.peer_did,
            &exch.received_items,
            seed,
            Some(pw),
        )
        .unwrap();

        // Bob received BOTH Alice's card AND Carol's forwarded card + Alice's WoT in 1 round-trip!
        assert_eq!(bob_final.cards_imported, 2);
        assert_eq!(bob_final.wot_lists_imported, 1);
        assert!(bob_final.wot_entries_updated >= 1);

        let mut bob_svc = bob_state
            .authorize_and_lock(RequiredAccess::DailyPay, Some(pw))
            .unwrap();
        let bob_cards: CardStore =
            load_store_or_default(&mut bob_svc, STORE_MARKET_CARDS, Some(pw)).unwrap();
        assert!(bob_cards.cards.contains_key(&alice_did));
        assert!(bob_cards.cards.contains_key(&carol_did));
        let bob_reg = bob_state
            .get_or_load_wot_register(&mut bob_svc, Some(pw))
            .unwrap();
        assert!(!bob_reg.raw_list_store.is_empty());

        // Host Alice received Bob's card AND Bob's WoT in the same round-trip!
        let snap = handle.snapshot();
        assert_eq!(snap.received_exchanges.len(), 1);
        let host_sum = snap.received_exchanges[0].sync_summary.as_ref().unwrap();
        assert_eq!(host_sum.peer_trust_level, 2);
        assert_eq!(host_sum.cards_imported, 1);
        assert_eq!(host_sum.wot_lists_imported, 1);
        assert_eq!(snap.received_exchanges[0].sas_code, exch.sas_code);

        handle.stop();
    }

    fn make_signed_server_offender_record(seed: u8, now: u64) -> humoco_wot::ServerOffenderRecord {
        use humoco_wot::{
            ServerOffenderRecord, WotEquivocationProof, WotLockDelegation, WotLockReceipt,
            WotLockReceiptKind,
        };
        let lock_sk = SigningKey::from_bytes(&[seed; 32]);
        let admin_sk = SigningKey::from_bytes(&[seed.wrapping_add(50); 32]);
        let lock_pub = lock_sk.verifying_key().to_bytes();
        let admin_pub = admin_sk.verifying_key().to_bytes();
        let make_r = |child: [u8; 32]| {
            let mut r = WotLockReceipt {
                kind: WotLockReceiptKind::FirstWrite,
                lock_pub,
                bucket: [0x11; 32],
                slot: [seed; 32],
                child_lock: child,
                entry_hash: [0x33; 32],
                retain_until_quarter: 8140,
                write_seq: 1,
                bucket_head: [0x44; 32],
                recipient_nonce: [0x55; 32],
                sig: [0u8; 64],
            };
            r.sig = lock_sk.sign(&r.digest()).to_bytes();
            r
        };
        let mut del = WotLockDelegation {
            admin_pub,
            lock_pub,
            write_url: format!("https://sync{seed}.example/sync.php"),
            read_url: format!("https://sync{seed}.example/d"),
            issued_at: now - 10,
            sig: [0u8; 64],
        };
        del.sig = admin_sk.sign(del.canonical_message().as_bytes()).to_bytes();
        ServerOffenderRecord {
            proof: WotEquivocationProof {
                receipt_a: make_r([0xAA; 32]),
                receipt_b: make_r([0xBB; 32]),
            },
            delegation: Some(del),
            recorded_at: now,
        }
    }

    #[tokio::test]
    async fn trusted_sync_propagates_server_equivocations_and_clears_removed_coordinates() {
        let pw = "pw-local-sync-equiv";
        let alice_dir = temp_dir("equiv_alice");
        let bob_dir = temp_dir("equiv_bob");

        let (alice_state, alice_did) =
            setup_unlocked_state(&alice_dir.0, "Alice", ALICE_PHRASE, pw);
        let (bob_state, bob_did) = setup_unlocked_state(&bob_dir.0, "Bob", BOB_PHRASE, pw);

        add_trusted_contact(&alice_state, &bob_did, "Bob", 2, pw);
        add_trusted_contact(&bob_state, &alice_did, "Alice", 2, pw);

        // 1. Alice initially publishes card WITH coordinates
        save_my_market_profile_impl(
            FrontendSaveMyMarketProfileRequest {
                profile: FrontendUserProfile {
                    first_name: Some("Alice".to_string()),
                    community: Some("Berlin".to_string()),
                    coordinates: Some("52.5200, 13.4050".to_string()),
                    ..Default::default()
                },
                visibility: CardFieldVisibility {
                    name: FieldAudience::Everyone,
                    community: FieldAudience::Everyone,
                    coordinates: FieldAudience::Everyone,
                    ..Default::default()
                },
                skills: vec![],
                max_hops: 3,
                validity_years: 2,
                allow_inquiries: true,
                published: Some(true),
            },
            Some(pw.to_string()),
            &alice_state,
        )
        .unwrap();

        // Record a verified ServerOffenderRecord on Alice
        let offender_rec = make_signed_server_offender_record(91, unix_now_secs());
        let expected_lock_pub = offender_rec.proof.receipt_a.lock_pub;
        {
            let mut svc = alice_state
                .authorize_and_lock(RequiredAccess::DailyPay, Some(pw))
                .unwrap();
            let mut list = alice_state
                .get_or_load_server_offender_list(&mut svc, Some(pw))
                .unwrap();
            assert_eq!(
                list.merge_verified_records(&[offender_rec], unix_now_secs()),
                1
            );
            crate::l2_lifecycle::save_server_offender_list(&mut svc, &list, Some(pw)).unwrap();
            alice_state.write_cache_slot_for_service(&svc, |c| &mut c.server_offenders, Some(list));
        }

        // First sync: Bob receives Alice's coordinates AND Alice's ServerOffenderRecord
        let (items1, sum1) = build_sync_items_for_peer_impl(
            &alice_state,
            &bob_did,
            &LocalPeerSyncOptionsDto::default(),
            Some(pw),
        )
        .unwrap();
        apply_incoming_sync_items_impl(&bob_state, &alice_did, &items1, sum1, Some(pw)).unwrap();

        {
            let mut bob_svc = bob_state
                .authorize_and_lock(RequiredAccess::DailyPay, Some(pw))
                .unwrap();
            let bob_offenders = bob_state
                .get_or_load_server_offender_list(&mut bob_svc, Some(pw))
                .unwrap();
            assert!(
                bob_offenders.revoked_lock_pubs.contains(&expected_lock_pub),
                "server equivocation evidence must propagate over LAN peer WoT sync"
            );
            let bob_contacts = bob_state.load_contacts(&mut bob_svc, Some(pw)).unwrap();
            let alice_contact = bob_contacts.iter().find(|c| c.did == alice_did).unwrap();
            assert!(
                alice_contact
                    .profile
                    .coordinates
                    .as_deref()
                    .is_some_and(|c| !c.is_empty()),
                "initial coordinates must be saved on Bob's contact"
            );
        }

        // 2. Alice updates her card and REMOVES coordinates
        save_my_market_profile_impl(
            FrontendSaveMyMarketProfileRequest {
                profile: FrontendUserProfile {
                    first_name: Some("Alice".to_string()),
                    community: Some("Berlin".to_string()),
                    coordinates: None,
                    ..Default::default()
                },
                visibility: CardFieldVisibility {
                    name: FieldAudience::Everyone,
                    community: FieldAudience::Everyone,
                    coordinates: FieldAudience::Nobody,
                    ..Default::default()
                },
                skills: vec![],
                max_hops: 3,
                validity_years: 2,
                allow_inquiries: true,
                published: Some(true),
            },
            Some(pw.to_string()),
            &alice_state,
        )
        .unwrap();

        let (items2, sum2) = build_sync_items_for_peer_impl(
            &alice_state,
            &bob_did,
            &LocalPeerSyncOptionsDto::default(),
            Some(pw),
        )
        .unwrap();
        let res2 = apply_incoming_sync_items_impl(&bob_state, &alice_did, &items2, sum2, Some(pw))
            .unwrap();
        assert_eq!(res2.cards_imported, 1);
        assert_eq!(
            res2.wot_lists_imported, 0,
            "unchanged repeat WoT sync must report 0 imported lists"
        );
        assert_eq!(
            res2.wot_entries_updated, 0,
            "unchanged repeat WoT sync must report 0 updated entries"
        );

        let mut bob_svc = bob_state
            .authorize_and_lock(RequiredAccess::DailyPay, Some(pw))
            .unwrap();
        let bob_contacts = bob_state.load_contacts(&mut bob_svc, Some(pw)).unwrap();
        let alice_contact = bob_contacts.iter().find(|c| c.did == alice_did).unwrap();
        assert_eq!(
            alice_contact.profile.coordinates, None,
            "removed coordinates on updated SdCard must clear stored contact coordinates"
        );
    }

    fn publish_test_card(
        state: &AppState,
        pw: &str,
        first_name: &str,
        coords: Option<&str>,
        published: bool,
    ) {
        save_my_market_profile_impl(
            FrontendSaveMyMarketProfileRequest {
                profile: FrontendUserProfile {
                    first_name: Some(first_name.to_string()),
                    coordinates: coords.map(ToString::to_string),
                    ..Default::default()
                },
                visibility: CardFieldVisibility {
                    name: FieldAudience::Everyone,
                    coordinates: if coords.is_some() {
                        FieldAudience::Everyone
                    } else {
                        FieldAudience::Nobody
                    },
                    ..Default::default()
                },
                skills: vec![],
                max_hops: 3,
                validity_years: 2,
                allow_inquiries: true,
                published: Some(published),
            },
            Some(pw.to_string()),
            state,
        )
        .unwrap();
    }

    #[tokio::test]
    async fn tombstone_clears_stored_contact_coordinates() {
        let pw = "pw-local-sync-tomb";
        let alice_dir = temp_dir("tomb_alice");
        let bob_dir = temp_dir("tomb_bob");
        let (alice_state, alice_did) =
            setup_unlocked_state(&alice_dir.0, "Alice", ALICE_PHRASE, pw);
        let (bob_state, bob_did) = setup_unlocked_state(&bob_dir.0, "Bob", BOB_PHRASE, pw);
        add_trusted_contact(&alice_state, &bob_did, "Bob", 2, pw);
        add_trusted_contact(&bob_state, &alice_did, "Alice", 2, pw);

        // Positive baseline: published card saves coordinates
        publish_test_card(&alice_state, pw, "Alice", Some("48.2082, 16.3738"), true);
        let (items1, sum1) = build_sync_items_for_peer_impl(
            &alice_state,
            &bob_did,
            &LocalPeerSyncOptionsDto::default(),
            Some(pw),
        )
        .unwrap();
        let res1 = apply_incoming_sync_items_impl(&bob_state, &alice_did, &items1, sum1, Some(pw))
            .unwrap();
        assert_eq!(res1.cards_imported, 1);

        // Unpublishing issues a tombstone (empty disclosures) which must clear coordinates too
        publish_test_card(&alice_state, pw, "Alice", Some("48.2082, 16.3738"), false);
        let (tomb_items, tomb_sum) = build_sync_items_for_peer_impl(
            &alice_state,
            &bob_did,
            &LocalPeerSyncOptionsDto::default(),
            Some(pw),
        )
        .unwrap();
        let tomb_res =
            apply_incoming_sync_items_impl(&bob_state, &alice_did, &tomb_items, tomb_sum, Some(pw))
                .unwrap();
        assert_eq!(tomb_res.cards_imported, 1);

        let mut bob_svc = bob_state
            .authorize_and_lock(RequiredAccess::DailyPay, Some(pw))
            .unwrap();
        let contacts = bob_state.load_contacts(&mut bob_svc, Some(pw)).unwrap();
        let alice_contact = contacts.iter().find(|c| c.did == alice_did).unwrap();
        assert_eq!(
            alice_contact.profile.coordinates, None,
            "full card tombstone must also clear stale contact coordinates"
        );
    }

    fn copy_dir_recursive(src: &Path, dst: &Path) {
        std::fs::create_dir_all(dst).unwrap();
        for entry in std::fs::read_dir(src).unwrap() {
            let entry = entry.unwrap();
            let src_path = entry.path();
            let dst_path = dst.join(entry.file_name());
            if src_path.is_dir() {
                copy_dir_recursive(&src_path, &dst_path);
            } else {
                std::fs::copy(&src_path, &dst_path).unwrap();
            }
        }
    }

    async fn seed_real_double_spend_offender(
        alice_state: &Arc<AppState>,
        alice_dir: &Path,
        bob_state: &Arc<AppState>,
        bob_did: &str,
        pw: &str,
    ) {
        use crate::models::{FrontendSourceTransfer, ReceiveCommitMode};
        use crate::services::transfer_service::{create_transfer_bundle_impl, receive_bundle_impl};
        use human_money_core::models::profile::PublicProfile;
        use human_money_core::models::voucher::ValueDefinition;
        use human_money_core::test_utils::{REGULAR_TEST_STANDARD, REGULAR_TEST_STANDARD_TOML};
        use human_money_core::NewVoucherData;
        use std::collections::HashMap;

        let alice_fork_dir = temp_dir("offender_alice_fork");
        let standard_toml = REGULAR_TEST_STANDARD_TOML.clone();
        let mut std_map = HashMap::new();
        std_map.insert(
            REGULAR_TEST_STANDARD.0.immutable.identity.uuid.clone(),
            standard_toml.clone(),
        );
        let local_id = {
            let mut alice_svc = alice_state
                .authorize_and_lock(RequiredAccess::DailyPay, Some(pw))
                .unwrap();
            let uid = alice_svc
                .with_wallet(|w| w.get_user_id().to_string())
                .unwrap();
            alice_svc
                .create_new_voucher(
                    &standard_toml,
                    NewVoucherData {
                        creator_profile: PublicProfile {
                            id: Some(uid),
                            ..Default::default()
                        },
                        nominal_value: ValueDefinition {
                            amount: "100".to_string(),
                            unit: "Taler".to_string(),
                            ..Default::default()
                        },
                        ..Default::default()
                    },
                    Some(pw),
                )
                .unwrap();
            alice_svc
                .with_wallet_and_identity(|w, id| w.list_vouchers(id, None, None, None))
                .unwrap()[0]
                .local_instance_id
                .clone()
        };
        copy_dir_recursive(alice_dir, &alice_fork_dir.0);

        let mut fork_svc = AppService::new(&alice_fork_dir.0).unwrap();
        let fork_folder = fork_svc.list_profiles().unwrap()[0].folder_name.clone();
        fork_svc
            .login(&fork_folder, pw, false, "dev-Alice".to_string())
            .unwrap();
        let alice_fork_state = Arc::new(AppState::new(fork_svc));

        let tx_a = create_transfer_bundle_impl(
            None,
            bob_did.to_string(),
            vec![FrontendSourceTransfer {
                local_instance_id: local_id.clone(),
                amount_to_send: "10".to_string(),
            }],
            None,
            None,
            std_map.clone(),
            Some(false),
            Some(false),
            None,
            Some(pw.to_string()),
            alice_state,
        )
        .await
        .unwrap();
        let tx_b = create_transfer_bundle_impl(
            None,
            bob_did.to_string(),
            vec![FrontendSourceTransfer {
                local_instance_id: local_id,
                amount_to_send: "20".to_string(),
            }],
            None,
            None,
            std_map.clone(),
            Some(false),
            Some(false),
            None,
            Some(pw.to_string()),
            &alice_fork_state,
        )
        .await
        .unwrap();

        receive_bundle_impl(
            None,
            tx_a.bundle_data,
            std_map.clone(),
            Some(pw.to_string()),
            false,
            Some(ReceiveCommitMode::ForceTrustOffline),
            None,
            bob_state,
        )
        .await
        .unwrap();
        let tx_b_res = receive_bundle_impl(
            None,
            tx_b.bundle_data,
            std_map,
            Some(pw.to_string()),
            false,
            Some(ReceiveCommitMode::ForceTrustOffline),
            None,
            bob_state,
        )
        .await;
        let bob_svc = bob_state
            .authorize_and_lock(RequiredAccess::DailyPay, Some(pw))
            .unwrap();
        assert!(
            bob_svc
                .with_wallet(|w| !w.proof_store.proofs.is_empty())
                .unwrap(),
            "conflicting spend must persist SST V5 double-spend proof (res: {:?})",
            tx_b_res
        );
    }

    #[tokio::test]
    async fn known_offender_is_blocked_on_both_egress_and_ingress() {
        let pw = "pw-local-sync-offender";
        let alice_dir = temp_dir("offender_alice");
        let bob_dir = temp_dir("offender_bob");
        let (alice_state, alice_did) =
            setup_unlocked_state(&alice_dir.0, "Alice", ALICE_PHRASE, pw);
        let (bob_state, bob_did) = setup_unlocked_state(&bob_dir.0, "Bob", BOB_PHRASE, pw);
        add_trusted_contact(&alice_state, &bob_did, "Bob", 2, pw);
        add_trusted_contact(&bob_state, &alice_did, "Alice", 2, pw);

        publish_test_card(&alice_state, pw, "Alice", Some("48.2082, 16.3738"), true);
        let (attack_items, attack_seed) = build_sync_items_for_peer_impl(
            &alice_state,
            &bob_did,
            &LocalPeerSyncOptionsDto::default(),
            Some(pw),
        )
        .unwrap();
        assert!(!attack_items.is_empty());

        seed_real_double_spend_offender(&alice_state, &alice_dir.0, &bob_state, &bob_did, pw).await;
        {
            let bob_svc = bob_state
                .authorize_and_lock(RequiredAccess::DailyPay, Some(pw))
                .unwrap();
            assert!(
                bob_svc
                    .with_wallet(|w| matches!(
                        w.check_reputation(&alice_did),
                        TrustStatus::KnownOffender(_)
                    ))
                    .unwrap(),
                "real conflicting spend must mark Alice as KnownOffender with intact WalletSeal"
            );
        }

        // Egress to KnownOffender must produce 0 items
        let (offender_egress, _) = build_sync_items_for_peer_impl(
            &bob_state,
            &alice_did,
            &LocalPeerSyncOptionsDto::default(),
            Some(pw),
        )
        .unwrap();
        assert!(
            offender_egress.is_empty(),
            "egress to known offender must remain empty"
        );

        // Ingress from KnownOffender must ignore all items and emit warning
        let offender_res = apply_incoming_sync_items_impl(
            &bob_state,
            &alice_did,
            &attack_items,
            attack_seed,
            Some(pw),
        )
        .unwrap();
        assert_eq!(offender_res.cards_imported, 0);
        assert_eq!(offender_res.wot_lists_imported, 0);
        assert!(
            offender_res
                .warnings
                .iter()
                .any(|w| w.contains("known offender")),
            "known offender ingress must record warning, got: {:?}",
            offender_res.warnings
        );
    }

    #[tokio::test]
    async fn local_peer_card_ingest_records_first_seen_and_unseen_for_visible_ads() {
        let pw = "pw-local-sync-new-ads";
        let alice_dir = temp_dir("first_seen_alice");
        let bob_dir = temp_dir("first_seen_bob");
        let (alice_state, alice_did) =
            setup_unlocked_state(&alice_dir.0, "Alice", ALICE_PHRASE, pw);
        let (bob_state, bob_did) = setup_unlocked_state(&bob_dir.0, "Bob", BOB_PHRASE, pw);
        add_trusted_contact(&alice_state, &bob_did, "Bob", 2, pw);
        add_trusted_contact(&bob_state, &alice_did, "Alice", 2, pw);

        save_my_market_profile_impl(
            FrontendSaveMyMarketProfileRequest {
                profile: FrontendUserProfile {
                    first_name: Some("Alice".to_string()),
                    ..Default::default()
                },
                visibility: CardFieldVisibility::default(),
                skills: vec![],
                max_hops: 2,
                validity_years: 2,
                allow_inquiries: true,
                published: Some(true),
            },
            Some(pw.to_string()),
            &alice_state,
        )
        .unwrap();
        let alice_ad = crate::services::market_service::upsert_ad_impl(
            crate::models::FrontendAdInput {
                id: None,
                kind: humoco_market::AdKind::Offer,
                category: Default::default(),
                title: "Local Peer Bike".to_string(),
                text: None,
                pricing: None,
                duration_days: 30,
                allow_inquiries: true,
                is_remote: false,
                image_webp_data_uri: None,
                extra_images: None,
                event_at: None,
                event_all_day: false,
                event_location: None,
                event_coordinates: None,
                published: Some(true),
            },
            Some(pw.to_string()),
            &alice_state,
        )
        .unwrap();
        let alice_ad_id = alice_ad.ads[0].id.clone();
        crate::services::market_service::set_card_published_impl(
            true,
            Some(pw.to_string()),
            &alice_state,
        )
        .await
        .unwrap();

        let (items, seed) = build_sync_items_for_peer_impl(
            &alice_state,
            &bob_did,
            &LocalPeerSyncOptionsDto::default(),
            Some(pw),
        )
        .unwrap();
        let res = apply_incoming_sync_items_impl(&bob_state, &alice_did, &items, seed, Some(pw))
            .unwrap();
        assert!(res.cards_imported >= 1);

        let bob_sync: crate::state::StoredSyncState = {
            let mut s = bob_state.authorize_and_lock(RequiredAccess::DailyPay, Some(pw)).unwrap();
            load_store_or_default(&mut s, crate::state::STORE_MARKET_SYNC, Some(pw)).unwrap()
        };
        assert!(bob_sync.ad_first_seen_at.contains_key(&alice_ad_id));
        assert!(bob_sync.unseen_ad_ids.contains(&alice_ad_id));
    }
}
