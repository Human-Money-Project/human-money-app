// src-tauri/src/commands/contacts.rs
use crate::models::{FrontendContact, FrontendError};
use crate::state::RequiredAccess;
use crate::AppState;
use log::info;

#[tauri::command]
pub fn get_contacts(state: tauri::State<AppState>) -> Result<Vec<FrontendContact>, FrontendError> {
    state.authorize(RequiredAccess::Unlocked, None)?;
    state.get_cached_contacts().map_err(FrontendError::from)
}

#[tauri::command]
pub async fn save_contact(
    contact: FrontendContact,
    password: Option<String>,
    preserve_manual_card: Option<bool>,
    state: tauri::State<'_, AppState>,
) -> Result<(), FrontendError> {
    let mut contact = contact;
    let validated_did =
        human_money_core::ValidatedUserId::parse(&contact.did).map_err(FrontendError::from)?;
    contact.did = validated_did.into_string();
    crate::services::sync_endpoints::validate_contact_sync_descriptors(&contact.syncs)?;
    let contact_did = contact.did.clone();
    let trust_level = contact.trust_level;
    let sync_write_urls: Vec<String> = contact
        .syncs
        .iter()
        .map(|d| d.write_url.clone())
        .filter(|u| !u.trim().is_empty())
        .collect();
    let needs_sync_probe = contact
        .syncs
        .iter()
        .any(|d| d.drop_pub.trim().is_empty() || d.read_url.trim().is_empty());
    info!(
        "Saving contact (syncs={}, trust_level={:?})",
        contact.syncs.len(),
        trust_level
    );
    let (session, resolved_pw) = {
        let (mut service, resolved_pw) =
            state.authorize_and_lock_secret(RequiredAccess::DailyPay, password.as_deref())?;
        let session = state.session_token_for_service(&service)?;
        let pw = resolved_pw.as_deref().map(String::as_str);
        state
            .save_contact_with_options(
                &mut service,
                contact,
                pw,
                preserve_manual_card.unwrap_or(false),
            )
            .map_err(FrontendError::from)?;
        for write_url in &sync_write_urls {
            state.clear_write_unauthorized_origin(write_url);
        }
        (session, resolved_pw)
    };
    state.wake_sync_coordinator(crate::state::SyncWakeRequest {
        post: true,
        sync_members: true,
        ..Default::default()
    });
    let follow_pw = resolved_pw.as_deref().map(String::as_str);

    // Probe unverified contact syncs if needed, then send initial WoT handshake
    // (only when global auto_sync_enabled is active).
    if state.is_generation_current(session.generation)
        && crate::services::sync_coordinator::is_auto_sync_enabled(&state)
    {
        if needs_sync_probe {
            let _ = crate::services::sync_engine::probe_contact_syncs_with_session(
                &session, false, follow_pw, &state,
            )
            .await;
        }
        if let Some(lvl) = trust_level {
            if (1..=3).contains(&lvl) && state.is_generation_current(session.generation) {
                let _ = crate::services::post_service::send_wot_handshake_via_post_with_session(
                    &session,
                    contact_did,
                    1,
                    true,
                    follow_pw,
                    &state,
                )
                .await;
            }
        }
    }

    Ok(())
}

