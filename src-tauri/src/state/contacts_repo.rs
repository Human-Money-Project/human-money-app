// src-tauri/src/state/contacts_repo.rs
use super::{
    app_state_err, canonicalize_did, load_store_opt, load_store_or_default, save_store, AppState,
    ProfileBatchCommit, StoredSyncAdmin, STORE_ADDRESS_BOOK, STORE_SYNC_ADMIN,
};
use crate::models::{FrontendAddressBook, FrontendContact, SyncRevocationFields};
use crate::services::sync_endpoints::{
    drop_pub_matches, endpoints_overlap, is_endpoint_revoked, normalize_sync_url,
    sanitize_untrusted_frontend_sync_descriptors, sanitize_untrusted_sync_descriptors,
    validate_contact_sync_descriptors,
};
use crate::settings::SecurityPolicy;
use chrono::Utc;
use human_money_core::app_service::{AppFacadeError, AppService};
use log::error;

impl AppState {
    // 3. Contacts Helpers
    pub fn load_contacts(
        &self,
        service: &mut AppService,
        password: Option<&str>,
    ) -> Result<Vec<FrontendContact>, AppFacadeError> {
        let address_book =
            if let Some(cached) = self.read_cache_slot_for_service(service, |c| &c.contacts) {
                cached
            } else {
                log::debug!("Fetching all contacts from address book from disk...");
                let loaded: FrontendAddressBook =
                    load_store_or_default(service, STORE_ADDRESS_BOOK, password).map_err(|e| {
                        error!("Failed to load address book: {:?}", e);
                        e
                    })?;
                self.set_cached_contacts_for_service(service, Some(loaded.clone()));
                loaded
            };

        let wot_opt = self.cache_wot();
        let card_store_opt = self.load_card_store_or_cached(service, password).ok();
        let mut contacts: Vec<FrontendContact> = address_book.contacts.into_values().collect();
        attach_group_names(&mut contacts, &address_book.contact_groups);
        for c in contacts.iter_mut() {
            enrich_contact_with_wot(c, wot_opt.as_ref());
            enrich_contact_with_card(c, card_store_opt.as_ref());
            c.syncs.truncate(humoco_market::MAX_CARD_DROPS);
        }
        contacts.sort_by(|a, b| {
            let name_a = a.profile.first_name.as_deref().unwrap_or("");
            let name_b = b.profile.first_name.as_deref().unwrap_or("");
            name_a.to_lowercase().cmp(&name_b.to_lowercase())
        });
        Ok(contacts)
    }

    pub fn save_contact(
        &self,
        service: &mut AppService,
        contact: FrontendContact,
        password: Option<&str>,
    ) -> Result<(), AppFacadeError> {
        self.save_contact_with_options(service, contact, password, false)
    }

    pub fn save_contact_with_options(
        &self,
        service: &mut AppService,
        contact: FrontendContact,
        password: Option<&str>,
        preserve_manual_card: bool,
    ) -> Result<(), AppFacadeError> {
        self.save_contact_with_companions(
            service,
            contact,
            password,
            preserve_manual_card,
            |_service, _reg, _batch| Ok(()),
        )
    }

