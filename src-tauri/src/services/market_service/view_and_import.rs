use super::card_signing::rebuild_and_sign_own_card;
use super::storage::*;
use crate::models::{
    FrontendBoardItem, FrontendError, FrontendForwardCardExport, FrontendImportCardResult,
    FrontendMarketPerson, FrontendMarketSnapshot, FrontendResolvedCardRecipient, FrontendTrustTier,
    StoredOwnMarketProfile,
};
use crate::state::{
    load_store_or_default, AppState, ProfileBatchCommit, STORE_ADDRESS_BOOK, STORE_MARKET_CARDS,
};
use human_money_core::app_service::AppService;

fn auto_renew_own_card_if_needed(
    state: &AppState,
    service: &mut AppService,
    stored_opt: &mut Option<StoredOwnMarketProfile>,
    can_persist: bool,
    pw: Option<&str>,
    now: u64,
) -> bool {
    if !can_persist {
        return false;
    }
    let Some(ref mut stored) = stored_opt else {
        return false;
    };
    if !stored.published {
        return false;
    }
    let active_user_id = service
        .with_wallet(|w| w.get_user_id().to_string())
        .ok()
        .unwrap_or_default();
    let Some(ref last_card) = stored.last_card else {
        return false;
    };
    let active_ads_count = stored
        .ads
        .iter()
        .filter(|a| a.is_published_active(now))
        .count() as u8;
    let time_left = last_card.payload.valid_until.saturating_sub(now);
    let recipient_changed =
        !active_user_id.trim().is_empty() && last_card.payload.did != active_user_id.trim();
    if time_left < humoco_market::CARD_AUTO_RENEW_THRESHOLD_SECS
        || last_card.payload.ad_count != active_ads_count
        || recipient_changed
    {
        let has_items = service
            .with_wallet(|w| w.profile.to_public_profile())
            .ok()
            .is_none_or(|p| super::card_signing::has_disclosable_card_items(&p, stored, now));
        if !has_items {
            if super::card_signing::sign_unpublish_tombstone_card(service, stored, now).is_ok() {
                stored.published = false;
                return save_own_market_profile_state(state, service, stored, pw).is_ok();
            }
        } else if rebuild_and_sign_own_card(service, stored, now, pw).is_ok() {
            return save_own_market_profile_state(state, service, stored, pw).is_ok();
        }
    }
    false
}

fn load_address_book_for_market(
    state: &AppState,
    service: &mut AppService,
    pw: Option<&str>,
) -> Result<crate::models::FrontendAddressBook, FrontendError> {
    match state.cache_contacts() {
        Some(ab) => Ok(ab),
        None => load_store_or_default(service, STORE_ADDRESS_BOOK, pw).map_err(FrontendError::from),
    }
}

fn wallet_owner_display_name(prof: &human_money_core::models::profile::PublicProfile) -> String {
    crate::state::format_public_profile_name(prof).unwrap_or_else(|| "Ich".to_string())
}

fn append_own_ads_and_sort_board(
    board: &mut Vec<FrontendBoardItem>,
    stored_opt: Option<&StoredOwnMarketProfile>,
    canonical_own_did: &str,
    wallet_owner_name: &str,
    now: u64,
) {
    if let Some(stored) = stored_opt {
        if stored.published {
            for entry in &stored.ads {
                if entry.is_published_active(now) {
                    let days_left = entry.ad.expires_at.saturating_sub(now).div_ceil(86_400);
                    let own_ts = entry.ad.renewed_at.unwrap_or(entry.ad.published_at);
                    board.push(FrontendBoardItem {
                        owner_did: canonical_own_did.to_string(),
                        owner_name: wallet_owner_name.to_string(),
                        trust: FrontendTrustTier::Trusted,
                        wot_trust: None,
                        ad: entry.ad.clone(),
                        days_left,
                        is_own: true,
                        first_seen_at: own_ts,
                        is_new: false,
                    });
                }
            }
        }
    }

    // Sort by local first-seen time (preserving renewal bumps), tie-breaking by ad timestamp & id
    board.sort_by(|a, b| {
        let eff_a = a.first_seen_at.max(a.ad.renewed_at.unwrap_or(0));
        let eff_b = b.first_seen_at.max(b.ad.renewed_at.unwrap_or(0));
        let fallback_a = a.ad.renewed_at.unwrap_or(a.ad.published_at);
        let fallback_b = b.ad.renewed_at.unwrap_or(b.ad.published_at);
        eff_b
            .cmp(&eff_a)
            .then_with(|| fallback_b.cmp(&fallback_a))
            .then_with(|| a.ad.id.cmp(&b.ad.id))
    });
}

