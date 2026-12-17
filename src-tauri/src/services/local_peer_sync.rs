use humoco_market::{
    accept_envelope_manual, accept_envelope_with_writer, build_card_bundle,
    decode_and_verify_card_bundle, encode_signed_card_bundle, extract_card_coordinates,
    extract_public_profile, parse_coordinates_pair, render_wire, verify_sd_card, AcceptOutcome,
    CardEnvelope, CardStore, StoredCard, WireFilter,
};
use humoco_wot::{SyncScope, WotSyncPackage};
use serde::{Deserialize, Serialize};

use crate::models::{FrontendAddressBook, FrontendError};
use crate::services::local_peer::{LocalPeerExchangeResultDto, LocalPeerSyncSummaryDto};
use crate::services::market_service::load_own_market_profile_state;
use crate::state::{
    apply_card_coordinates_to_contact, apply_contact_update_from_card, canonicalize_did,
    clear_contact_picture_on_card_tombstone, load_store_or_default, AppState, ProfileBatchCommit,
    RequiredAccess, STORE_ADDRESS_BOOK, STORE_MARKET_CARDS,
};
use humoco_market::local_peer::PeerTransferItem;

const LOCAL_PEER_CARD_BUNDLE_MAX_BYTES: usize = 1_500_000;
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

fn is_self_pubkey(own_pk_bytes: Option<[u8; 32]>, card_did: &str) -> bool {
    let Some(my_pk) = own_pk_bytes else {
        return false;
    };
    human_money_core::crypto::get_pubkey_from_user_id(card_did)
        .ok()
        .map(|pk| *pk.as_bytes() == my_pk)
        .unwrap_or(false)
}

#[allow(clippy::too_many_arguments)]
fn apply_card_envelope_to_stores(
    env: &CardEnvelope,
    writer_did: Option<&str>,
    now_secs: u64,
    max_stored_cards: usize,
    service: &human_money_core::app_service::AppService,
    own_pk_bytes: Option<[u8; 32]>,
    card_store: &mut CardStore,
    address_book: &mut FrontendAddressBook,
    card_store_changed: &mut bool,
    address_book_changed: &mut bool,
) -> bool {
    if let Ok(card) = verify_sd_card(&env.card_wire) {
        if is_self_pubkey(own_pk_bytes, &card.payload.did) {
            return false;
        }
    }

    let outcome = service.with_wallet(|wallet| {
        let is_offender = |did: &str| {
            use human_money_core::models::conflict::TrustStatus;
            matches!(wallet.check_reputation(did), TrustStatus::KnownOffender(_))
        };
        let own_coords = wallet
            .profile
            .coordinates
            .as_deref()
            .and_then(parse_coordinates_pair);
        if let Some(writer) = writer_did {
            accept_envelope_with_writer(
                card_store,
                env,
                Some(writer),
                now_secs,
                max_stored_cards,
                own_coords,
                &is_offender,
            )
        } else {
            accept_envelope_manual(
                card_store,
                env,
                now_secs,
                max_stored_cards,
                own_coords,
                &is_offender,
            )
        }
    });

    if let Ok(AcceptOutcome::Accepted { did, .. }) = outcome {
        *card_store_changed = true;
        if let Some(stored) = card_store.cards.get(&did) {
            if stored.card.disclosures.is_empty() {
                if clear_contact_picture_on_card_tombstone(address_book, &did) {
                    *address_book_changed = true;
                }
            } else {
                let card_syncs =
                    crate::services::sync_endpoints::sanitize_untrusted_sync_descriptors(
                        &stored.card.payload.drops,
                        humoco_market::MAX_CARD_DROPS,
                    );
                let card_profile = extract_public_profile(&stored.card);
                let card_coords = extract_card_coordinates(&stored.card);
                if apply_contact_update_from_card(
                    address_book,
                    &did,
                    &card_syncs,
                    Some(&card_profile),
                ) {
                    *address_book_changed = true;
                }
                if let Some(coords) = card_coords.as_deref() {
                    if apply_card_coordinates_to_contact(address_book, &did, Some(coords)) {
                        *address_book_changed = true;
                    }
                }
            }
        }
        return true;
    }

    false
}