    pub(crate) fn save_contact_with_companions(
        &self,
        service: &mut AppService,
        mut contact: FrontendContact,
        password: Option<&str>,
        preserve_manual_card: bool,
        before_commit: impl FnOnce(
            &mut AppService,
            &mut Option<humoco_wot::TrustRegister>,
            &mut ProfileBatchCommit,
        ) -> Result<(), AppFacadeError>,
    ) -> Result<(), AppFacadeError> {
        let validated_did = human_money_core::ValidatedUserId::parse(&contact.did)
            .map_err(|e| AppFacadeError::ValidationFailed(format!("Invalid contact DID: {}", e)))?;
        contact.did = validated_did.into_string();
        validate_contact_sync_descriptors(&contact.syncs)
            .map_err(|e| AppFacadeError::ValidationFailed(e.message))?;
        let mut address_book: FrontendAddressBook =
            load_store_or_default(service, STORE_ADDRESS_BOOK, password)?;

        let can_did = canonicalize_did(&contact.did)
            .map_err(|e| AppFacadeError::ValidationFailed(format!("Invalid contact DID: {}", e)))?;

        let own_uid: Option<String> = service
            .with_wallet(|w| w.get_user_id().trim().to_string())
            .ok();

        if own_uid
            .as_ref()
            .is_some_and(|uid| contact.did == *uid || can_did == *uid)
        {
            return Err(AppFacadeError::ValidationFailed(
                "Cannot add your own active profile as a contact".to_string(),
            ));
        }

        let keys_to_remove: Vec<String> = address_book
            .contacts
            .keys()
            .filter(|k| *k != &contact.did && k.trim() == contact.did)
            .cloned()
            .collect();

        let is_existing =
            address_book.contacts.contains_key(&contact.did) || !keys_to_remove.is_empty();

        let mut old_contact_syncs: Vec<crate::models::FrontendSyncDescriptor> = address_book
            .contacts
            .get(&contact.did)
            .map(|c| c.syncs.clone())
            .unwrap_or_default();

        let mut existing_profile: Option<crate::models::FrontendUserProfile> = address_book
            .contacts
            .get(&contact.did)
            .map(|c| c.profile.clone());

        // `group_name` is strictly read-only derived from `address_book.contact_groups`.
        contact.group_name = None;

        if let Some(old) = address_book.contacts.get(&contact.did) {
            if contact.added_at.is_empty() {
                contact.added_at = old.added_at.clone();
            }
            if !contact.has_peer_list && old.has_peer_list {
                contact.has_peer_list = true;
                contact.peer_list_updated_at =
                    contact.peer_list_updated_at.or(old.peer_list_updated_at);
                contact.is_mutual_contact = contact.is_mutual_contact || old.is_mutual_contact;
            }
            // Local grouping fields are never wiped by contact edits or re-imports.
            contact.group_id = old.group_id.clone();
            contact.account_label = match contact.account_label.take() {
                Some(raw) => normalize_optional_local_label(&raw),
                None => old.account_label.clone(),
            };
        } else {
            contact.group_id = None;
            contact.account_label = contact
                .account_label
                .as_deref()
                .and_then(normalize_optional_local_label);
        }

        for k in keys_to_remove {
            if let Some(old) = address_book.contacts.remove(&k) {
                if old_contact_syncs.is_empty() {
                    old_contact_syncs = old.syncs;
                }
                if contact.added_at.is_empty() {
                    contact.added_at = old.added_at;
                }
                if !contact.has_peer_list && old.has_peer_list {
                    contact.has_peer_list = true;
                    contact.peer_list_updated_at =
                        contact.peer_list_updated_at.or(old.peer_list_updated_at);
                    contact.is_mutual_contact = contact.is_mutual_contact || old.is_mutual_contact;
                }
                if contact.group_id.is_none() {
                    contact.group_id = old.group_id;
                }
                if contact.account_label.is_none() {
                    contact.account_label = old.account_label;
                }
                if existing_profile.is_none() {
                    existing_profile = Some(old.profile);
                }
            }
        }

        if let Some(ref old_prof) = existing_profile {
            if contact.profile.protocol_version.is_none() {
                contact.profile.protocol_version = old_prof.protocol_version.clone();
            }
            if contact.profile.id.is_none() {
                contact.profile.id = old_prof.id.clone();
            }
            if contact.profile.community.is_none() {
                contact.profile.community = old_prof.community.clone();
            }
            if contact.profile.address.is_none() {
                contact.profile.address = old_prof.address.clone();
            }
            if contact.profile.gender.is_none() {
                contact.profile.gender = old_prof.gender.clone();
            }
            if contact.profile.email.is_none() {
                contact.profile.email = old_prof.email.clone();
            }
            if contact.profile.phone.is_none() {
                contact.profile.phone = old_prof.phone.clone();
            }
            if contact.profile.coordinates.is_none() {
                contact.profile.coordinates = old_prof.coordinates.clone();
            }
            if contact.profile.geo.is_empty() && !old_prof.geo.is_empty() {
                contact.profile.geo = old_prof.geo.clone();
            }
            if contact.profile.url.is_none() {
                contact.profile.url = old_prof.url.clone();
            }
            if contact.profile.service_offer.is_none() {
                contact.profile.service_offer = old_prof.service_offer.clone();
            }
            if contact.profile.needs.is_none() {
                contact.profile.needs = old_prof.needs.clone();
            }
            if contact.profile.picture_url.is_none() {
                contact.profile.picture_url = old_prof.picture_url.clone();
            }
        }

        // Authoritative sync endpoints:
        // For existing contacts, contact.syncs passed from caller/UI is authoritative.
        // We do NOT revive old sync endpoints.
        // For new contacts, if contact.syncs is empty, populate from CardStore if a card exists.
        if is_existing {
            contact.syncs = merge_contact_syncs(&[], &contact.syncs);
            contact.syncs.truncate(humoco_market::MAX_CARD_DROPS);
        } else {
            let card_syncs: Vec<crate::models::FrontendSyncDescriptor> =
                match self.load_card_store_or_cached(service, password) {
                    Ok(store) => {
                        enrich_contact_with_card(&mut contact, Some(&store));
                        find_card_in_store(&store, &contact.did)
                            .map(|sc| {
                                sanitize_untrusted_sync_descriptors(
                                    &sc.card.payload.drops,
                                    humoco_market::MAX_CARD_DROPS,
                                )
                            })
                            .unwrap_or_default()
                    }
                    Err(e) => {
                        log::warn!("Failed to load CardStore during save_contact: {}", e);
                        Vec::new()
                    }
                };

            let mut all_syncs = Vec::new();
            all_syncs.extend(contact.syncs);
            all_syncs.extend(card_syncs);
            contact.syncs = merge_contact_syncs(&[], &all_syncs);
            contact.syncs.truncate(humoco_market::MAX_CARD_DROPS);
        }

        // Synchronize TrustRegister if wallet is unlocked
        let mut updated_wot_reg: Option<humoco_wot::TrustRegister> = None;
        let mut updated_sync_state: Option<super::StoredSyncState> = None;
        if service.with_wallet(|_| ()).is_ok() {
            let mut reg = self.get_or_load_wot_register(service, password)?;
            let mut sync_state: super::StoredSyncState =
                load_store_or_default(service, super::STORE_MARKET_SYNC, password)?;
            let mut sync_state_dirty = false;
            let now_secs = Utc::now().timestamp().max(0) as u64;
            let prev_entry = reg.own_contacts.get(&can_did).cloned();
            let prev_level = prev_entry.as_ref().map(|e| e.level).unwrap_or(0);
            let prev_ts = prev_entry.as_ref().map(|e| e.updated_at).unwrap_or(0).max(
                sync_state
                    .wot_self_tombstones
                    .get(&can_did)
                    .copied()
                    .unwrap_or(0),
            );
            let lamport_ts = now_secs.max(prev_ts.saturating_add(1));
            if !is_existing && contact.trust_level.is_none() {
                if let Some(ref existing_entry) = prev_entry {
                    contact.trust_level = Some(existing_entry.level);
                    contact.desired_hops = Some(existing_entry.desired_hops);
                }
            }
            let new_eff_level = contact.trust_level.unwrap_or(0);
            let mut wot_modified = false;

            if let Some(level) = contact.trust_level {
                if level > 3 {
                    return Err(AppFacadeError::ValidationFailed(format!(
                        "Invalid trust level: {}",
                        level
                    )));
                }
                let hops = if level == 0 {
                    0
                } else {
                    reg.policy.own_list_max_hops
                };
                reg.set_contact_trust(&can_did, level, hops, lamport_ts)
                    .map_err(|e| AppFacadeError::ValidationFailed(e.to_string()))?;
                if sync_state.clear_wot_self_tombstone(&can_did) {
                    sync_state_dirty = true;
                }
                if level == 0 {
                    self.prune_local_data_on_trust_withdrawal(
                        service,
                        &mut reg,
                        Some(&can_did),
                        password,
                        preserve_manual_card,
                    );
                } else {
                    reg.prune_unreachable_lists();
                }
                wot_modified = true;
                contact.trust_level = Some(level);
                contact.desired_hops = Some(hops);
            } else {
                let removed = reg
                    .remove_contact_trust(&can_did)
                    .map_err(|e| AppFacadeError::ValidationFailed(e.to_string()))?;
                if removed {
                    sync_state.record_wot_self_tombstone(can_did.clone(), lamport_ts);
                    sync_state_dirty = true;
                    self.prune_local_data_on_trust_withdrawal(
                        service,
                        &mut reg,
                        Some(&can_did),
                        password,
                        preserve_manual_card,
                    );
                    wot_modified = true;
                }
            }

            if new_eff_level < prev_level {
                crate::services::market_service::bump_own_card_version_for_eviction(
                    self, service, password,
                );
            }
            if wot_modified {
                updated_wot_reg = Some(reg);
            }
            if sync_state_dirty {
                updated_sync_state = Some(sync_state);
            }
        }

        let mut batch = ProfileBatchCommit::new();
        before_commit(service, &mut updated_wot_reg, &mut batch)?;
        if let Some(ref mut reg) = updated_wot_reg {
            if reg.own_list_dirty || contact.trust_level.is_some() {
                self.ensure_wot_list_signed(service, reg)?;
            }
        }

        let removed_endpoints: Vec<crate::models::FrontendSyncDescriptor> = old_contact_syncs
            .into_iter()
            .filter(|old_ep| {
                !contact.syncs.iter().any(|new_ep| {
                    endpoints_overlap(
                        &old_ep.read_url,
                        &old_ep.write_url,
                        &new_ep.read_url,
                        &new_ep.write_url,
                    )
                })
            })
            .collect();

        address_book.contacts.insert(contact.did.clone(), contact);
        prune_singleton_contact_groups(&mut address_book);

        batch.contacts(address_book.clone());
        if let Some(reg) = updated_wot_reg {
            batch.wot(reg);
        }
        if let Some(sync_state) = updated_sync_state {
            batch.sync_state(sync_state);
        }
        batch.commit(self, service, password)?;

        self.prune_orphaned_market_selected_syncs(
            service,
            &address_book,
            &removed_endpoints,
            password,
        );
        Ok(())
    }

    pub fn delete_contact(
        &self,
        service: &mut AppService,
        did: &str,
        password: Option<&str>,
    ) -> Result<(), AppFacadeError> {
        self.delete_contact_with_options(service, did, password, false)
    }