fn attach_sync_sources_to_persons(
    persons: &mut [FrontendMarketPerson],
    sync_sources_by_did: &std::collections::BTreeMap<String, String>,
) {
    for person in persons.iter_mut() {
        let can_did =
            crate::state::canonicalize_did(&person.did).unwrap_or_else(|_| person.did.clone());
        if let Some(read_url) = sync_sources_by_did
            .get(&person.did)
            .or_else(|| sync_sources_by_did.get(&can_did))
        {
            let sync_src = crate::models::FrontendEntrySource::Sync {
                read_url: read_url.clone(),
            };
            if !person.sources.contains(&sync_src) {
                person.sources.push(sync_src);
            }
        }
    }
}

pub fn get_market_view_impl(
    password: Option<String>,
    state: &AppState,
) -> Result<FrontendMarketSnapshot, FrontendError> {
    let now = human_money_core::services::utils::now_utc()
        .timestamp()
        .max(0) as u64;
    let (mut service, resolved_pw) = state
        .authorize_and_lock_secret(crate::state::RequiredAccess::Unlocked, password.as_deref())?;
    let pw = resolved_pw.as_deref().map(String::as_str);
    let can_persist = matches!(
        service.get_access_mode(),
        Ok(human_money_core::AccessMode::Full | human_money_core::AccessMode::DailyPay)
    ) && (service.is_session_active() || pw.is_some());

    // Auto-renew own card if published and (validity < 30 days OR active ads count changed)
    let mut stored_opt = load_own_market_profile_state(state, &mut service, pw).ok();
    let card_auto_mutated =
        auto_renew_own_card_if_needed(state, &mut service, &mut stored_opt, can_persist, pw, now);
    if card_auto_mutated {
        super::profile::wake_market_and_backup(state, true);
    }

    let ui_prefs = state
        .get_or_load_ui_preferences(&mut service, pw)
        .map_err(FrontendError::from)?;
    let reg = state.get_or_load_wot_register(&mut service, pw).ok();

    let mut store = state
        .load_card_store_or_cached(&mut service, pw)
        .map_err(FrontendError::from)?;
    if let Some(cleanup_now) = service.conservative_cleanup_now_secs() {
        let before_count = store.cards.len();
        store
            .cards
            .retain(|_, c| c.card.payload.valid_until > cleanup_now);
        if store.cards.len() != before_count && can_persist {
            if let Err(e) = state.save_card_store(&mut service, &store, pw) {
                log::warn!("Failed to persist pruned expired market cards: {}", e);
            }
        }
    }

    let cards_vec: Vec<humoco_market::StoredCard> = store.cards.values().cloned().collect();
    let sync_state = state
        .load_sync_state_or_cached(&mut service, pw)
        .map_err(FrontendError::from)?;
    let address_book = load_address_book_for_market(state, &mut service, pw)?;
    let known_contact_dids: std::collections::HashSet<String> = address_book
        .contacts
        .keys()
        .map(|k| crate::state::canonicalize_did(k).unwrap_or_else(|_| k.clone()))
        .collect();

    let muted_set = super::notices::build_muted_did_set(&ui_prefs);

    let (raw_persons, own_did, wallet_owner_name, trust_by_did) = service
        .with_wallet(|wallet| {
            let own_did = wallet.get_user_id().to_string();
            let can_own =
                crate::state::canonicalize_did(&own_did).unwrap_or_else(|_| own_did.clone());
            let prof = wallet.profile.to_public_profile();
            let owner_name = wallet_owner_display_name(&prof);
            let vouchers: Vec<&human_money_core::Voucher> = wallet
                .voucher_store
                .vouchers
                .values()
                .map(|vi| &vi.voucher)
                .collect();

            let classify = |did: &str| -> humoco_market::TrustTier {
                super::notices::classify_market_did(
                    wallet,
                    reg.as_ref(),
                    &muted_set,
                    &can_own,
                    did,
                    now,
                )
            };

            let persons =
                humoco_market::build_market_view(vouchers, &cards_vec, &own_did, &classify, now);

            let mut trust_by_did = std::collections::HashMap::new();
            for p in &persons {
                if p.trust == humoco_market::TrustTier::Hidden {
                    continue;
                }
                let can_did =
                    crate::state::canonicalize_did(&p.did).unwrap_or_else(|_| p.did.clone());
                trust_by_did.entry(can_did).or_insert_with(|| {
                    AppState::build_voucher_trust_dto(
                        wallet,
                        reg.as_ref(),
                        Some(&address_book),
                        Some(&store),
                        &p.did,
                        &[],
                        now,
                    )
                });
            }

            (persons, own_did, owner_name, trust_by_did)
        })
        .map_err(FrontendError::from)?;

    let canonical_own_did =
        crate::state::canonicalize_did(&own_did).unwrap_or_else(|_| own_did.clone());

    let mut board: Vec<FrontendBoardItem> = humoco_market::build_ad_board(&raw_persons)
        .into_iter()
        .filter(|bi| ui_prefs.market_show_unknown || bi.trust == humoco_market::TrustTier::Trusted)
        .map(|bi| {
            let mut item = FrontendBoardItem::from_board_item(bi, now);
            if let Some(&first_seen) = sync_state.ad_first_seen_at.get(&item.ad.id) {
                item.first_seen_at = first_seen;
            }
            item.is_new = sync_state.unseen_ad_ids.contains(&item.ad.id);
            let can_did = crate::state::canonicalize_did(&item.owner_did)
                .unwrap_or_else(|_| item.owner_did.clone());
            item.wot_trust = trust_by_did.get(&can_did).cloned();
            if let Some(contact_name) =
                crate::state::lookup_contact_name(Some(&address_book), &item.owner_did)
            {
                item.owner_name = contact_name;
            } else if item.owner_name.trim().starts_with("did:") {
                item.owner_name = String::new();
            }
            item
        })
        .collect();
    append_own_ads_and_sort_board(
        &mut board,
        stored_opt.as_ref(),
        &canonical_own_did,
        &wallet_owner_name,
        now,
    );

    let mut persons: Vec<FrontendMarketPerson> = raw_persons
        .into_iter()
        .filter(|p| {
            if p.trust == humoco_market::TrustTier::Hidden {
                return false;
            }
            if ui_prefs.market_show_unknown || p.trust == humoco_market::TrustTier::Trusted {
                return true;
            }
            let can_did = crate::state::canonicalize_did(&p.did).unwrap_or_else(|_| p.did.clone());
            known_contact_dids.contains(&can_did)
        })
        .map(|p| {
            let mut fp = FrontendMarketPerson::from(p);
            let can_did =
                crate::state::canonicalize_did(&fp.did).unwrap_or_else(|_| fp.did.clone());
            fp.wot_trust = trust_by_did.get(&can_did).cloned();
            if let Some(contact) = crate::state::find_contact_in_book(&address_book, &fp.did) {
                fp.is_in_address_book = true;
                let has_contact_name = contact
                    .profile
                    .first_name
                    .as_deref()
                    .is_some_and(|s| !s.trim().is_empty())
                    || contact
                        .profile
                        .last_name
                        .as_deref()
                        .is_some_and(|s| !s.trim().is_empty())
                    || contact
                        .profile
                        .organization
                        .as_deref()
                        .is_some_and(|s| !s.trim().is_empty())
                    || contact
                        .profile
                        .community
                        .as_deref()
                        .is_some_and(|s| !s.trim().is_empty());
                if has_contact_name {
                    fp.profile.first_name = contact.profile.first_name.clone();
                    fp.profile.last_name = contact.profile.last_name.clone();
                    if contact
                        .profile
                        .organization
                        .as_deref()
                        .is_some_and(|s| !s.trim().is_empty())
                    {
                        fp.profile.organization = contact.profile.organization.clone();
                    }
                    if contact
                        .profile
                        .community
                        .as_deref()
                        .is_some_and(|s| !s.trim().is_empty())
                    {
                        fp.profile.community = contact.profile.community.clone();
                    }
                }
                if fp
                    .profile
                    .picture_url
                    .as_deref()
                    .is_none_or(|s| s.trim().is_empty())
                {
                    fp.profile.picture_url = contact.profile.picture_url.clone();
                }
            }
            fp
        })
        .collect();
    attach_sync_sources_to_persons(&mut persons, &sync_state.sync_sources_by_did);

    let mut muted_people = Vec::new();
    let mut seen_muted = std::collections::HashSet::new();
    for raw_did in &ui_prefs.muted_market_dids {
        let can_did = crate::state::canonicalize_did(raw_did).unwrap_or_else(|_| raw_did.clone());
        if can_did.is_empty() || can_did == canonical_own_did || !seen_muted.insert(can_did.clone())
        {
            continue;
        }
        let display_name = crate::state::lookup_contact_name(Some(&address_book), &can_did)
            .or_else(|| {
                crate::state::find_card_in_store(&store, &can_did).and_then(|sc| {
                    let prof = humoco_market::extract_public_profile(&sc.card);
                    crate::state::format_public_profile_name(&prof)
                })
            })
            .unwrap_or_default();
        muted_people.push(crate::models::FrontendMutedMarketPerson {
            did: can_did,
            display_name,
        });
    }

    Ok(FrontendMarketSnapshot {
        board,
        people: persons,
        stored_card_count: store.cards.len(),
        muted_people,
        now,
    })
}

