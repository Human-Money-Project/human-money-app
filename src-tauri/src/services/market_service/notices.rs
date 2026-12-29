use std::collections::{HashMap, HashSet};

use human_money_core::app_service::AppService;
use human_money_core::Wallet;
use humoco_market::{CardStore, TrustTier};
use humoco_wot::TrustRegister;

use crate::models::{FrontendError, StoredAppNotices};
use crate::settings::UiPreferences;
use crate::state::{
    load_store_or_default, AppState, StoredSyncState, STORE_APP_NOTICES, STORE_MARKET_SYNC,
};

pub(crate) fn build_muted_did_set(ui_prefs: &UiPreferences) -> HashSet<String> {
    ui_prefs
        .muted_market_dids
        .iter()
        .map(|d| crate::state::canonicalize_did(d).unwrap_or_else(|_| d.clone()))
        .filter(|d| !d.is_empty())
        .collect()
}

pub(crate) fn classify_market_did(
    wallet: &Wallet,
    reg: Option<&TrustRegister>,
    muted_set: &HashSet<String>,
    can_own: &str,
    did: &str,
    now: u64,
) -> TrustTier {
    use human_money_core::models::conflict::TrustStatus;
    if matches!(wallet.check_reputation(did), TrustStatus::KnownOffender(_)) {
        return TrustTier::Hidden;
    }

    let can_did = crate::state::canonicalize_did(did).unwrap_or_else(|_| did.to_string());
    if can_did != can_own && muted_set.contains(&can_did) {
        return TrustTier::Hidden;
    }

    if let Some(r) = reg {
        if r.own_contacts.get(&can_did).is_some_and(|c| c.level >= 1) {
            return TrustTier::Trusted;
        }
        if let Ok(eval) = r.evaluate_voucher(&can_did, &[], false, Some(now)) {
            if eval.score > 0.0 {
                return TrustTier::Trusted;
            }
        }
    }

    TrustTier::Unknown
}

pub(crate) fn is_market_did_visible(
    wallet: &Wallet,
    reg: Option<&TrustRegister>,
    ui_prefs: &UiPreferences,
    muted_set: &HashSet<String>,
    can_own: &str,
    did: &str,
    now: u64,
) -> bool {
    let tier = classify_market_did(wallet, reg, muted_set, can_own, did, now);
    tier != TrustTier::Hidden && (ui_prefs.market_show_unknown || tier == TrustTier::Trusted)
}

pub(crate) fn collect_active_ads_by_did(
    store: &CardStore,
    now_secs: u64,
) -> HashMap<String, HashSet<String>> {
    let mut by_did: HashMap<String, HashSet<String>> = HashMap::new();
    for sc in store.cards.values() {
        if sc.card.disclosures.is_empty() {
            continue;
        }
        let can_did = crate::state::canonicalize_did(&sc.card.payload.did)
            .unwrap_or_else(|_| sc.card.payload.did.clone());
        let entry = by_did.entry(can_did).or_default();
        for ad in humoco_market::sd_card::active_ads(&sc.card, now_secs) {
            entry.insert(ad.id);
        }
    }
    by_did
}

pub(crate) fn prune_stale_ad_seen_state_with_active(
    active_ids: &HashSet<String>,
    sync_state: &mut StoredSyncState,
) -> bool {
    let before_seen = sync_state.ad_first_seen_at.len();
    let before_unseen = sync_state.unseen_ad_ids.len();
    sync_state
        .ad_first_seen_at
        .retain(|id, _| active_ids.contains(id));
    sync_state
        .unseen_ad_ids
        .retain(|id| active_ids.contains(id));
    sync_state.ad_first_seen_at.len() != before_seen
        || sync_state.unseen_ad_ids.len() != before_unseen
}

pub(crate) fn prune_stale_ad_seen_state(
    store: &CardStore,
    sync_state: &mut StoredSyncState,
    now_secs: u64,
) -> bool {
    let active_ids: HashSet<String> = collect_active_ads_by_did(store, now_secs)
        .into_values()
        .flatten()
        .collect();
    prune_stale_ad_seen_state_with_active(&active_ids, sync_state)
}