    pub fn delete_contact_with_options(
        &self,
        service: &mut AppService,
        did: &str,
        password: Option<&str>,
        preserve_manual_card: bool,
    ) -> Result<(), AppFacadeError> {
        let did = did.trim();
        let mut address_book: FrontendAddressBook =
            load_store_or_default(service, STORE_ADDRESS_BOOK, password)?;

        let can_target = canonicalize_did(did).ok();
        let own_can_did = service
            .with_wallet(|w| canonicalize_did(w.get_user_id()).ok())
            .ok()
            .flatten();
        let is_own = can_target.is_some() && own_can_did == can_target;

        let keys_to_remove: Vec<String> = address_book
            .contacts
            .keys()
            .filter(|k| k.trim() == did)
            .cloned()
            .collect();

        let mut removed_endpoints = Vec::new();
        let mut changed = false;
        for k in keys_to_remove {
            if let Some(removed_contact) = address_book.contacts.remove(&k) {
                removed_endpoints.extend(removed_contact.syncs);
                changed = true;
            }
        }

        if !is_own && service.with_wallet(|_| ()).is_ok() {
            let mut reg = self.get_or_load_wot_register(service, password)?;
            let target_key = can_target.as_deref().unwrap_or(did);
            let prev_entry = reg.own_contacts.get(target_key).cloned();
            let prev_level = prev_entry.as_ref().map(|e| e.level).unwrap_or(0);
            let removed = reg
                .remove_contact_trust(target_key)
                .map_err(|e| AppFacadeError::ValidationFailed(e.to_string()))?;
            if removed {
                let mut sync_state: super::StoredSyncState =
                    load_store_or_default(service, super::STORE_MARKET_SYNC, password)?;
                let now_secs = Utc::now().timestamp().max(0) as u64;
                let prev_ts = prev_entry.as_ref().map(|e| e.updated_at).unwrap_or(0).max(
                    sync_state
                        .wot_self_tombstones
                        .get(target_key)
                        .copied()
                        .unwrap_or(0),
                );
                let lamport_ts = now_secs.max(prev_ts.saturating_add(1));
                sync_state.record_wot_self_tombstone(target_key.to_string(), lamport_ts);
                self.prune_local_data_on_trust_withdrawal(
                    service,
                    &mut reg,
                    Some(target_key),
                    password,
                    preserve_manual_card,
                );
                if reg.own_list_dirty {
                    self.ensure_wot_list_signed(service, &mut reg)?;
                }
                let mut batch = ProfileBatchCommit::new();
                batch.wot(reg).sync_state(sync_state);
                batch.commit(self, service, password)?;
                if prev_level >= 1 {
                    crate::services::market_service::bump_own_card_version_for_eviction(
                        self, service, password,
                    );
                }
            }
        }

        if changed {
            prune_singleton_contact_groups(&mut address_book);
            save_store(service, STORE_ADDRESS_BOOK, &address_book, password)
                .map_err(|e| app_state_err(format!("Failed to save address book: {}", e)))?;

            self.set_cached_contacts_for_service(service, Some(address_book.clone()));
            self.prune_orphaned_market_selected_syncs(
                service,
                &address_book,
                &removed_endpoints,
                password,
            );
        }

        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn link_contacts_to_group(
        &self,
        service: &mut AppService,
        source_did: &str,
        target_did: &str,
        group_name: Option<&str>,
        source_label: Option<&str>,
        target_label: Option<&str>,
        copy_trust_from_target: bool,
        password: Option<&str>,
    ) -> Result<String, AppFacadeError> {
        let src_did = human_money_core::ValidatedUserId::parse(source_did.trim())
            .map_err(|e| AppFacadeError::ValidationFailed(format!("Invalid source DID: {}", e)))?
            .into_string();
        let tgt_did = human_money_core::ValidatedUserId::parse(target_did.trim())
            .map_err(|e| AppFacadeError::ValidationFailed(format!("Invalid target DID: {}", e)))?
            .into_string();
        if src_did == tgt_did {
            return Err(AppFacadeError::ValidationFailed(
                "Cannot group a contact with itself".to_string(),
            ));
        }

        let mut address_book: FrontendAddressBook =
            load_store_or_default(service, STORE_ADDRESS_BOOK, password)?;

        let src_contact = address_book
            .contacts
            .get(&src_did)
            .cloned()
            .ok_or_else(|| AppFacadeError::ValidationFailed("Source contact not found".into()))?;
        let tgt_contact = address_book
            .contacts
            .get(&tgt_did)
            .cloned()
            .ok_or_else(|| AppFacadeError::ValidationFailed("Target contact not found".into()))?;

        let src_group = src_contact
            .group_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let tgt_group = tgt_contact
            .group_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        let is_merging_two_groups = src_group.is_some()
            && tgt_group.is_some()
            && src_group.as_deref() != tgt_group.as_deref();

        let target_group_id = match (tgt_group.clone(), src_group.clone()) {
            (Some(tg), _) => tg,
            (None, Some(sg)) => sg,
            (None, None) => uuid::Uuid::new_v4().to_string(),
        };

        // When merging two distinct groups, move every member of source's group atomically.
        if is_merging_two_groups {
            if let Some(ref old_src_gid) = src_group {
                for c in address_book.contacts.values_mut() {
                    if c.group_id.as_deref() == Some(old_src_gid.as_str()) {
                        c.group_id = Some(target_group_id.clone());
                    }
                }
                address_book.contact_groups.remove(old_src_gid);
            }
        }

        if let Some(src_entry) = address_book.contacts.get_mut(&src_did) {
            src_entry.group_id = Some(target_group_id.clone());
            if let Some(label) = source_label {
                src_entry.account_label = normalize_optional_local_label(label);
            }
        }
        if let Some(tgt_entry) = address_book.contacts.get_mut(&tgt_did) {
            tgt_entry.group_id = Some(target_group_id.clone());
            if let Some(label) = target_label {
                tgt_entry.account_label = normalize_optional_local_label(label);
            }
        }

        if let Some(raw_name) = group_name {
            match normalize_optional_local_label(raw_name) {
                Some(clean) => {
                    address_book
                        .contact_groups
                        .insert(target_group_id.clone(), clean);
                }
                None => {
                    address_book.contact_groups.remove(&target_group_id);
                }
            }
        } else if !address_book.contact_groups.contains_key(&target_group_id) {
            if let Some(default_name) = format_contact_display_name(&tgt_contact) {
                address_book
                    .contact_groups
                    .insert(target_group_id.clone(), default_name);
            }
        }

        prune_singleton_contact_groups(&mut address_book);
        save_store(service, STORE_ADDRESS_BOOK, &address_book, password)
            .map_err(|e| app_state_err(format!("Failed to save address book: {}", e)))?;
        self.set_cached_contacts_for_service(service, Some(address_book.clone()));

        // Copy trust only in the unambiguous single-unrated-contact case; never overwrite ratings
        // or copy trust when an already-grouped member is moved/merged into another group.
        if copy_trust_from_target && !is_merging_two_groups && src_group.is_none() {
            let wot_opt = self.get_or_load_wot_register(service, password).ok();
            let mut tgt_enriched = tgt_contact.clone();
            enrich_contact_with_wot(&mut tgt_enriched, wot_opt.as_ref());
            let mut src_enriched = address_book
                .contacts
                .get(&src_did)
                .cloned()
                .unwrap_or(src_contact);
            enrich_contact_with_wot(&mut src_enriched, wot_opt.as_ref());
            let target_level = tgt_enriched.trust_level.unwrap_or(0);
            let source_level = src_enriched.trust_level.unwrap_or(0);
            if source_level == 0 && (1..=3).contains(&target_level) {
                src_enriched.trust_level = Some(target_level);
                src_enriched.desired_hops = tgt_enriched.desired_hops;
                self.save_contact_with_options(service, src_enriched, password, false)?;
            }
        }

        Ok(target_group_id)
    }

    pub fn unlink_contact_from_group(
        &self,
        service: &mut AppService,
        did: &str,
        password: Option<&str>,
    ) -> Result<(), AppFacadeError> {
        let target_did = human_money_core::ValidatedUserId::parse(did.trim())
            .map_err(|e| AppFacadeError::ValidationFailed(format!("Invalid contact DID: {}", e)))?
            .into_string();
        let mut address_book: FrontendAddressBook =
            load_store_or_default(service, STORE_ADDRESS_BOOK, password)?;
        let Some(contact) = address_book.contacts.get_mut(&target_did) else {
            return Err(AppFacadeError::ValidationFailed("Contact not found".into()));
        };
        if contact.group_id.take().is_some() {
            // Keep `account_label` so users do not lose their manual note if unlinked accidentally.
            prune_singleton_contact_groups(&mut address_book);
            save_store(service, STORE_ADDRESS_BOOK, &address_book, password)
                .map_err(|e| app_state_err(format!("Failed to save address book: {}", e)))?;
            self.set_cached_contacts_for_service(service, Some(address_book));
        }
        Ok(())
    }

    pub fn rename_contact_group(
        &self,
        service: &mut AppService,
        group_id: &str,
        group_name: &str,
        password: Option<&str>,
    ) -> Result<(), AppFacadeError> {
        let gid = group_id.trim();
        if gid.is_empty() {
            return Err(AppFacadeError::ValidationFailed(
                "Group ID must not be empty".into(),
            ));
        }
        let mut address_book: FrontendAddressBook =
            load_store_or_default(service, STORE_ADDRESS_BOOK, password)?;
        let member_count = address_book
            .contacts
            .values()
            .filter(|c| c.group_id.as_deref() == Some(gid))
            .count();
        if member_count < 2 {
            return Err(AppFacadeError::ValidationFailed(
                "Contact group does not exist".into(),
            ));
        }
        match normalize_optional_local_label(group_name) {
            Some(clean) => {
                address_book.contact_groups.insert(gid.to_string(), clean);
            }
            None => {
                address_book.contact_groups.remove(gid);
            }
        }
        save_store(service, STORE_ADDRESS_BOOK, &address_book, password)
            .map_err(|e| app_state_err(format!("Failed to save address book: {}", e)))?;
        self.set_cached_contacts_for_service(service, Some(address_book));
        Ok(())
    }

    pub fn try_import_piggybacked_contact_card(
        &self,
        service: &mut AppService,
        contact_card_json: Option<&str>,
        bundle_sender_id: Option<&str>,
        password: Option<&str>,
    ) {
        let json = match contact_card_json {
            Some(j) if !j.trim().is_empty() => j.trim(),
            _ => return,
        };

        let env: humoco_market::CardEnvelope = match serde_json::from_str(json) {
            Ok(e) => e,
            Err(e) => {
                log::warn!("Malformed piggybacked CardEnvelope: {}", e);
                return;
            }
        };

        let own_pk_bytes = service
            .with_wallet_and_identity(|_, id| *id.public_key.as_bytes())
            .ok();

        let ui_prefs = match self.get_or_load_ui_preferences(service, password) {
            Ok(p) => p,
            Err(e) => {
                log::warn!(
                    "Failed to load ui_preferences for piggybacked contact card: {}",
                    e
                );
                return;
            }
        };
        let max_stored_cards = ui_prefs.max_stored_cards.clamp(100, 10_000);
        let now = Utc::now().timestamp().max(0) as u64;

        let mut store: humoco_market::CardStore =
            match self.load_card_store_or_cached(service, password) {
                Ok(s) => s,
                Err(e) => {
                    log::warn!(
                        "Failed to load CardStore for piggybacked contact card: {}",
                        e
                    );
                    return;
                }
            };
        let mut address_book: FrontendAddressBook =
            load_store_or_default(service, STORE_ADDRESS_BOOK, password).unwrap_or_default();

        match ingest_card_envelope_in_memory(
            &env,
            bundle_sender_id,
            now,
            max_stored_cards,
            service,
            own_pk_bytes,
            &mut store,
            &mut address_book,
        ) {
            Ok(res) => match res.accept_outcome {
                humoco_market::AcceptOutcome::Accepted { replaced, .. } => {
                    log::info!("Accepted piggybacked contact card (replaced={})", replaced);
                    if res.card_store_changed {
                        if let Err(e) = self.save_card_store(service, &store, password) {
                            log::warn!(
                                "Failed to save CardStore after accepting piggybacked card: {}",
                                e
                            );
                        }
                    }
                    if res.address_book_changed
                        && save_store(service, STORE_ADDRESS_BOOK, &address_book, password).is_ok()
                    {
                        self.set_cached_contacts_for_service(service, Some(address_book));
                    }
                }
                other => {
                    log::debug!("Piggybacked contact card outcome: {:?}", other);
                }
            },
            Err(e) => {
                log::warn!(
                    "Error verifying reputation for piggybacked contact card: {}",
                    e
                );
            }
        }
    }

    pub fn update_contact_from_card(
        &self,
        service: &mut AppService,
        card_did: &str,
        card_syncs: &[crate::models::FrontendSyncDescriptor],
        card_profile: Option<&human_money_core::models::profile::PublicProfile>,
        password: Option<&str>,
    ) -> Result<bool, crate::models::FrontendError> {
        let trimmed_card_did = card_did.trim();
        let sanitized_syncs =
            sanitize_untrusted_frontend_sync_descriptors(card_syncs, humoco_market::MAX_CARD_DROPS);
        if (sanitized_syncs.is_empty() && card_profile.is_none()) || trimmed_card_did.is_empty() {
            return Ok(false);
        }

        let mut address_book: FrontendAddressBook =
            load_store_or_default(service, STORE_ADDRESS_BOOK, password)
                .map_err(crate::models::FrontendError::from)?;

        if apply_contact_update_from_card(
            &mut address_book,
            trimmed_card_did,
            &sanitized_syncs,
            card_profile,
        ) {
            save_store(service, STORE_ADDRESS_BOOK, &address_book, password)
                .map_err(crate::models::FrontendError::from)?;
            self.set_cached_contacts_for_service(service, Some(address_book));
            return Ok(true);
        }
        Ok(false)
    }

    pub fn record_contact_sync_health_batch(
        &self,
        service: &mut AppService,
        results: &[(String, bool)],
        now_secs: u64,
        password: Option<&str>,
    ) -> bool {
        if results.is_empty() {
            return false;
        }

        let mut address_book: FrontendAddressBook =
            match load_store_or_default(service, STORE_ADDRESS_BOOK, password) {
                Ok(ab) => ab,
                Err(e) => {
                    log::warn!(
                        "Failed to load address book in record_contact_sync_health_batch: {}",
                        e
                    );
                    return false;
                }
            };

        let mut policy_opt = match self.get_or_load_security_policy(service, password) {
            Ok(p) => Some(p),
            Err(e) => {
                log::warn!(
                    "Failed to load security policy during record_contact_sync_health_batch: {}",
                    e
                );
                None
            }
        };

        let (updated, policy_updated) = apply_contact_sync_health_batch(
            &mut address_book,
            policy_opt.as_mut(),
            results,
            now_secs,
        );

        if updated || policy_updated {
            let mut batch = super::ProfileBatchCommit::new();
            if updated {
                batch.contacts(address_book);
            }
            if let (true, Some(policy)) = (policy_updated, &policy_opt) {
                batch.security_policy(policy.clone());
            }
            let _ = batch.commit(self, service, password);
        }

        let mut public_updates: Vec<(String, bool)> = Vec::new();
        if let Some(ref policy) = policy_opt {
            for (url, success) in results {
                let norm_target = crate::services::common::normalize_sync_url(url);
                if norm_target.is_empty() {
                    continue;
                }
                for pd in &policy.public_syncs {
                    let nw = crate::services::common::normalize_sync_url(&pd.write_url);
                    let nr = crate::services::common::normalize_sync_url(&pd.read_url);
                    if nw == norm_target || nr == norm_target {
                        let key =
                            crate::services::sync_engine::card_sync::canonical_own_sync_probe_key(
                                &pd.write_url,
                            );
                        if !key.is_empty() {
                            public_updates.push((key, !*success));
                        }
                    }
                }
            }
        }
        let public_health_changed = if !public_updates.is_empty() {
            crate::services::sync_engine::record_public_sync_reachability_in_service(
                self,
                service,
                &public_updates,
                policy_opt.as_ref(),
                password,
                now_secs,
            )
        } else {
            false
        };

        updated || policy_updated || public_health_changed
    }

    pub fn prune_orphaned_market_selected_syncs(
        &self,
        service: &mut AppService,
        address_book: &FrontendAddressBook,
        removed_endpoints: &[crate::models::FrontendSyncDescriptor],
        password: Option<&str>,
    ) {
        if removed_endpoints.is_empty() {
            return;
        }

        let mut policy = match self.get_or_load_security_policy(service, password) {
            Ok(p) => p,
            Err(_) => return,
        };

        if policy.market_selected_syncs.is_empty() {
            return;
        }

        let admin_opt: Option<StoredSyncAdmin> =
            match load_store_opt(service, STORE_SYNC_ADMIN, password) {
                Ok(opt) => opt.flatten(),
                Err(e) => {
                    log::warn!(
                        "Failed to load {} during prune_orphaned_market_selected_syncs: {}",
                        STORE_SYNC_ADMIN.key,
                        e
                    );
                    return;
                }
            };

        let initial_count = policy.market_selected_syncs.len();
        policy.market_selected_syncs.retain(|sel| {
            let sr = normalize_sync_url(&sel.read_url);
            let sw = normalize_sync_url(&sel.write_url);
            if sr.is_empty() && sw.is_empty() {
                return false;
            }

            let was_removed = removed_endpoints
                .iter()
                .any(|rem| endpoints_overlap(&rem.read_url, &rem.write_url, &sr, &sw));

            if !was_removed {
                return true;
            }

            // 1. Matches StoredSyncAdmin?
            let matches_admin = admin_opt.as_ref().is_some_and(|a| {
                endpoints_overlap(&a.descriptor.read_url, &a.descriptor.write_url, &sr, &sw)
            });

            if matches_admin {
                return true;
            }

            // 2. Matches any remaining contact's syncs?
            let matches_contact = address_book.contacts.values().any(|c| {
                c.syncs
                    .iter()
                    .any(|ep| endpoints_overlap(&ep.read_url, &ep.write_url, &sr, &sw))
            });

            if matches_contact {
                return true;
            }

            // 3. Matches any policy.public_syncs?
            policy
                .public_syncs
                .iter()
                .any(|ps| endpoints_overlap(&ps.read_url, &ps.write_url, &sr, &sw))
        });

        if policy.market_selected_syncs.len() != initial_count {
            let updated_syncs = policy.market_selected_syncs.clone();
            let _ = self.save_security_policy(service, policy, password);
            crate::services::market_service::sync_own_card_drops_on_settings_change(
                self,
                service,
                &updated_syncs,
                password,
            );
        }
    }
}

pub(super) fn enrich_contact_with_wot(
    contact: &mut FrontendContact,
    wot_opt: Option<&humoco_wot::TrustRegister>,
) {
    if let Some(reg) = wot_opt {
        if let Ok(can_did) = canonicalize_did(&contact.did) {
            if reg.self_did == can_did {
                contact.trust_level = None;
                contact.desired_hops = None;
                contact.has_peer_list = false;
                contact.peer_list_updated_at = None;
                contact.is_mutual_contact = false;
                return;
            }
            contact.trust_level = reg.own_contacts.get(&can_did).map(|e| e.level);
            contact.desired_hops = reg.own_contacts.get(&can_did).map(|e| e.desired_hops);
            let peer_list = reg.raw_list_store.get(&can_did);
            contact.has_peer_list = peer_list.is_some();
            contact.peer_list_updated_at = peer_list.map(|l| l.iat);
            contact.is_mutual_contact = peer_list.is_some_and(|l| {
                l.disclosures
                    .values()
                    .any(|d| d.target_did == reg.self_did && d.level >= 1)
            });
        }
    }
}

pub(crate) fn format_public_profile_name(
    profile: &human_money_core::models::profile::PublicProfile,
) -> Option<String> {
    let first = profile.first_name.as_deref().unwrap_or("").trim();
    let last = profile.last_name.as_deref().unwrap_or("").trim();
    let full = match (first.is_empty(), last.is_empty()) {
        (false, false) => format!("{} {}", first, last),
        (false, true) => first.to_string(),
        (true, false) => last.to_string(),
        (true, true) => String::new(),
    };
    if !full.is_empty() {
        return Some(full);
    }
    let org = profile.organization.as_deref().unwrap_or("").trim();
    if !org.is_empty() {
        return Some(org.to_string());
    }
    let com = profile.community.as_deref().unwrap_or("").trim();
    if !com.is_empty() {
        return Some(com.to_string());
    }
    None
}

pub(crate) fn normalize_optional_local_label(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.chars().take(64).collect())
    }
}