pub(crate) fn is_usable_contact_card(sc: &humoco_market::StoredCard, now: u64) -> bool {
    !sc.card.disclosures.is_empty() && sc.card.payload.valid_until > now
}

pub fn get_known_card_names_impl(
    password: Option<String>,
    state: &AppState,
) -> Result<Vec<crate::models::FrontendKnownCardSummary>, FrontendError> {
    let now = chrono::Utc::now().timestamp().max(0) as u64;
    let (mut service, resolved_pw) = state
        .authorize_and_lock_secret(crate::state::RequiredAccess::Unlocked, password.as_deref())?;
    let pw = resolved_pw.as_deref().map(String::as_str);
    let store = state
        .load_card_store_or_cached(&mut service, pw)
        .map_err(FrontendError::from)?;
    let mut summaries = Vec::with_capacity(store.cards.len());
    for sc in store.cards.values() {
        if !is_usable_contact_card(sc, now) {
            continue;
        }
        let prof = humoco_market::extract_public_profile(&sc.card);
        let display_name = crate::state::format_public_profile_name(&prof);
        let did = sc.card.payload.did.clone();
        let canonical_did =
            crate::state::canonicalize_did(&sc.card.payload.did).unwrap_or_else(|_| did.clone());
        let active_ads_count = humoco_market::sd_card::active_ads(&sc.card, now).len();
        summaries.push(crate::models::FrontendKnownCardSummary {
            did,
            canonical_did,
            display_name,
            picture_url: prof.picture_url.filter(|s| !s.trim().is_empty()),
            active_ads_count,
        });
    }
    Ok(summaries)
}