pub(crate) fn record_newly_arrived_ads<F>(
    before_ads: &HashMap<String, HashSet<String>>,
    store: &CardStore,
    sync_state: &mut StoredSyncState,
    now_secs: u64,
    is_did_visible: F,
) -> usize
where
    F: Fn(&str) -> bool,
{
    let after_ads = collect_active_ads_by_did(store, now_secs);
    let all_active_ids: HashSet<String> = after_ads
        .values()
        .flat_map(|ids| ids.iter().cloned())
        .collect();
    prune_stale_ad_seen_state_with_active(&all_active_ids, sync_state);

    let mut visible_new_ads = 0;
    for (did, after_set) in &after_ads {
        let prev_set = before_ads.get(did);
        let visible = is_did_visible(did);
        for ad_id in after_set {
            if !prev_set.is_some_and(|s| s.contains(ad_id)) {
                sync_state
                    .ad_first_seen_at
                    .entry(ad_id.clone())
                    .or_insert(now_secs);
                if visible {
                    sync_state.unseen_ad_ids.insert(ad_id.clone());
                    visible_new_ads += 1;
                }
            }
        }
    }
    visible_new_ads
}

pub(crate) fn record_newly_arrived_ads_with_service(
    service: &AppService,
    before_ads: &HashMap<String, HashSet<String>>,
    store: &CardStore,
    sync_state: &mut StoredSyncState,
    reg: Option<&TrustRegister>,
    ui_prefs: &UiPreferences,
    now_secs: u64,
) -> Result<usize, FrontendError> {
    let muted_set = build_muted_did_set(ui_prefs);
    service
        .with_wallet(|wallet| {
            let own_did = wallet.get_user_id();
            let can_own =
                crate::state::canonicalize_did(own_did).unwrap_or_else(|_| own_did.to_string());
            record_newly_arrived_ads(before_ads, store, sync_state, now_secs, |did| {
                is_market_did_visible(wallet, reg, ui_prefs, &muted_set, &can_own, did, now_secs)
            })
        })
        .map_err(FrontendError::from)
}

pub async fn mark_market_ads_seen_impl(
    ad_ids: Vec<String>,
    password: Option<String>,
    state: &AppState,
) -> Result<(), FrontendError> {
    if ad_ids.is_empty() {
        return Ok(());
    }
    let _market_guard = state.market_op_lock.lock().await;
    let (mut service, resolved_pw) = state
        .authorize_and_lock_secret(crate::state::RequiredAccess::DailyPay, password.as_deref())?;
    let pw = resolved_pw.as_deref().map(String::as_str);

    let mut sync_state =
        load_store_or_default(&mut service, STORE_MARKET_SYNC, pw).map_err(FrontendError::from)?;
    let mut changed = false;
    for ad_id in &ad_ids {
        if sync_state.unseen_ad_ids.remove(ad_id) {
            changed = true;
        }
    }
    if let Ok(card_store) = state.load_card_store_or_cached(&mut service, pw) {
        let now_secs = chrono::Utc::now().timestamp().max(0) as u64;
        if prune_stale_ad_seen_state(&card_store, &mut sync_state, now_secs) {
            changed = true;
        }
    }
    if changed {
        state
            .save_sync_state(&mut service, &sync_state, pw)
            .map_err(FrontendError::from)?;
    }
    Ok(())
}

pub fn get_app_notices_impl(
    password: Option<String>,
    state: &AppState,
) -> Result<StoredAppNotices, FrontendError> {
    let (mut service, resolved_pw) = state
        .authorize_and_lock_secret(crate::state::RequiredAccess::Unlocked, password.as_deref())?;
    Ok(state.load_app_notices(&mut service, resolved_pw.as_deref().map(String::as_str)))
}

pub fn mark_app_notices_read_impl(
    notice_id: Option<String>,
    password: Option<String>,
    state: &AppState,
) -> Result<StoredAppNotices, FrontendError> {
    let (mut service, resolved_pw) = state
        .authorize_and_lock_secret(crate::state::RequiredAccess::DailyPay, password.as_deref())?;
    let pw = resolved_pw.as_deref().map(String::as_str);
    let mut store =
        load_store_or_default(&mut service, STORE_APP_NOTICES, pw).map_err(FrontendError::from)?;
    let mut changed = false;
    for notice in &mut store.notices {
        let matches = notice_id
            .as_deref()
            .map(|id| notice.id == id)
            .unwrap_or(true);
        if matches && !notice.read {
            notice.read = true;
            changed = true;
        }
    }
    if changed {
        state.save_app_notices(&mut service, &store, pw)?;
    }
    Ok(store)
}

pub fn clear_app_notices_impl(
    password: Option<String>,
    state: &AppState,
) -> Result<StoredAppNotices, FrontendError> {
    let (mut service, resolved_pw) = state
        .authorize_and_lock_secret(crate::state::RequiredAccess::DailyPay, password.as_deref())?;
    let pw = resolved_pw.as_deref().map(String::as_str);
    let mut store =
        load_store_or_default(&mut service, STORE_APP_NOTICES, pw).map_err(FrontendError::from)?;
    if !store.notices.is_empty() {
        store.notices.clear();
        state.save_app_notices(&mut service, &store, pw)?;
    }
    Ok(store)
}