/// Ensures no singleton/empty groups remain:
/// - Any `group_id` with `< 2` contacts is cleared from the remaining contact (preserving `account_label`).
/// - Any `contact_groups` entry with `< 2` contacts is removed so no orphaned group names linger.
pub(crate) fn prune_singleton_contact_groups(address_book: &mut FrontendAddressBook) -> bool {
    let mut counts: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for c in address_book.contacts.values() {
        if let Some(gid) = c
            .group_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            *counts.entry(gid.to_string()).or_insert(0) += 1;
        }
    }

    let mut changed = false;
    for c in address_book.contacts.values_mut() {
        let should_clear = match c.group_id.as_deref() {
            Some(gid) => {
                let t = gid.trim();
                t.is_empty() || counts.get(t).copied().unwrap_or(0) < 2
            }
            None => false,
        };
        if should_clear {
            c.group_id = None;
            changed = true;
        }
    }

    let before_groups = address_book.contact_groups.len();
    address_book
        .contact_groups
        .retain(|gid, _| counts.get(gid.as_str()).copied().unwrap_or(0) >= 2);
    if address_book.contact_groups.len() != before_groups {
        changed = true;
    }

    changed
}

/// Attaches the read-only `group_name` from `address_book.contact_groups` to in-memory contacts.
pub(crate) fn attach_group_names(
    contacts: &mut [FrontendContact],
    contact_groups: &std::collections::HashMap<String, String>,
) {
    for c in contacts.iter_mut() {
        c.group_name = c
            .group_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .and_then(|gid| contact_groups.get(gid))
            .cloned();
    }
}