pub fn export_forward_card_impl(
    did: String,
    password: Option<String>,
    state: &AppState,
) -> Result<FrontendForwardCardExport, FrontendError> {
    let (mut service, resolved_pw) = state
        .authorize_and_lock_secret(crate::state::RequiredAccess::Unlocked, password.as_deref())?;
    let pw = resolved_pw.as_deref().map(String::as_str);

    let store =
        load_store_or_default(&mut service, STORE_MARKET_CARDS, pw).map_err(FrontendError::from)?;

    let validated_did = human_money_core::ValidatedUserId::parse(&did)
        .map_err(|e| FrontendError::from(format!("Invalid DID: {}", e)))?;
    let ui_prefs = state
        .get_or_load_ui_preferences(&mut service, pw)
        .map_err(FrontendError::from)?;
    let target_can = crate::state::canonicalize_did(validated_did.as_str())
        .unwrap_or_else(|_| validated_did.as_str().to_string());
    if ui_prefs
        .muted_market_dids
        .iter()
        .any(|d| crate::state::canonicalize_did(d).unwrap_or_else(|_| d.clone()) == target_can)
    {
        return Err(FrontendError::from(
            "Cannot forward a hidden person's card".to_string(),
        ));
    }

    let stored = crate::state::find_card_in_store(&store, validated_did.as_str())
        .ok_or_else(|| FrontendError::from("Card not found in store".to_string()))?;

    let env = humoco_market::forward_envelope(stored)
        .ok_or_else(|| FrontendError::from("Card reached its maximum hop count".to_string()))?;

    let (envelope_json, share_uri, qr_svg) =
        super::card_signing::build_envelope_share_uri_and_qr(&env)?;

    Ok(FrontendForwardCardExport {
        did: stored.card.payload.did.clone(),
        envelope_json,
        share_uri,
        qr_svg,
    })
}