#[tauri::command]
pub fn delete_contact(
    did: String,
    password: Option<String>,
    preserve_manual_card: Option<bool>,
    state: tauri::State<AppState>,
) -> Result<(), FrontendError> {
    let did = did.trim().to_string();
    info!("Deleting contact");
    let (mut service, resolved_pw) =
        state.authorize_and_lock_secret(RequiredAccess::DailyPay, password.as_deref())?;
    let pw = resolved_pw.as_deref().map(String::as_str);
    state
        .delete_contact_with_options(
            &mut service,
            &did,
            pw,
            preserve_manual_card.unwrap_or(false),
        )
        .map_err(FrontendError::from)
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn link_contacts_to_group(
    source_did: String,
    target_did: String,
    group_name: Option<String>,
    source_label: Option<String>,
    target_label: Option<String>,
    copy_trust_from_target: Option<bool>,
    password: Option<String>,
    state: tauri::State<AppState>,
) -> Result<String, FrontendError> {
    info!("Linking contacts into local group");
    let copy_trust = copy_trust_from_target.unwrap_or(false);
    let (mut service, resolved_pw) =
        state.authorize_and_lock_secret(RequiredAccess::DailyPay, password.as_deref())?;
    let pw = resolved_pw.as_deref().map(String::as_str);
    let group_id = state
        .link_contacts_to_group(
            &mut service,
            &source_did,
            &target_did,
            group_name.as_deref(),
            source_label.as_deref(),
            target_label.as_deref(),
            copy_trust,
            pw,
        )
        .map_err(FrontendError::from)?;
    if copy_trust {
        state.wake_sync_coordinator(crate::state::SyncWakeRequest {
            post: true,
            sync_members: true,
            ..Default::default()
        });
    }
    Ok(group_id)
}

#[tauri::command]
pub fn unlink_contact_from_group(
    did: String,
    password: Option<String>,
    state: tauri::State<AppState>,
) -> Result<(), FrontendError> {
    info!("Unlinking contact from local group");
    let (mut service, resolved_pw) =
        state.authorize_and_lock_secret(RequiredAccess::DailyPay, password.as_deref())?;
    let pw = resolved_pw.as_deref().map(String::as_str);
    state
        .unlink_contact_from_group(&mut service, &did, pw)
        .map_err(FrontendError::from)
}

#[tauri::command]
pub fn rename_contact_group(
    group_id: String,
    group_name: String,
    password: Option<String>,
    state: tauri::State<AppState>,
) -> Result<(), FrontendError> {
    info!("Renaming local contact group");
    let (mut service, resolved_pw) =
        state.authorize_and_lock_secret(RequiredAccess::DailyPay, password.as_deref())?;
    let pw = resolved_pw.as_deref().map(String::as_str);
    state
        .rename_contact_group(&mut service, &group_id, &group_name, pw)
        .map_err(FrontendError::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_contacts_ipc_parsing() {
        // Test that FrontendContact can be parsed from JSON
        let valid_json = r#"{
            "did": "did:key:z123",
            "profile": {
                "id": "did:key:z123",
                "firstName": "John",
                "lastName": "Doe",
                "organization": "Test Org",
                "address": {
                    "street": "Test Street",
                    "houseNumber": "123",
                    "zipCode": "12345",
                    "city": "Test City",
                    "country": "Germany",
                    "fullAddress": "Test Street 123, 12345 Test City, Germany"
                },
                "gender": "1",
                "email": "john@example.com",
                "phone": "123456789",
                "coordinates": "51.16, 10.45",
                "url": "https://example.com"
            },
            "tags": ["friend", "family"],
            "addedAt": "2024-01-01T00:00:00Z",
            "notes": "Test contact"
        }"#;

        let result: Result<FrontendContact, _> = serde_json::from_str(valid_json);
        assert!(
            result.is_ok(),
            "Valid FrontendContact JSON should parse successfully"
        );

        let contact = result.unwrap();
        assert_eq!(contact.did, "did:key:z123");
        assert_eq!(contact.tags, vec!["friend", "family"]);
        assert_eq!(contact.profile.first_name, Some("John".to_string()));
    }

    #[test]
    fn test_address_book_serialization() {
        // Test that FrontendAddressBook can be serialized and deserialized
        use crate::models::FrontendAddressBook;

        let mut address_book = FrontendAddressBook::default();

        let contact_json = r#"{
            "did": "did:key:z456",
            "profile": {
                "id": "did:key:z456",
                "firstName": "Jane",
                "lastName": "Smith"
            },
            "tags": ["colleague"],
            "addedAt": "2024-01-02T00:00:00Z"
        }"#;

        let contact: FrontendContact = serde_json::from_str(contact_json).unwrap();
        address_book.contacts.insert(contact.did.clone(), contact);

        let serialized = serde_json::to_string(&address_book);
        assert!(serialized.is_ok(), "FrontendAddressBook should serialize");

        let deserialized: Result<FrontendAddressBook, _> =
            serde_json::from_str(&serialized.unwrap());
        assert!(
            deserialized.is_ok(),
            "FrontendAddressBook should deserialize"
        );

        let deserialized_book = deserialized.unwrap();
        assert_eq!(deserialized_book.contacts.len(), 1);
        assert!(deserialized_book.contacts.contains_key("did:key:z456"));
    }

    #[test]
    fn test_contact_serialization_roundtrip() {
        // Test that a contact can be serialized and deserialized without data loss
        let original_json = r#"{
            "did": "did:key:z789",
            "profile": {
                "id": "did:key:z789",
                "firstName": "Alice",
                "lastName": "Wonder",
                "organization": "Wonderland Inc",
                "community": "Fantasy",
                "address": {
                    "street": "Wonder Lane",
                    "houseNumber": "42",
                    "zipCode": "54321",
                    "city": "Wonder City",
                    "country": "Wonderland",
                    "fullAddress": "Wonder Lane 42, 54321 Wonder City, Wonderland"
                },
                "gender": "2",
                "email": "alice@wonderland.com",
                "phone": "987654321",
                "coordinates": "52.52, 13.40",
                "url": "https://wonderland.com",
                "serviceOffer": "Wonderful services",
                "needs": "Nothing"
            },
            "tags": ["vip", "friend"],
            "addedAt": "2024-01-03T00:00:00Z",
            "notes": "VIP contact"
        }"#;

        let original: FrontendContact = serde_json::from_str(original_json).unwrap();
        let serialized = serde_json::to_string(&original).unwrap();
        let deserialized: FrontendContact = serde_json::from_str(&serialized).unwrap();

        assert_eq!(original.did, deserialized.did);
        assert_eq!(original.tags, deserialized.tags);
        assert_eq!(original.added_at, deserialized.added_at);
        assert_eq!(original.notes, deserialized.notes);
        assert_eq!(original.profile.id, deserialized.profile.id);
        assert_eq!(original.profile.first_name, deserialized.profile.first_name);
        assert_eq!(original.profile.last_name, deserialized.profile.last_name);
        assert_eq!(
            original.profile.organization,
            deserialized.profile.organization
        );
        assert_eq!(original.profile.community, deserialized.profile.community);
        let orig_addr = original.profile.address.as_ref().unwrap();
        let des_addr = deserialized.profile.address.as_ref().unwrap();
        assert_eq!(orig_addr.street, des_addr.street);
        assert_eq!(orig_addr.house_number, des_addr.house_number);
        assert_eq!(orig_addr.zip_code, des_addr.zip_code);
        assert_eq!(orig_addr.city, des_addr.city);
        assert_eq!(orig_addr.country, des_addr.country);
        assert_eq!(orig_addr.full_address, des_addr.full_address);
        assert_eq!(original.profile.gender, deserialized.profile.gender);
        assert_eq!(original.profile.email, deserialized.profile.email);
        assert_eq!(original.profile.phone, deserialized.profile.phone);
        assert_eq!(
            original.profile.coordinates,
            deserialized.profile.coordinates
        );
        assert_eq!(original.profile.url, deserialized.profile.url);
        assert_eq!(
            original.profile.service_offer,
            deserialized.profile.service_offer
        );
        assert_eq!(original.profile.needs, deserialized.profile.needs);
    }

    #[test]
    fn test_get_contacts_uses_cache() {
        use crate::models::{FrontendAddressBook, FrontendContact, FrontendUserProfile};
        use chrono::Utc;
        use human_money_core::app_service::AppService;

        let temp_guard = crate::services::fs_helpers::TempDirGuard(
            crate::test_support::temp_test_dir("contacts_cache"),
        );
        let service = AppService::new(&temp_guard.0).unwrap();

        let state_raw = AppState::new(service);
        let init_err = state_raw
            .get_cached_contacts()
            .expect_err("uninitialized contacts cache must fail closed");
        assert!(
            init_err
                .to_string()
                .contains("Contacts cache not initialized"),
            "unexpected error: {}",
            init_err
        );

        let mut book = FrontendAddressBook::default();
        book.contacts.insert(
            "did:key:zara".to_string(),
            FrontendContact {
                did: "did:key:zara".to_string(),
                profile: FrontendUserProfile {
                    id: Some("did:key:zara".to_string()),
                    first_name: Some("Zara".to_string()),
                    last_name: Some("Last".to_string()),
                    ..Default::default()
                },
                tags: vec![],
                added_at: Utc::now().to_rfc3339(),
                notes: None,
                trust_level: None,
                desired_hops: None,
                has_peer_list: false,
                peer_list_updated_at: None,
                is_mutual_contact: false,
                syncs: vec![],
                group_id: None,
                account_label: None,
                group_name: None,
            },
        );
        book.contacts.insert(
            "did:key:alice".to_string(),
            FrontendContact {
                did: "did:key:alice".to_string(),
                profile: FrontendUserProfile {
                    id: Some("did:key:alice".to_string()),
                    first_name: Some("alice".to_string()),
                    last_name: Some("First".to_string()),
                    ..Default::default()
                },
                tags: vec![],
                added_at: Utc::now().to_rfc3339(),
                notes: None,
                trust_level: None,
                desired_hops: None,
                has_peer_list: false,
                peer_list_updated_at: None,
                is_mutual_contact: false,
                syncs: vec![],
                group_id: None,
                account_label: None,
                group_name: None,
            },
        );

        state_raw.set_cached_contacts(Some(book));

        let cached_map = state_raw
            .cache_contacts()
            .expect("cached address book must be present");
        assert_eq!(cached_map.contacts.len(), 2);

        let contacts = state_raw
            .get_cached_contacts()
            .expect("cached contacts list must resolve");
        assert_eq!(contacts.len(), 2);
        assert_eq!(contacts[0].did, "did:key:alice");
        assert_eq!(contacts[0].profile.first_name.as_deref(), Some("alice"));
        assert_eq!(contacts[1].did, "did:key:zara");
        assert_eq!(contacts[1].profile.first_name.as_deref(), Some("Zara"));
    }

    #[test]
    fn test_save_contact_merges_syncs_and_auto_activates_friend_sync() {
        use crate::models::{FrontendContact, FrontendSyncDescriptor, FrontendUserProfile};
        use chrono::Utc;

        let temp_guard = crate::services::fs_helpers::TempDirGuard(
            crate::test_support::temp_test_dir("humoco_contacts_save"),
        );
        let temp_dir = &temp_guard.0;
        let password = "test-password-123";
        let alice_service = crate::test_support::setup_test_app(
            &temp_dir.join("alice"),
            "Test Alice",
            crate::test_support::ALICE_PHRASE,
            password,
        );
        let bob_service = crate::test_support::setup_test_app(
            &temp_dir.join("bob"),
            "Test Bob",
            crate::test_support::BOB_PHRASE,
            password,
        );
        let bob_did = bob_service
            .with_wallet(|w| w.get_user_id().to_string())
            .unwrap();

        let state = crate::test_support::create_test_state(alice_service);
        let mut service = state.service.lock().unwrap();

        let did = &bob_did;
        let sync1 = FrontendSyncDescriptor {
            read_url: "https://alice-drop.com/sync.php".to_string(),
            write_url: "https://alice-drop.com/sync.php".to_string(),
            drop_pub: crate::test_support::test_ed25519_pub_hex(0x11),
            slot_id: None,
            last_seen_at: None,
            last_error_at: None,
            fail_count: 0,
            status: "unverified".to_string(),
            last_probed_at: None,
            ..Default::default()
        };

        // 1. Initial contact with sync1
        let initial_contact = FrontendContact {
            did: did.to_string(),
            profile: FrontendUserProfile {
                id: Some(did.to_string()),
                first_name: Some("Alice".to_string()),
                ..Default::default()
            },
            tags: vec![],
            added_at: Utc::now().to_rfc3339(),
            notes: None,
            trust_level: Some(2),
            desired_hops: Some(2),
            has_peer_list: false,
            peer_list_updated_at: None,
            is_mutual_contact: false,
            syncs: vec![sync1.clone()],
            group_id: None,
            account_label: None,
            group_name: None,
        };

        state
            .save_contact(&mut service, initial_contact, Some(password))
            .unwrap();

        // Check security policy: saving contact does not blindly auto-activate unverified syncs
        let policy = state
            .load_security_policy(&mut service, Some(password))
            .unwrap();
        assert_eq!(policy.market_selected_syncs.len(), 0);

        // 2. Overwrite contact with EMPTY drops (user deleted drop)
        let updated_contact = FrontendContact {
            did: did.to_string(),
            profile: FrontendUserProfile {
                id: Some(did.to_string()),
                first_name: Some("Alice Renamed".to_string()),
                ..Default::default()
            },
            tags: vec![],
            added_at: String::new(),
            notes: Some("Friend note".to_string()),
            trust_level: Some(2),
            desired_hops: Some(2),
            has_peer_list: false,
            peer_list_updated_at: None,
            is_mutual_contact: false,
            syncs: vec![], // Empty!
            group_id: None,
            account_label: None,
            group_name: None,
        };

        state
            .save_contact(&mut service, updated_contact, Some(password))
            .unwrap();

        // 3. Verify drops were deleted authoritatively and not resurrected
        let loaded_contacts = state.load_contacts(&mut service, Some(password)).unwrap();
        let alice = loaded_contacts
            .iter()
            .find(|c| c.did == *did)
            .expect("Alice should exist");
        assert_eq!(alice.profile.first_name, Some("Alice Renamed".to_string()));
        assert_eq!(alice.notes.as_deref(), Some("Friend note"));
        assert_eq!(alice.trust_level, Some(2));
        assert_eq!(
            alice.syncs.len(),
            0,
            "Sync endpoints must be deleted when saving with empty syncs"
        );
    }

    #[test]
    fn s11_f2_validate_contact_sync_descriptors_rules() {
        use crate::models::{FrontendSyncDescriptor, FrontendSyncReplacementTarget};
        use crate::services::sync_endpoints::validate_contact_sync_descriptors;
        use crate::test_support::test_ed25519_pub_hex;

        let unprobed = FrontendSyncDescriptor {
            write_url: "https://sync.example.com/sync.php".to_string(),
            read_url: String::new(),
            drop_pub: String::new(),
            slot_id: None,
            ..Default::default()
        };
        validate_contact_sync_descriptors(&[unprobed])
            .expect("unprobed write_url-only descriptor must pass");

        let read_only = FrontendSyncDescriptor {
            write_url: String::new(),
            read_url: "https://sync.example.com/d".to_string(),
            drop_pub: String::new(),
            slot_id: None,
            ..Default::default()
        };
        validate_contact_sync_descriptors(&[read_only])
            .expect("read_url-only descriptor must pass");

        let empty_both = FrontendSyncDescriptor::default();
        let err_empty = validate_contact_sync_descriptors(&[empty_both])
            .expect_err("empty descriptor must fail");
        assert!(
            err_empty.message.contains("writeUrl or readUrl"),
            "unexpected error for empty descriptor: {}",
            err_empty.message
        );

        let query_read = FrontendSyncDescriptor {
            write_url: "https://sync.example.com/sync.php".to_string(),
            read_url: "https://sync.example.com/data?leak=1".to_string(),
            ..Default::default()
        };
        let err_query = validate_contact_sync_descriptors(&[query_read])
            .expect_err("readUrl with query must fail");
        assert!(
            err_query
                .message
                .contains("must not contain a query string"),
            "unexpected error for query readUrl: {}",
            err_query.message
        );

        let ssrf_write = FrontendSyncDescriptor {
            write_url: "http://169.254.169.254/latest/meta-data".to_string(),
            ..Default::default()
        };
        let err_ssrf =
            validate_contact_sync_descriptors(&[ssrf_write]).expect_err("SSRF writeUrl must fail");
        assert!(
            err_ssrf
                .message
                .contains("blocked internal/private address"),
            "unexpected error for SSRF writeUrl: {}",
            err_ssrf.message
        );

        let bad_pub = FrontendSyncDescriptor {
            write_url: "https://sync.example.com/sync.php".to_string(),
            drop_pub: "not-hex".to_string(),
            ..Default::default()
        };
        let err_bad_pub =
            validate_contact_sync_descriptors(&[bad_pub]).expect_err("non-hex dropPub must fail");
        assert!(
            err_bad_pub.message.contains("Invalid sync dropPub"),
            "unexpected error for non-hex dropPub: {}",
            err_bad_pub.message
        );

        let weak_pub = FrontendSyncDescriptor {
            write_url: "https://sync.example.com/sync.php".to_string(),
            drop_pub: "00".repeat(32),
            ..Default::default()
        };
        let err_weak = validate_contact_sync_descriptors(&[weak_pub])
            .expect_err("weak small-order dropPub must fail");
        assert!(
            err_weak.message.contains("weak small-order point"),
            "unexpected error for weak dropPub: {}",
            err_weak.message
        );

        let bad_slot = FrontendSyncDescriptor {
            write_url: "https://sync.example.com/sync.php".to_string(),
            slot_id: Some("bad slot with spaces".to_string()),
            ..Default::default()
        };
        let err_slot =
            validate_contact_sync_descriptors(&[bad_slot]).expect_err("invalid slotId must fail");
        assert!(
            err_slot.message.contains("Invalid sync slotId"),
            "unexpected error for invalid slotId: {}",
            err_slot.message
        );

        let bad_rep = FrontendSyncDescriptor {
            write_url: "https://sync.example.com/sync.php".to_string(),
            replacement: Some(FrontendSyncReplacementTarget {
                write_url: "ftp://bad.example.com/sync.php".to_string(),
                read_url: "https://new.example.com/data".to_string(),
                drop_pub: test_ed25519_pub_hex(0x11),
            }),
            ..Default::default()
        };
        let err_rep = validate_contact_sync_descriptors(&[bad_rep])
            .expect_err("ftp replacement writeUrl must fail");
        assert!(
            err_rep.message.contains("must use HTTPS"),
            "unexpected error for ftp replacement: {}",
            err_rep.message
        );
    }

    #[test]
    fn test_save_contact_did_validation_and_normalization() {
        let bob_guard = crate::services::fs_helpers::TempDirGuard(
            crate::test_support::temp_test_dir("contacts_did_norm"),
        );
        let bob_service = crate::test_support::setup_test_app(
            &bob_guard.0,
            "Test Bob",
            crate::test_support::BOB_PHRASE,
            "pw-did-norm",
        );
        let bob_did = bob_service
            .with_wallet(|w| w.get_user_id().to_string())
            .unwrap();

        let padded = format!("  {}  ", bob_did);
        let parsed = human_money_core::ValidatedUserId::parse(&padded)
            .expect("padded valid DID must normalize cleanly");
        assert_eq!(parsed.as_str(), bob_did);

        let err_empty = human_money_core::ValidatedUserId::parse("   ")
            .expect_err("blank DID must be rejected");
        assert!(matches!(
            err_empty,
            human_money_core::crypto::GetPubkeyError::InvalidDidFormat
        ));

        let err_ws = human_money_core::ValidatedUserId::parse("did:key:bad space")
            .expect_err("DID with internal whitespace must be rejected");
        assert!(matches!(
            err_ws,
            human_money_core::crypto::GetPubkeyError::UnexpectedWhitespace
        ));
    }

    #[test]
    fn test_delete_contact_removes_saved_entry() {
        use crate::models::{FrontendContact, FrontendUserProfile};
        use chrono::Utc;

        let temp_guard = crate::services::fs_helpers::TempDirGuard(
            crate::test_support::temp_test_dir("contacts_delete"),
        );
        let temp_dir = &temp_guard.0;
        let password = "pw-contacts-delete";
        let alice_service = crate::test_support::setup_test_app(
            &temp_dir.join("alice"),
            "Alice",
            crate::test_support::ALICE_PHRASE,
            password,
        );
        let bob_service = crate::test_support::setup_test_app(
            &temp_dir.join("bob"),
            "Bob",
            crate::test_support::BOB_PHRASE,
            password,
        );
        let bob_did = bob_service
            .with_wallet(|w| w.get_user_id().to_string())
            .unwrap();

        let state = crate::test_support::create_test_state(alice_service);
        let mut service = state.service.lock().unwrap();
        let contact = FrontendContact {
            did: bob_did.clone(),
            profile: FrontendUserProfile {
                id: Some(bob_did.clone()),
                first_name: Some("Bob".to_string()),
                ..Default::default()
            },
            tags: vec![],
            added_at: Utc::now().to_rfc3339(),
            notes: None,
            trust_level: Some(1),
            desired_hops: None,
            has_peer_list: false,
            peer_list_updated_at: None,
            is_mutual_contact: false,
            syncs: vec![],
            group_id: None,
            account_label: None,
            group_name: None,
        };

        state
            .save_contact_with_options(&mut service, contact, Some(password), false)
            .unwrap();
        assert_eq!(
            state
                .load_contacts(&mut service, Some(password))
                .unwrap()
                .len(),
            1
        );

        state
            .delete_contact_with_options(&mut service, &bob_did, Some(password), false)
            .unwrap();
        let after_delete = state.load_contacts(&mut service, Some(password)).unwrap();
        assert!(
            after_delete.iter().all(|c| c.did != bob_did),
            "deleted contact {} must no longer appear in load_contacts",
            bob_did
        );
    }

    fn synthetic_did(seed: u8) -> String {
        let sk = ed25519_dalek::SigningKey::from_bytes(&[seed; 32]);
        let pk = sk.verifying_key();
        let mut buf = Vec::with_capacity(34);
        buf.extend_from_slice(&[0xed, 0x01]);
        buf.extend_from_slice(pk.as_bytes());
        format!("did:key:z{}", bs58::encode(buf).into_string())
    }

    fn make_simple_contact(
        did: &str,
        first_name: &str,
        last_name: &str,
        trust_level: Option<u8>,
    ) -> crate::models::FrontendContact {
        crate::models::FrontendContact {
            did: did.to_string(),
            profile: crate::models::FrontendUserProfile {
                id: Some(did.to_string()),
                first_name: Some(first_name.to_string()),
                last_name: if last_name.is_empty() {
                    None
                } else {
                    Some(last_name.to_string())
                },
                ..Default::default()
            },
            tags: vec![],
            added_at: chrono::Utc::now().to_rfc3339(),
            notes: None,
            trust_level,
            desired_hops: None,
            has_peer_list: false,
            peer_list_updated_at: None,
            is_mutual_contact: false,
            syncs: vec![],
            group_id: None,
            account_label: None,
            group_name: None,
        }
    }

    #[test]
    fn test_address_book_deserializes_legacy_v0131_without_group_fields() {
        let did = synthetic_did(0x10);
        let legacy_json = format!(
            r#"{{"contacts":{{"{did}":{{"did":"{did}","profile":{{"firstName":"Bob"}},"tags":[],"addedAt":"2026-01-01T00:00:00Z","notes":null}}}}}}"#
        );
        let parsed: crate::models::FrontendAddressBook =
            serde_json::from_str(&legacy_json).unwrap();
        assert!(parsed.contact_groups.is_empty());
        let c = parsed.contacts.get(&did).unwrap();
        assert_eq!(c.group_id, None);
        assert_eq!(c.account_label, None);
        assert_eq!(c.group_name, None);
    }

    #[test]
    fn test_link_merge_groups_rename_and_singleton_pruning() {
        let temp_guard = crate::services::fs_helpers::TempDirGuard(
            crate::test_support::temp_test_dir("contacts_grouping_merge"),
        );
        let password = "pw-contacts-group";
        let alice_service = crate::test_support::setup_test_app(
            &temp_guard.0.join("alice"),
            "Alice",
            crate::test_support::ALICE_PHRASE,
            password,
        );
        let state = crate::test_support::create_test_state(alice_service);
        let mut service = state.service.lock().unwrap();

        let (d1, d2, d3, d4) = (
            synthetic_did(0x21),
            synthetic_did(0x22),
            synthetic_did(0x23),
            synthetic_did(0x24),
        );
        for (d, f, l, tr) in [
            (&d1, "Bob", "Muster", Some(3)),
            (&d2, "Bob", "Tresor", Some(0)),
            (&d3, "Bäckerei", "Müller", Some(2)),
            (&d4, "Bob", "Laden", Some(1)),
        ] {
            state
                .save_contact(&mut service, make_simple_contact(d, f, l, tr), Some(password))
                .unwrap();
        }

        let gid1 = state
            .link_contacts_to_group(
                &mut service,
                &d2,
                &d1,
                None,
                Some("Tresor"),
                Some("Handy"),
                false,
                Some(password),
            )
            .unwrap();
        let raw_book: crate::models::FrontendAddressBook = crate::state::load_store_or_default(
            &mut service,
            crate::state::STORE_ADDRESS_BOOK,
            Some(password),
        )
        .unwrap();
        assert_eq!(
            raw_book.contact_groups.get(&gid1).map(String::as_str),
            Some("Bob Muster")
        );
        assert!(raw_book.contacts.values().all(|c| c.group_name.is_none()));

        let gid2 = state
            .link_contacts_to_group(
                &mut service,
                &d4,
                &d3,
                Some("Bäckerei"),
                Some("Laden"),
                None,
                false,
                Some(password),
            )
            .unwrap();
        let merged_gid = state
            .link_contacts_to_group(
                &mut service,
                &d1,
                &d3,
                Some("Bob & Bäckerei"),
                None,
                None,
                true,
                Some(password),
            )
            .unwrap();
        assert_eq!(merged_gid, gid2);

        state
            .rename_contact_group(&mut service, &gid2, "Familie Bob", Some(password))
            .unwrap();
        let loaded = state.load_contacts(&mut service, Some(password)).unwrap();
        assert!(loaded
            .iter()
            .all(|c| c.group_id.as_deref() == Some(gid2.as_str())
                && c.group_name.as_deref() == Some("Familie Bob")));

        for d in [&d4, &d3, &d2] {
            state
                .unlink_contact_from_group(&mut service, d, Some(password))
                .unwrap();
        }
        let pruned_book: crate::models::FrontendAddressBook = crate::state::load_store_or_default(
            &mut service,
            crate::state::STORE_ADDRESS_BOOK,
            Some(password),
        )
        .unwrap();
        assert!(pruned_book.contact_groups.is_empty());
        assert!(pruned_book.contacts.values().all(|c| c.group_id.is_none()));
        assert_eq!(
            pruned_book
                .contacts
                .get(&d1)
                .unwrap()
                .account_label
                .as_deref(),
            Some("Handy")
        );
    }

    #[test]
    fn test_save_contact_preserves_group_and_clears_explicit_empty_label() {
        let temp_guard = crate::services::fs_helpers::TempDirGuard(
            crate::test_support::temp_test_dir("contacts_grouping_preserve"),
        );
        let password = "pw-contacts-preserve";
        let alice_service = crate::test_support::setup_test_app(
            &temp_guard.0.join("alice"),
            "Alice",
            crate::test_support::ALICE_PHRASE,
            password,
        );
        let state = crate::test_support::create_test_state(alice_service);
        let mut service = state.service.lock().unwrap();

        let (d1, d2) = (synthetic_did(0x25), synthetic_did(0x26));
        state
            .save_contact(
                &mut service,
                make_simple_contact(&d1, "Bob", "Handy", Some(3)),
                Some(password),
            )
            .unwrap();
        state
            .save_contact(
                &mut service,
                make_simple_contact(&d2, "Bob", "Tresor", Some(0)),
                Some(password),
            )
            .unwrap();
        let gid = state
            .link_contacts_to_group(
                &mut service,
                &d2,
                &d1,
                Some("Bob Muster"),
                Some("Tresor"),
                Some("Handy"),
                false,
                Some(password),
            )
            .unwrap();

        let mut edited = make_simple_contact(&d2, "Bob", "Tresor Neu", Some(0));
        edited.account_label = None;
        state
            .save_contact(&mut service, edited, Some(password))
            .unwrap();
        let after_edit = state.load_contacts(&mut service, Some(password)).unwrap();
        let d2_loaded = after_edit.iter().find(|c| c.did == d2).unwrap();
        assert_eq!(d2_loaded.group_id.as_deref(), Some(gid.as_str()));
        assert_eq!(d2_loaded.account_label.as_deref(), Some("Tresor"));

        let mut cleared = make_simple_contact(&d2, "Bob", "Tresor Neu", Some(0));
        cleared.account_label = Some(String::new());
        state
            .save_contact(&mut service, cleared, Some(password))
            .unwrap();
        let after_clear = state.load_contacts(&mut service, Some(password)).unwrap();
        let d2_cleared = after_clear.iter().find(|c| c.did == d2).unwrap();
        assert_eq!(d2_cleared.group_id.as_deref(), Some(gid.as_str()));
        assert_eq!(d2_cleared.account_label, None);
    }

    #[test]
    fn test_link_contacts_copies_trust_only_when_explicit_and_source_unrated() {
        let temp_guard = crate::services::fs_helpers::TempDirGuard(
            crate::test_support::temp_test_dir("contacts_group_trust_copy"),
        );
        let password = "pw-contacts-trust";
        let alice_service = crate::test_support::setup_test_app(
            &temp_guard.0.join("alice"),
            "Alice",
            crate::test_support::ALICE_PHRASE,
            password,
        );
        let state = crate::test_support::create_test_state(alice_service);
        let mut service = state.service.lock().unwrap();

        let target = synthetic_did(0x31);
        let unrated = synthetic_did(0x32);
        let rated_low = synthetic_did(0x33);
        state
            .save_contact(
                &mut service,
                make_simple_contact(&target, "Bob", "Handy", Some(3)),
                Some(password),
            )
            .unwrap();
        state
            .save_contact(
                &mut service,
                make_simple_contact(&unrated, "Bob", "Tresor", Some(0)),
                Some(password),
            )
            .unwrap();
        state
            .save_contact(
                &mut service,
                make_simple_contact(&rated_low, "Bob", "Laden", Some(1)),
                Some(password),
            )
            .unwrap();

        // Explicit copy onto unrated contact promotes it to target's trust level 3.
        state
            .link_contacts_to_group(
                &mut service,
                &unrated,
                &target,
                None,
                Some("Tresor"),
                Some("Handy"),
                true,
                Some(password),
            )
            .unwrap();
        // Existing trust level 1 must NEVER be silently overwritten even when flag is true.
        state
            .link_contacts_to_group(
                &mut service,
                &rated_low,
                &target,
                None,
                Some("Laden"),
                None,
                true,
                Some(password),
            )
            .unwrap();

        let loaded = state.load_contacts(&mut service, Some(password)).unwrap();
        assert_eq!(
            loaded.iter().find(|c| c.did == unrated).unwrap().trust_level,
            Some(3)
        );
        assert_eq!(
            loaded
                .iter()
                .find(|c| c.did == rated_low)
                .unwrap()
                .trust_level,
            Some(1)
        );
    }

    #[test]
    fn test_link_contacts_does_not_copy_trust_when_source_is_already_grouped() {
        let temp_guard = crate::services::fs_helpers::TempDirGuard(
            crate::test_support::temp_test_dir("contacts_group_src_grouped_trust"),
        );
        let password = "pw-contacts-src-grouped";
        let alice_service = crate::test_support::setup_test_app(
            &temp_guard.0.join("alice"),
            "Alice",
            crate::test_support::ALICE_PHRASE,
            password,
        );
        let state = crate::test_support::create_test_state(alice_service);
        let mut service = state.service.lock().unwrap();

        let g1_unrated = synthetic_did(0x34);
        let g1_peer = synthetic_did(0x35);
        let rated_target = synthetic_did(0x36);
        for (d, f, tr) in [
            (&g1_unrated, "Bob", Some(0)),
            (&g1_peer, "Bob", Some(0)),
            (&rated_target, "Anna", Some(3)),
        ] {
            state
                .save_contact(
                    &mut service,
                    make_simple_contact(d, f, "", tr),
                    Some(password),
                )
                .unwrap();
        }
        state
            .link_contacts_to_group(
                &mut service,
                &g1_unrated,
                &g1_peer,
                Some("Bob Gruppe"),
                None,
                None,
                false,
                Some(password),
            )
            .unwrap();

        // Even with copy_trust_from_target=true, an already-grouped source must not silently inherit target's trust.
        state
            .link_contacts_to_group(
                &mut service,
                &g1_unrated,
                &rated_target,
                None,
                None,
                None,
                true,
                Some(password),
            )
            .unwrap();

        let loaded = state.load_contacts(&mut service, Some(password)).unwrap();
        assert_eq!(
            loaded
                .iter()
                .find(|c| c.did == g1_unrated)
                .unwrap()
                .trust_level,
            Some(0)
        );
    }

    #[test]
    fn test_format_contact_display_name_in_book_handles_fallback_and_duplicates() {
        let d1 = synthetic_did(0x41);
        let d2 = synthetic_did(0x42);
        let d3 = synthetic_did(0x43);
        let mut c1 = make_simple_contact(&d1, "Bob", "Muster", Some(3));
        c1.group_id = Some("g".into());
        c1.account_label = Some("Handy".into());
        c1.added_at = "2026-01-01T00:00:00Z".into();

        let mut c2 = make_simple_contact(&d2, "Bob", "Muster", Some(2));
        c2.group_id = Some("g".into());
        c2.added_at = "2026-01-02T00:00:00Z".into();

        let mut c3 = make_simple_contact(&d3, "Bäckerei", "Müller", Some(1));
        c3.group_id = Some("g".into());
        c3.added_at = "2026-01-03T00:00:00Z".into();

        let mut contacts = std::collections::HashMap::new();
        contacts.insert(d1.clone(), c1.clone());
        contacts.insert(d2.clone(), c2.clone());
        contacts.insert(d3.clone(), c3.clone());
        let mut contact_groups = std::collections::HashMap::new();
        contact_groups.insert("g".into(), "Bob Muster".into());
        let book = crate::models::FrontendAddressBook {
            contacts,
            contact_groups,
        };

        assert_eq!(
            crate::state::format_contact_display_name_in_book(&book, &c1).as_deref(),
            Some("Bob Muster · Handy")
        );
        assert_eq!(
            crate::state::format_contact_display_name_in_book(&book, &c3).as_deref(),
            Some("Bob Muster · Bäckerei Müller")
        );
        let tail = &d2[d2.len() - 4..];
        assert_eq!(
            crate::state::format_contact_display_name_in_book(&book, &c2).as_deref(),
            Some(format!("Bob Muster · …{}", tail).as_str())
        );
    }
}