fn short_did_suffix(did: &str) -> String {
    let trimmed = did.trim();
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.len() <= 4 {
        trimmed.to_string()
    } else {
        let tail: String = chars[chars.len() - 4..].iter().collect();
        format!("…{}", tail)
    }
}

/// Formats a contact name including local group title and disambiguating suffix
/// (`<group> · <accountLabel|differentName|…tail>`) when the contact belongs to a 2..N group.
pub(crate) fn format_contact_display_name_in_book(
    book: &FrontendAddressBook,
    contact: &FrontendContact,
) -> Option<String> {
    let base_name = format_contact_display_name(contact);
    let Some(gid) = contact
        .group_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return base_name;
    };

    let mut members: Vec<&FrontendContact> = book
        .contacts
        .values()
        .filter(|c| c.group_id.as_deref() == Some(gid))
        .collect();
    if members.len() < 2 {
        return base_name;
    }
    members.sort_by(|a, b| a.added_at.cmp(&b.added_at).then_with(|| a.did.cmp(&b.did)));

    let group_name = book
        .contact_groups
        .get(gid)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| members.iter().find_map(|m| format_contact_display_name(m)))
        .unwrap_or_else(|| short_did_suffix(&members[0].did));

    let raw_suffix = |m: &FrontendContact| -> String {
        if let Some(label) = m
            .account_label
            .as_deref()
            .and_then(normalize_optional_local_label)
        {
            return label;
        }
        if let Some(bn) = format_contact_display_name(m) {
            if bn.to_lowercase() != group_name.to_lowercase() {
                return bn;
            }
        }
        short_did_suffix(&m.did)
    };

    let mine = raw_suffix(contact);
    let mine_lower = mine.to_lowercase();
    let is_duplicate = members
        .iter()
        .filter(|m| m.did != contact.did)
        .any(|m| raw_suffix(m).to_lowercase() == mine_lower);
    let final_suffix = if is_duplicate {
        format!("{} ({})", mine, short_did_suffix(&contact.did))
    } else {
        mine
    };
    Some(format!("{} · {}", group_name, final_suffix))
}

pub(crate) fn format_contact_display_name(c: &FrontendContact) -> Option<String> {
    let first = c.profile.first_name.as_deref().unwrap_or("").trim();
    let last = c.profile.last_name.as_deref().unwrap_or("").trim();
    let full = match (first.is_empty(), last.is_empty()) {
        (false, false) => format!("{} {}", first, last),
        (false, true) => first.to_string(),
        (true, false) => last.to_string(),
        (true, true) => String::new(),
    };
    if !full.is_empty() {
        return Some(full);
    }
    let org = c.profile.organization.as_deref().unwrap_or("").trim();
    if !org.is_empty() {
        return Some(org.to_string());
    }
    let com = c.profile.community.as_deref().unwrap_or("").trim();
    if !com.is_empty() {
        return Some(com.to_string());
    }
    None
}

pub(crate) fn find_contact_in_book<'a>(
    book: &'a FrontendAddressBook,
    target_did: &str,
) -> Option<&'a FrontendContact> {
    let trimmed_target = target_did.trim();
    if trimmed_target.is_empty() {
        return None;
    }
    if let Some((_, exact_contact)) = book
        .contacts
        .iter()
        .find(|(k, _)| k.trim() == trimmed_target)
    {
        return Some(exact_contact);
    }
    let can_target = canonicalize_did(trimmed_target).ok()?;
    book.contacts
        .values()
        .find(|c| canonicalize_did(&c.did).ok().as_ref() == Some(&can_target))
}

pub(crate) fn find_card_in_store<'a>(
    store: &'a humoco_market::CardStore,
    did: &str,
) -> Option<&'a humoco_market::StoredCard> {
    let trimmed = did.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(exact) = store.cards.get(trimmed) {
        if !exact.card.disclosures.is_empty() {
            return Some(exact);
        }
    }
    let can_target = canonicalize_did(trimmed).ok()?;
    store
        .cards
        .values()
        .filter(|sc| {
            !sc.card.disclosures.is_empty()
                && canonicalize_did(&sc.card.payload.did).ok().as_ref() == Some(&can_target)
        })
        .max_by_key(|sc| sc.card.payload.v)
        .or_else(|| store.cards.get(&can_target))
        .or_else(|| store.cards.get(trimmed))
}