pub(super) fn parse_card_envelope_payload(
    payload: &str,
) -> Result<humoco_market::CardEnvelope, FrontendError> {
    if payload.len() > 64 * 1024 {
        return Err(FrontendError::with_code(
            "error.market.payloadTooLarge",
            "Card envelope payload exceeds 64 KiB limit",
        ));
    }
    const CARD_URI_PREFIX: &str = "humoco://card?";
    fn clean_wrappers(s: &str) -> &str {
        s.trim_matches(|c: char| {
            c.is_whitespace()
                || matches!(
                    c,
                    '<' | '>' | '"' | '\'' | '(' | ')' | '[' | ']' | '“' | '”' | '„' | '’' | '‘'
                )
        })
    }
    let unwrapped = clean_wrappers(payload);
    // Unwrap accidental line breaks/whitespace inside pasted card share URIs
    let compact: String = unwrapped.split_whitespace().collect();
    let card_token = if compact
        .get(..CARD_URI_PREFIX.len())
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(CARD_URI_PREFIX))
    {
        Some(compact.as_str())
    } else {
        unwrapped
            .split_whitespace()
            .map(clean_wrappers)
            .find(|tok| {
                tok.get(..CARD_URI_PREFIX.len())
                    .is_some_and(|prefix| prefix.eq_ignore_ascii_case(CARD_URI_PREFIX))
            })
    };
    if let Some(uri_token) = card_token {
        let after_scheme = &uri_token[CARD_URI_PREFIX.len()..];
        let query_slice = after_scheme
            .split(['#', '"', '\'', '>', '<', '”', '’'])
            .next()
            .unwrap_or(after_scheme);
        let mut card_wire_opt: Option<String> = None;
        let mut hops: u8 = 1;
        for (k, v) in query_slice
            .split('&')
            .filter_map(|pair| pair.split_once('='))
        {
            // Never strip '~' — SD-JWT strings end with '~'.
            let cleaned_v = v.trim_end_matches([
                '.', ',', ';', ':', '!', '?', ')', ']', '”', '’', '"', '\'', '>',
            ]);
            if k.eq_ignore_ascii_case("c") && !cleaned_v.is_empty() {
                if !cleaned_v
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~'))
                {
                    return Err(FrontendError::with_code(
                        "error.market.invalidCard",
                        "Card share URI contains invalid characters in c parameter",
                    ));
                }
                card_wire_opt = Some(cleaned_v.to_string());
            } else if k.eq_ignore_ascii_case("h") && !cleaned_v.is_empty() {
                let parsed_h: u8 = cleaned_v.parse().map_err(|_| {
                    FrontendError::with_code(
                        "error.market.invalidCard",
                        "Card share URI contains invalid h parameter",
                    )
                })?;
                if parsed_h == 0 {
                    return Err(FrontendError::with_code(
                        "error.market.invalidCard",
                        "Card share URI h parameter must be >= 1",
                    ));
                }
                hops = parsed_h;
            }
        }
        let card_wire = card_wire_opt.ok_or_else(|| {
            FrontendError::with_code(
                "error.market.invalidCard",
                "Card share URI is missing c query parameter",
            )
        })?;
        return Ok(humoco_market::CardEnvelope { card_wire, hops });
    }

    let json_trimmed = unwrapped.trim();
    if !json_trimmed.starts_with('{') {
        return Err(FrontendError::with_code(
            "error.market.invalidCard",
            "Payload is not a valid CardEnvelope JSON",
        ));
    }

    serde_json::from_str(json_trimmed).map_err(|e| {
        log::warn!("Failed to parse CardEnvelope: {}", e);
        FrontendError::with_code(
            "error.market.invalidCard",
            format!("Failed to parse CardEnvelope: {}", e),
        )
    })
}