/// Builds outgoing local-peer payloads for an ALREADY authenticated `peer_did` according to
/// the caller's subjective trust gate:
/// - `level == 0` (stranger): AT MOST own published card (`card_own`); 0 third-party cards and 0 WoT.
/// - `level >= 1` (trusted friend): own card + reachable forwarded cards (`card_bundle`) + WoT (`wot_sync`).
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
    let mut items = Vec::new();
    let now_secs = unix_now_secs();

    let own_wire: Option<String> = if options.share_cards {
        match load_own_market_profile_state(state, &mut service, pw) {
            Ok(own_market) if own_market.published => own_market.last_card.as_ref().and_then(|c| {
                if !c.disclosures.is_empty() && c.payload.valid_until > now_secs {
                    render_wire(c, 1, WireFilter::Full)
                } else {
                    None
                }
            }),
            _ => None,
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
        let card_store: CardStore =
            load_store_or_default(&mut service, STORE_MARKET_CARDS, pw).unwrap_or_default();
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

        let other_cards: Vec<&StoredCard> = card_store
            .cards
            .values()
            .filter(|sc| {
                let did = canonicalize_did(&sc.card.payload.did)
                    .unwrap_or_else(|_| sc.card.payload.did.clone());
                did != own_can && did != peer_can
            })
            .collect();

        if own_wire.is_some() || !other_cards.is_empty() {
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
                LOCAL_PEER_CARD_BUNDLE_MAX_BYTES,
                &own_did,
                &own_sk,
            ) {
                Ok(bundle) if !bundle.envelopes.is_empty() => {
                    let count = bundle.envelopes.len();
                    let bytes = encode_signed_card_bundle(&bundle).map_err(|e| {
                        FrontendError::from(format!("Failed to encode CardBundle: {e}"))
                    })?;
                    items.push(PeerTransferItem {
                        filename: "cards_bundle.json".to_string(),
                        kind: PEER_ITEM_KIND_CARD_BUNDLE.to_string(),
                        bytes,
                    });
                    summary.sent_own_card = own_wire.is_some();
                    summary.sent_cards_count = count;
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
        match reg.prepare_sync_package(
            Some(&peer_can),
            Some(LOCAL_PEER_WOT_MAX_BYTES),
            true,
            SyncScope::WithThirdParty,
        ) {
            Ok((pkg, _receipt)) if !pkg.lists.is_empty() => {
                let list_count = pkg.lists.len();
                let bytes = serde_json::to_vec(&pkg).map_err(|e| {
                    FrontendError::from(format!("Failed to serialize WoT package: {e}"))
                })?;
                items.push(PeerTransferItem {
                    filename: "wot_sync.json".to_string(),
                    kind: PEER_ITEM_KIND_WOT_SYNC.to_string(),
                    bytes,
                });
                summary.sent_wot_entries = list_count;
            }
            Ok(_) => {}
            Err(e) => {
                summary
                    .warnings
                    .push(format!("Could not prepare trust package: {e}"));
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
                if apply_card_envelope_to_stores(
                    &env,
                    None,
                    now_secs,
                    max_stored_cards,
                    &service,
                    own_pk_bytes,
                    &mut card_store,
                    &mut address_book,
                    &mut card_store_changed,
                    &mut address_book_changed,
                ) {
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
                    if apply_card_envelope_to_stores(
                        env,
                        Some(bundle.writer_did.as_str()),
                        now_secs,
                        max_stored_cards,
                        &service,
                        own_pk_bytes,
                        &mut card_store,
                        &mut address_book,
                        &mut card_store_changed,
                        &mut address_book_changed,
                    ) {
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
                match reg.import_sync_package(&pkg, Some(peer_can.as_str()), now_secs) {
                    Ok(stats) => {
                        if reg.own_list_dirty {
                            state
                                .ensure_wot_list_signed(&mut service, &mut reg)
                                .map_err(FrontendError::from)?;
                        }
                        wot_changed = true;
                        summary.wot_lists_imported += 1;
                        summary.wot_entries_updated +=
                            stats.imported + stats.updated + stats.merged;
                    }
                    Err(e) => {
                        summary
                            .warnings
                            .push(format!("Rejected trust package: {e}"));
                    }
                }
            }
            _ => {}
        }
    }

    if card_store_changed || address_book_changed || wot_changed {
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
    use crate::services::local_peer::{
        connect_and_exchange_with_builder, start_host_session_with_handler,
    };
    use crate::services::market_service::save_my_market_profile_impl;
    use human_money_core::app_service::AppService;
    use human_money_core::{MnemonicLanguage, ProfileCreationOrigin};
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};

    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn new(name: &str) -> Self {
            let p = std::env::temp_dir().join(format!(
                "humoco_peer_sync_test_{}_{}",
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
                    syncs: vec![],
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
        let alice_dir = TempDirGuard::new("stranger_alice");
        let bob_dir = TempDirGuard::new("stranger_bob");
        let carol_dir = TempDirGuard::new("stranger_carol");

        let (alice_state, alice_did) =
            setup_unlocked_state(alice_dir.path(), "Alice", ALICE_PHRASE, pw);
        let (bob_state, bob_did) = setup_unlocked_state(bob_dir.path(), "Bob", BOB_PHRASE, pw);
        let (carol_state, carol_did) =
            setup_unlocked_state(carol_dir.path(), "Carol", CAROL_PHRASE, pw);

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
        let handle = start_host_session_with_handler(
            host_did,
            host_sk,
            "Alice Host".into(),
            vec![],
            true,
            Some(host_handler),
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

        let reply_items: Vec<PeerTransferItem> =
            exch.received_items.into_iter().map(Into::into).collect();
        let bob_final = apply_incoming_sync_items_impl(
            &bob_state,
            &exch.peer_did,
            &reply_items,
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
        let alice_dir = TempDirGuard::new("friends_alice");
        let bob_dir = TempDirGuard::new("friends_bob");
        let carol_dir = TempDirGuard::new("friends_carol");

        let (alice_state, alice_did) =
            setup_unlocked_state(alice_dir.path(), "Alice", ALICE_PHRASE, pw);
        let (bob_state, bob_did) = setup_unlocked_state(bob_dir.path(), "Bob", BOB_PHRASE, pw);
        let (carol_state, carol_did) =
            setup_unlocked_state(carol_dir.path(), "Carol", CAROL_PHRASE, pw);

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
        let handle = start_host_session_with_handler(
            host_did,
            host_sk,
            "Alice Host".into(),
            vec![],
            true,
            Some(host_handler),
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

        let reply_items: Vec<PeerTransferItem> =
            exch.received_items.into_iter().map(Into::into).collect();
        let bob_final = apply_incoming_sync_items_impl(
            &bob_state,
            &exch.peer_did,
            &reply_items,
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
}