pub(crate) fn lookup_contact_name(
    contacts_map: Option<&FrontendAddressBook>,
    target_did: &str,
) -> Option<String> {
    let book = contacts_map?;
    let trimmed_target = target_did.trim();
    if let Some((_, exact_contact)) = book
        .contacts
        .iter()
        .find(|(k, _)| k.trim() == trimmed_target)
    {
        if let Some(name) = format_contact_display_name(exact_contact) {
            return Some(name);
        }
    }
    let can_target = canonicalize_did(trimmed_target).ok()?;
    for c in book.contacts.values() {
        if canonicalize_did(&c.did).ok().as_ref() == Some(&can_target) {
            if let Some(name) = format_contact_display_name(c) {
                return Some(name);
            }
        }
    }
    None
}

pub(crate) fn resolve_display_name(
    contacts_map: Option<&FrontendAddressBook>,
    card_store: Option<&humoco_market::CardStore>,
    target_did: &str,
) -> Option<String> {
    lookup_contact_name(contacts_map, target_did).or_else(|| {
        let store = card_store?;
        let sc = find_card_in_store(store, target_did)?;
        let prof = humoco_market::extract_public_profile(&sc.card);
        format_public_profile_name(&prof)
    })
}

/// Applies disclosed business card profile fields to an existing address-book contact.
/// Always syncs `picture_url` with the card (clearing it when removed from the card), and
/// populates missing names without overwriting custom names already set by the user.
pub fn apply_card_profile_to_contact(
    contact: &mut FrontendContact,
    card_profile: &human_money_core::models::profile::PublicProfile,
) -> bool {
    let mut changed = false;

    let incoming_pic = card_profile
        .picture_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if contact.profile.picture_url.as_deref() != incoming_pic {
        contact.profile.picture_url = incoming_pic.map(|s| s.to_string());
        changed = true;
    }

    let has_existing_name = contact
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

    if !has_existing_name {
        if let Some(ref first) = card_profile.first_name {
            if !first.trim().is_empty() {
                contact.profile.first_name = Some(first.trim().to_string());
                changed = true;
            }
        }
        if let Some(ref last) = card_profile.last_name {
            if !last.trim().is_empty() {
                contact.profile.last_name = Some(last.trim().to_string());
                changed = true;
            }
        }
        if let Some(ref org) = card_profile.organization {
            if !org.trim().is_empty() {
                contact.profile.organization = Some(org.trim().to_string());
                changed = true;
            }
        }
        if let Some(ref com) = card_profile.community {
            if !com.trim().is_empty() {
                contact.profile.community = Some(com.trim().to_string());
                changed = true;
            }
        }
    }

    if !card_profile.geo.is_empty() && contact.profile.geo != card_profile.geo {
        contact.profile.geo = card_profile.geo.clone();
        changed = true;
    }

    changed
}

fn apply_to_matching_contacts(
    address_book: &mut FrontendAddressBook,
    card_did: &str,
    mut apply_fn: impl FnMut(&mut FrontendContact) -> bool,
) -> bool {
    let trimmed_card_did = card_did.trim();
    if trimmed_card_did.is_empty() {
        return false;
    }
    let mut updated = false;
    let mut exact_matched = false;
    for (k, contact) in address_book.contacts.iter_mut() {
        if k.trim() == trimmed_card_did {
            exact_matched = true;
            if apply_fn(contact) {
                updated = true;
            }
        }
    }
    if !exact_matched {
        if let Ok(can_card) = canonicalize_did(trimmed_card_did) {
            for contact in address_book.contacts.values_mut() {
                if canonicalize_did(&contact.did).ok().as_ref() == Some(&can_card)
                    && apply_fn(contact)
                {
                    updated = true;
                }
            }
        }
    }
    updated
}

/// Result of ingesting a single `CardEnvelope` into in-memory `CardStore` and `FrontendAddressBook`.
pub(crate) struct CardEnvelopeIngestOutcome {
    pub accept_outcome: humoco_market::AcceptOutcome,
    pub card_store_changed: bool,
    pub address_book_changed: bool,
    pub is_tombstone: bool,
    pub is_self_card: bool,
}

fn is_self_card_pubkey(own_pk_bytes: Option<[u8; 32]>, card_did: &str) -> bool {
    let Some(my_pk) = own_pk_bytes else {
        return false;
    };
    human_money_core::crypto::get_pubkey_from_user_id(card_did)
        .ok()
        .map(|pk| *pk.as_bytes() == my_pk)
        .unwrap_or(false)
}

/// Canonical card-envelope ingest shared by online sync, manual card import, piggybacked transfer cards,
/// and direct LAN peer exchange: enforces Ed25519 self-card suppression, KnownOffender checks,
/// unconditional coordinate updates (including removal), and tombstone avatar cleanup.
#[allow(clippy::too_many_arguments)]
pub(crate) fn ingest_card_envelope_in_memory(
    env: &humoco_market::CardEnvelope,
    writer_did: Option<&str>,
    now_secs: u64,
    max_stored_cards: usize,
    service: &AppService,
    own_pk_bytes: Option<[u8; 32]>,
    card_store: &mut humoco_market::CardStore,
    address_book: &mut FrontendAddressBook,
) -> Result<CardEnvelopeIngestOutcome, AppFacadeError> {
    if let Ok(card) = humoco_market::verify_sd_card(&env.card_wire) {
        if is_self_card_pubkey(own_pk_bytes, &card.payload.did) {
            return Ok(CardEnvelopeIngestOutcome {
                accept_outcome: humoco_market::AcceptOutcome::IgnoredStale,
                card_store_changed: false,
                address_book_changed: false,
                is_tombstone: false,
                is_self_card: true,
            });
        }
    }

    let accept_outcome = service.with_wallet(|wallet| {
        let is_offender = |did: &str| {
            use human_money_core::models::conflict::TrustStatus;
            matches!(wallet.check_reputation(did), TrustStatus::KnownOffender(_))
        };
        let own_coords = wallet
            .profile
            .coordinates
            .as_deref()
            .and_then(humoco_market::parse_coordinates_pair);
        if let Some(writer) = writer_did {
            humoco_market::accept_envelope_with_writer(
                card_store,
                env,
                Some(writer),
                now_secs,
                max_stored_cards,
                own_coords,
                &is_offender,
            )
        } else {
            humoco_market::accept_envelope_manual(
                card_store,
                env,
                now_secs,
                max_stored_cards,
                own_coords,
                &is_offender,
            )
        }
    })?;

    let mut card_store_changed = false;
    let mut address_book_changed = false;
    let mut is_tombstone = false;

    if let humoco_market::AcceptOutcome::Accepted { ref did, .. } = accept_outcome {
        card_store_changed = true;
        if let Some(stored) = card_store.cards.get(did) {
            if stored.card.disclosures.is_empty() {
                is_tombstone = true;
                if clear_contact_picture_on_card_tombstone(address_book, did) {
                    address_book_changed = true;
                }
                if apply_card_coordinates_to_contact(address_book, did, None) {
                    address_book_changed = true;
                }
            } else {
                let card_syncs = sanitize_untrusted_sync_descriptors(
                    &stored.card.payload.drops,
                    humoco_market::MAX_CARD_DROPS,
                );
                let card_profile = humoco_market::extract_public_profile(&stored.card);
                let card_coords = humoco_market::extract_card_coordinates(&stored.card);
                if apply_contact_update_from_card(
                    address_book,
                    did,
                    &card_syncs,
                    Some(&card_profile),
                ) {
                    address_book_changed = true;
                }
                if apply_card_coordinates_to_contact(address_book, did, card_coords.as_deref()) {
                    address_book_changed = true;
                }
            }
        }
    }

    Ok(CardEnvelopeIngestOutcome {
        accept_outcome,
        card_store_changed,
        address_book_changed,
        is_tombstone,
        is_self_card: false,
    })
}