pub(super) fn format_card_display_name(
    profile: &human_money_core::models::profile::PublicProfile,
) -> Option<String> {
    crate::state::format_public_profile_name(profile)
}

pub fn resolve_card_recipient_impl(
    payload: String,
    state: &AppState,
) -> Result<FrontendResolvedCardRecipient, FrontendError> {
    state.authorize(crate::state::RequiredAccess::Unlocked, None)?;
    let env = parse_card_envelope_payload(&payload)?;
    let card = humoco_market::verify_sd_card(&env.card_wire).map_err(|e| {
        let mut fe = FrontendError::from(e);
        fe.message = format!("Invalid contact card: {}", fe.message);
        fe
    })?;
    let profile = humoco_market::extract_public_profile(&card);
    Ok(FrontendResolvedCardRecipient {
        recipient_id: card.payload.did.clone(),
        did: card.payload.did,
        display_name: format_card_display_name(&profile),
        picture_url: profile
            .picture_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
    })
}

pub fn import_contact_card_impl(
    payload: String,
    password: Option<String>,
    state: &AppState,
) -> Result<FrontendImportCardResult, FrontendError> {
    let (mut service, resolved_pw) = state
        .authorize_and_lock_secret(crate::state::RequiredAccess::DailyPay, password.as_deref())?;
    let pw = resolved_pw.as_deref().map(String::as_str);

    let env = parse_card_envelope_payload(&payload)?;
    let own_pk_bytes = service
        .with_wallet_and_identity(|_, id| *id.public_key.as_bytes())
        .ok();

    let ui_prefs = state
        .get_or_load_ui_preferences(&mut service, pw)
        .map_err(FrontendError::from)?;
    let max_stored_cards = ui_prefs.max_stored_cards.clamp(100, 10_000);
    let now = chrono::Utc::now().timestamp().max(0) as u64;

    let mut store =
        load_store_or_default(&mut service, STORE_MARKET_CARDS, pw).map_err(FrontendError::from)?;
    let before_ads = super::notices::collect_active_ads_by_did(&store, now);
    let mut address_book =
        load_store_or_default(&mut service, STORE_ADDRESS_BOOK, pw).map_err(FrontendError::from)?;

    let ingest = crate::state::ingest_card_envelope_in_memory(
        &env,
        None,
        now,
        max_stored_cards,
        &service,
        own_pk_bytes,
        &mut store,
        &mut address_book,
    )
    .map_err(FrontendError::from)?;

    if ingest.is_self_card {
        return Err(FrontendError::with_code(
            "error.market.ownCard",
            "Own business card cannot be imported as a contact.",
        ));
    }

    match ingest.accept_outcome {
        humoco_market::AcceptOutcome::Accepted { did, replaced } => {
            let mut imported_profile: Option<crate::models::FrontendUserProfile> = None;
            let mut imported_syncs: Vec<crate::models::FrontendSyncDescriptor> = Vec::new();

            if !ingest.is_tombstone {
                if let Some(stored) = store.cards.get(&did) {
                    let card_syncs =
                        crate::services::sync_endpoints::sanitize_untrusted_sync_descriptors(
                            &stored.card.payload.drops,
                            humoco_market::MAX_CARD_DROPS,
                        );
                    let card_profile = humoco_market::extract_public_profile(&stored.card);
                    let card_coords = humoco_market::extract_card_coordinates(&stored.card);
                    let mut fe_card_profile: crate::models::FrontendUserProfile =
                        card_profile.into();
                    fe_card_profile.coordinates = card_coords;
                    imported_profile = Some(fe_card_profile);
                    imported_syncs = card_syncs;
                }
            }

            let mut next_sync_state: Option<crate::state::StoredSyncState> = None;
            if ingest.card_store_changed {
                let mut sync_state =
                    load_store_or_default(&mut service, crate::state::STORE_MARKET_SYNC, pw)
                        .map_err(FrontendError::from)?;
                if ingest.is_tombstone {
                    if super::notices::prune_stale_ad_seen_state(&store, &mut sync_state, now) {
                        next_sync_state = Some(sync_state);
                    }
                } else {
                    let reg = state.get_or_load_wot_register(&mut service, pw).ok();
                    super::notices::record_newly_arrived_ads_with_service(
                        &service,
                        &before_ads,
                        &store,
                        &mut sync_state,
                        reg.as_ref(),
                        &ui_prefs,
                        now,
                    )?;
                    next_sync_state = Some(sync_state);
                }
            }

            let mut batch = ProfileBatchCommit::new();
            if ingest.card_store_changed {
                batch.card_store(store);
            }
            if ingest.address_book_changed {
                batch.contacts(address_book);
            }
            if let Some(sync_state) = next_sync_state {
                batch.sync_state(sync_state);
            }
            batch
                .commit(state, &mut service, pw)
                .map_err(FrontendError::from)?;

            Ok(FrontendImportCardResult {
                status: "accepted".to_string(),
                did: Some(did),
                replaced,
                imported_profile,
                imported_syncs,
            })
        }
        humoco_market::AcceptOutcome::IgnoredStale => Ok(FrontendImportCardResult {
            status: "ignored_stale".to_string(),
            did: None,
            replaced: false,
            imported_profile: None,
            imported_syncs: Vec::new(),
        }),
        humoco_market::AcceptOutcome::RejectedExpired => Ok(FrontendImportCardResult {
            status: "rejected_expired".to_string(),
            did: None,
            replaced: false,
            imported_profile: None,
            imported_syncs: Vec::new(),
        }),
        humoco_market::AcceptOutcome::RejectedHops => Ok(FrontendImportCardResult {
            status: "rejected_hops".to_string(),
            did: None,
            replaced: false,
            imported_profile: None,
            imported_syncs: Vec::new(),
        }),
        humoco_market::AcceptOutcome::RejectedOffender => Ok(FrontendImportCardResult {
            status: "rejected_offender".to_string(),
            did: None,
            replaced: false,
            imported_profile: None,
            imported_syncs: Vec::new(),
        }),
        humoco_market::AcceptOutcome::Invalid(msg) => Ok(FrontendImportCardResult {
            status: format!("invalid: {}", msg),
            did: None,
            replaced: false,
            imported_profile: None,
            imported_syncs: Vec::new(),
        }),
    }
}