/// Applies ~1 km comfort coordinates extracted from an SdCard onto a contact,
/// clearing previously stored card coordinates when `coords` is `None` or empty.
pub(crate) fn apply_card_coordinates_to_contact(
    address_book: &mut FrontendAddressBook,
    card_did: &str,
    coords: Option<&str>,
) -> bool {
    let next = coords.map(str::trim).filter(|s| !s.is_empty());
    apply_to_matching_contacts(address_book, card_did, |contact| {
        if contact.profile.coordinates.as_deref() != next {
            contact.profile.coordinates = next.map(str::to_string);
            true
        } else {
            false
        }
    })
}

/// Enriches an address-book contact's `picture_url` from a known published `CardStore` entry
/// when the stored contact lacks an avatar. Never applies pictures from empty tombstone cards.
pub(crate) fn enrich_contact_with_card(
    contact: &mut FrontendContact,
    card_store_opt: Option<&humoco_market::CardStore>,
) {
    let has_pic = contact
        .profile
        .picture_url
        .as_deref()
        .map(str::trim)
        .is_some_and(|s| !s.is_empty());
    if has_pic {
        return;
    }
    let Some(store) = card_store_opt else {
        return;
    };
    let Some(stored) = find_card_in_store(store, &contact.did) else {
        return;
    };
    if stored.card.disclosures.is_empty() {
        return;
    }
    let card_profile = humoco_market::extract_public_profile(&stored.card);
    if let Some(pic) = card_profile
        .picture_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        contact.profile.picture_url = Some(pic.to_string());
    }
}

/// Clears cached `picture_url` on matching address-book contacts when a card tombstone arrives.
pub(crate) fn clear_contact_picture_on_card_tombstone(
    address_book: &mut FrontendAddressBook,
    card_did: &str,
) -> bool {
    apply_to_matching_contacts(address_book, card_did, |contact| {
        contact.profile.picture_url.take().is_some()
    })
}

pub(crate) fn apply_contact_update_from_card(
    address_book: &mut FrontendAddressBook,
    card_did: &str,
    card_syncs: &[crate::models::FrontendSyncDescriptor],
    card_profile: Option<&human_money_core::models::profile::PublicProfile>,
) -> bool {
    let sanitized_syncs =
        sanitize_untrusted_frontend_sync_descriptors(card_syncs, humoco_market::MAX_CARD_DROPS);
    if sanitized_syncs.is_empty() && card_profile.is_none() {
        return false;
    }
    apply_to_matching_contacts(address_book, card_did, |contact| {
        let mut updated = false;
        if !sanitized_syncs.is_empty() {
            let merged = merge_contact_syncs(&contact.syncs, &sanitized_syncs);
            if contact.syncs != merged {
                contact.syncs = merged;
                updated = true;
            }
        }
        if let Some(prof) = card_profile {
            if apply_card_profile_to_contact(contact, prof) {
                updated = true;
            }
        }
        updated
    })
}

const CONTACT_SYNC_LAST_SEEN_REFRESH_SECS: u64 = 86_400;

pub(crate) fn apply_contact_sync_health_batch(
    address_book: &mut FrontendAddressBook,
    mut policy_opt: Option<&mut SecurityPolicy>,
    results: &[(String, bool)],
    now_secs: u64,
) -> (bool, bool) {
    if results.is_empty() {
        return (false, false);
    }
    let mut updated = false;
    for (url, success) in results {
        let norm_target = crate::services::common::normalize_sync_url(url);
        if norm_target.is_empty() {
            continue;
        }
        for contact in address_book.contacts.values_mut() {
            for sync_ep in &mut contact.syncs {
                let norm_read = crate::services::common::normalize_sync_url(&sync_ep.read_url);
                let norm_write = crate::services::common::normalize_sync_url(&sync_ep.write_url);
                if norm_read == norm_target || norm_write == norm_target {
                    let next_status = if sync_ep.status == "deprecating"
                        && sync_ep.sunset_at.is_some_and(|eff| now_secs >= eff)
                    {
                        "revoked"
                    } else {
                        sync_ep.status.as_str()
                    };
                    let is_revocation_state =
                        next_status == "deprecating" || next_status == "revoked";
                    if *success {
                        let target_status = if !is_revocation_state {
                            if next_status == "active" {
                                "active"
                            } else if next_status == "unreachable" {
                                let is_selected = policy_opt
                                    .as_deref()
                                    .map(|s| {
                                        s.market_selected_syncs.iter().any(|sel| {
                                            endpoints_overlap(
                                                &sel.read_url,
                                                &sel.write_url,
                                                &norm_read,
                                                &norm_write,
                                            )
                                        })
                                    })
                                    .unwrap_or(false);
                                if is_selected {
                                    "active"
                                } else {
                                    "unverified"
                                }
                            } else if next_status.is_empty() {
                                "unverified"
                            } else {
                                next_status
                            }
                        } else {
                            next_status
                        };
                        let status_unchanged = target_status == sync_ep.status;
                        let recently_seen = sync_ep.last_seen_at.is_some_and(|prev| {
                            now_secs.saturating_sub(prev) < CONTACT_SYNC_LAST_SEEN_REFRESH_SECS
                        });
                        if status_unchanged && sync_ep.fail_count == 0 && recently_seen {
                            continue;
                        }
                        sync_ep.status = target_status.to_string();
                        sync_ep.last_seen_at = Some(now_secs);
                        sync_ep.fail_count = 0;
                    } else {
                        sync_ep.status = next_status.to_string();
                        sync_ep.last_error_at = Some(now_secs);
                        sync_ep.fail_count = sync_ep.fail_count.saturating_add(1);
                        if !is_revocation_state
                            && (sync_ep.status != "pending_auth" || sync_ep.fail_count >= 3)
                        {
                            sync_ep.status = "unreachable".to_string();
                        }
                    }
                    updated = true;
                }
            }
        }
    }

    let mut policy_updated = false;
    if let Some(ref mut policy) = policy_opt {
        for (url, success) in results {
            let norm_target = crate::services::common::normalize_sync_url(url);
            if norm_target.is_empty() {
                continue;
            }
            for sel in &mut policy.market_selected_syncs {
                let norm_read = crate::services::common::normalize_sync_url(&sel.read_url);
                let norm_write = crate::services::common::normalize_sync_url(&sel.write_url);
                if norm_read == norm_target || norm_write == norm_target {
                    let next_status = if sel.status == "deprecating"
                        && sel.sunset_at.is_some_and(|eff| now_secs >= eff)
                    {
                        "revoked"
                    } else {
                        sel.status.as_str()
                    };
                    let is_revocation_state =
                        next_status == "deprecating" || next_status == "revoked";
                    if *success {
                        let target_status = if !is_revocation_state {
                            "active"
                        } else {
                            next_status
                        };
                        let status_unchanged = target_status == sel.status;
                        let recently_seen = sel.last_seen_at.is_some_and(|prev| {
                            now_secs.saturating_sub(prev) < CONTACT_SYNC_LAST_SEEN_REFRESH_SECS
                        });
                        if status_unchanged && sel.fail_count == 0 && recently_seen {
                            continue;
                        }
                        sel.status = target_status.to_string();
                        sel.last_seen_at = Some(now_secs);
                        sel.fail_count = 0;
                    } else {
                        sel.status = next_status.to_string();
                        sel.last_error_at = Some(now_secs);
                        sel.fail_count = sel.fail_count.saturating_add(1);
                        if !is_revocation_state {
                            sel.status = "unreachable".to_string();
                        }
                    }
                    policy_updated = true;
                }
            }
        }
    }
    (updated, policy_updated)
}