#[cfg(test)]
pub fn delete_foreign_contact_card_impl(
    did: String,
    password: Option<String>,
    state: &AppState,
) -> Result<(), FrontendError> {
    let (mut service, resolved_pw) = state
        .authorize_and_lock_secret(crate::state::RequiredAccess::DailyPay, password.as_deref())?;
    let pw = resolved_pw.as_deref().map(String::as_str);

    let mut store = state
        .load_card_store_or_cached(&mut service, pw)
        .map_err(FrontendError::from)?;

    let validated_did = human_money_core::ValidatedUserId::parse(&did)
        .map_err(|e| FrontendError::from(format!("Invalid DID: {}", e)))?;

    let mut removed_tombstones: Vec<(String, u64)> = Vec::new();
    if let Some(sc) = store.cards.remove(validated_did.as_str()) {
        removed_tombstones.push((sc.card.payload.did.clone(), sc.card.payload.v));
    }
    if removed_tombstones.is_empty() && validated_did.as_str() == validated_did.canonical_did() {
        let target_pk = validated_did.public_key_bytes();
        store.cards.retain(|_, sc| {
            let matches_pk =
                human_money_core::crypto::get_pubkey_from_user_id(&sc.card.payload.did)
                    .ok()
                    .map(|k| k.to_bytes())
                    == Some(target_pk);
            if matches_pk {
                removed_tombstones.push((sc.card.payload.did.clone(), sc.card.payload.v));
            }
            !matches_pk
        });
    }

    if !removed_tombstones.is_empty() {
        for (card_key, version) in removed_tombstones {
            humoco_market::mark_card_deleted(&mut store, &card_key, version);
        }
        state
            .save_card_store(&mut service, &store, pw)
            .map_err(FrontendError::from)?;
    }

    Ok(())
}