pub fn merge_contact_syncs(
    existing: &[crate::models::FrontendSyncDescriptor],
    card_syncs: &[crate::models::FrontendSyncDescriptor],
) -> Vec<crate::models::FrontendSyncDescriptor> {
    let mut result: Vec<crate::models::FrontendSyncDescriptor> = Vec::with_capacity(2);

    let merge_entry = |res: &mut Vec<crate::models::FrontendSyncDescriptor>,
                       d: &crate::models::FrontendSyncDescriptor| {
        let w = crate::services::common::normalize_sync_url(&d.write_url);
        let r = crate::services::common::normalize_sync_url(&d.read_url);
        if w.is_empty() && r.is_empty() {
            return;
        }

        if let Some(target) = res.iter_mut().find(|existing_entry| {
            let ew = crate::services::common::normalize_sync_url(&existing_entry.write_url);
            let er = crate::services::common::normalize_sync_url(&existing_entry.read_url);
            (!w.is_empty() && !ew.is_empty() && w == ew)
                || (!r.is_empty() && !er.is_empty() && r == er)
        }) {
            if target.read_url.is_empty() && !d.read_url.is_empty() {
                target.read_url = d.read_url.clone();
            }
            if target.drop_pub.is_empty() && !d.drop_pub.is_empty() {
                target.drop_pub = d.drop_pub.clone();
            }
            if target.write_url.is_empty() && !d.write_url.is_empty() {
                target.write_url = d.write_url.clone();
            }
            if target.slot_id.is_none() && d.slot_id.is_some() {
                target.slot_id = d.slot_id.clone();
            }
            // Preserve local health/probe/revocation metadata when merging incoming card/reply
            // descriptors for an already-known URL (prevents resetting last_seen_at / revoked status).
            if target.last_probed_at.is_none() && d.last_probed_at.is_some() {
                target.last_probed_at = d.last_probed_at;
            }
            if target.last_seen_at.is_none() && d.last_seen_at.is_some() {
                target.last_seen_at = d.last_seen_at;
            }
            if target.last_error_at.is_none() && d.last_error_at.is_some() {
                target.last_error_at = d.last_error_at;
            }
            if target.fail_count == 0 && d.fail_count > 0 {
                target.fail_count = d.fail_count;
            }
            let preserve_existing_status = (target.status == "unverified"
                && d.status != "unverified")
                || (matches!(d.status.as_str(), "deprecating" | "revoked" | "unreachable")
                    && target.status == "active");
            if preserve_existing_status {
                target.status = d.status.clone();
                if matches!(d.status.as_str(), "deprecating" | "revoked") {
                    target.sunset_at = d.sunset_at.or(target.sunset_at);
                    target.revocation_reason = d
                        .revocation_reason
                        .clone()
                        .or_else(|| target.revocation_reason.clone());
                    target.replacement =
                        d.replacement.clone().or_else(|| target.replacement.clone());
                }
            }
        } else if res.len() < humoco_market::MAX_CARD_DROPS {
            res.push(d.clone());
        }
    };

    // Newest card sync endpoints take precedence, preserving priority order
    for d in card_syncs {
        merge_entry(&mut result, d);
    }
    for d in existing {
        merge_entry(&mut result, d);
    }

    result
}

pub fn apply_revocation_notice<T: SyncRevocationFields>(
    ep: &mut T,
    notice: &crate::sync_client::SyncRevocationNotice,
    now_secs: u64,
) {
    if is_revocation_effective(ep, now_secs) {
        *ep.status_mut() = "revoked".to_string();
        return;
    }
    *ep.status_mut() = if now_secs >= notice.effective_at {
        "revoked".to_string()
    } else {
        "deprecating".to_string()
    };
    *ep.sunset_at_mut() = Some(notice.effective_at);
    *ep.revocation_reason_mut() = notice.reason.clone();
    *ep.replacement_mut() = notice.replacement.clone().map(Into::into);
}

/// Returns `true` if `ep` has already transitioned into an effective (irreversible) revocation.
pub fn is_revocation_effective<T: SyncRevocationFields>(ep: &mut T, now_secs: u64) -> bool {
    is_endpoint_revoked(ep.status_mut())
        || ep.sunset_at_mut().is_some_and(|sunset| now_secs >= sunset)
}

pub fn clear_revocation<T: SyncRevocationFields>(
    ep: &mut T,
    fallback_status: &str,
    now_secs: u64,
) -> bool {
    // Once a revocation has taken effect (status == "revoked" or now_secs >= sunset_at),
    // it remains permanently sticky so a compromised server cannot un-revoke via HTTP 404.
    if is_revocation_effective(ep, now_secs) {
        return false;
    }
    let is_deprecating = ep.status_mut().eq_ignore_ascii_case("deprecating");
    if ep.sunset_at_mut().is_some()
        || ep.revocation_reason_mut().is_some()
        || ep.replacement_mut().is_some()
        || is_deprecating
    {
        if is_deprecating {
            *ep.status_mut() = fallback_status.to_string();
        }
        *ep.sunset_at_mut() = None;
        *ep.revocation_reason_mut() = None;
        *ep.replacement_mut() = None;
        true
    } else {
        false
    }
}

pub fn apply_revocation_notice_to_address_book(
    address_book: &mut crate::models::FrontendAddressBook,
    old_read_url: &str,
    notice: &crate::sync_client::SyncRevocationNotice,
    now_secs: u64,
) -> bool {
    let old_norm = crate::services::common::normalize_sync_url(old_read_url);
    let notice_pub = notice.drop_pub.trim().to_lowercase();
    let mut updated = false;

    for contact in address_book.contacts.values_mut() {
        let syncs_len = contact.syncs.len();
        let existing_endpoints: Vec<(String, String)> = contact
            .syncs
            .iter()
            .map(|o| {
                (
                    crate::services::common::normalize_sync_url(&o.read_url),
                    crate::services::common::normalize_sync_url(&o.write_url),
                )
            })
            .collect();
        let mut idx_to_replace: Option<(usize, crate::models::FrontendSyncDescriptor)> = None;
        let mut idx_to_append: Option<crate::models::FrontendSyncDescriptor> = None;
        let mut idx_to_remove: Option<usize> = None;

        for (idx, ep) in contact.syncs.iter_mut().enumerate() {
            if normalize_sync_url(&ep.read_url) != old_norm {
                continue;
            }
            if !drop_pub_matches(&ep.drop_pub, &notice_pub) {
                continue;
            }

            let prev_status = ep.status.clone();
            let prev_sunset = ep.sunset_at;
            let prev_reason = ep.revocation_reason.clone();
            let prev_rep = ep.replacement.clone();

            apply_revocation_notice(ep, notice, now_secs);
            if ep.status != prev_status
                || ep.sunset_at != prev_sunset
                || ep.revocation_reason != prev_reason
                || ep.replacement != prev_rep
            {
                updated = true;
            }
            let is_revoked_now = is_endpoint_revoked(&ep.status);

            if let Some(ref rep) = ep.replacement {
                let rep_r = crate::services::common::normalize_sync_url(&rep.read_url);
                let rep_w = crate::services::common::normalize_sync_url(&rep.write_url);
                let ep_r = crate::services::common::normalize_sync_url(&ep.read_url);
                let ep_w = crate::services::common::normalize_sync_url(&ep.write_url);

                // Anti-loop: ignore self-redirects or targets already present on this contact
                let is_self_redirect = rep_r == ep_r || (!rep_w.is_empty() && rep_w == ep_w);
                let already_present = existing_endpoints
                    .iter()
                    .any(|(or, ow)| *or == rep_r || (!rep_w.is_empty() && *ow == rep_w));

                if !is_self_redirect && !already_present {
                    let same_drop_pub = !ep.drop_pub.trim().is_empty()
                        && drop_pub_matches(&ep.drop_pub, &rep.drop_pub);
                    let new_desc = crate::models::FrontendSyncDescriptor {
                        write_url: rep.write_url.clone(),
                        read_url: rep.read_url.clone(),
                        // Keep the existing slot_id on same-operator relocation so outbox routing keeps working.
                        slot_id: if same_drop_pub {
                            ep.slot_id.clone()
                        } else {
                            None
                        },
                        drop_pub: rep.drop_pub.clone(),
                        status: "unverified".to_string(),
                        ..Default::default()
                    };
                    if is_revoked_now {
                        idx_to_replace = Some((idx, new_desc));
                    } else if syncs_len < humoco_market::MAX_CARD_DROPS {
                        idx_to_append = Some(new_desc);
                    }
                } else if is_revoked_now && !is_self_redirect && already_present {
                    // Grace-period appended replacement is already present: prune the expired revoked slot.
                    idx_to_remove = Some(idx);
                }
            }
        }

        if let Some((idx, new_desc)) = idx_to_replace {
            contact.syncs[idx] = new_desc;
            updated = true;
        } else if let Some(rm_idx) = idx_to_remove {
            contact.syncs.remove(rm_idx);
            updated = true;
        } else if let Some(new_desc) = idx_to_append {
            if contact.syncs.len() < humoco_market::MAX_CARD_DROPS {
                contact.syncs.push(new_desc);
                updated = true;
            }
        }
    }

    updated
}
