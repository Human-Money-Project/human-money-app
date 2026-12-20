use ed25519_dalek::SigningKey;
use human_money_core::crypto::create_user_id;
use humoco_market::{
    compute_post_tag16, decode_open_token_b64, decode_post_box_entry, decode_post_slot,
    decode_slot_id_b64, derive_personal_post_ticket, derive_post_box_key,
    derive_post_shared_secret, encode_open_token_b64, encode_post_box_entry, encode_post_inbox,
    encode_slot_id_b64, extract_card_post_open_token, hash_post_ticket_16, seal_post_box,
    sign_sd_card, try_open_post_box, validate_message_thread_reply, validate_message_thread_start,
    validate_post_delivery_receipt, validate_sd_card, validate_wot_handshake_assertion,
    verify_post_envelope_signature, CardItem, CardPayloadInput, DropDescriptor, MarketError,
    MessageRateTracker, MessageThreadReply, MessageThreadStart, PostDeliveryReceipt, PostEnvelope,
    ThreadContext, WotHandshakeAssertion, MAX_MESSAGE_CHARS, POST_BOX_MAX_TIER_BYTES,
    POST_BOX_TIERS, POST_ENTRY_HEADER_BYTES, POST_SLOT_MAGIC,
};
use proptest::prelude::*;

fn assert_err_variant<T: std::fmt::Debug>(
    res: Result<T, MarketError>,
    variant_name: &str,
    expected_substr: &str,
    extract: impl FnOnce(&MarketError) -> Option<&str>,
) {
    match res {
        Err(ref err) => match extract(err) {
            Some(msg) => assert!(
                msg.contains(expected_substr),
                "Expected MarketError::{} containing {:?}, got {:?}: {:?}",
                variant_name,
                expected_substr,
                err,
                msg
            ),
            None => panic!(
                "Expected MarketError::{}({:?}), got different variant {:?}",
                variant_name, expected_substr, err
            ),
        },
        Ok(val) => panic!(
            "Expected Err(MarketError::{}({:?})), got Ok({:?})",
            variant_name, expected_substr, val
        ),
    }
}

fn assert_validation_err<T: std::fmt::Debug>(res: Result<T, MarketError>, expected_substr: &str) {
    assert_err_variant(res, "Validation", expected_substr, |e| match e {
        MarketError::Validation(msg) => Some(msg.as_str()),
        _ => None,
    });
}

fn assert_slot_err<T: std::fmt::Debug>(res: Result<T, MarketError>, expected_substr: &str) {
    assert_err_variant(res, "Slot", expected_substr, |e| match e {
        MarketError::Slot(msg) => Some(msg.as_str()),
        _ => None,
    });
}

fn assert_crypto_err<T: std::fmt::Debug>(res: Result<T, MarketError>, expected_substr: &str) {
    assert_err_variant(res, "Crypto", expected_substr, |e| match e {
        MarketError::Crypto(msg) => Some(msg.as_str()),
        _ => None,
    });
}

fn assert_payload_too_large_err<T: std::fmt::Debug>(
    res: Result<T, MarketError>,
    expected_substr: &str,
) {
    assert_err_variant(res, "PayloadTooLarge", expected_substr, |e| match e {
        MarketError::PayloadTooLarge(msg) => Some(msg.as_str()),
        _ => None,
    });
}

fn assert_unknown_field_err<T: std::fmt::Debug>(
    res: Result<T, serde_json::Error>,
    field_name: &str,
) {
    let err = res.expect_err("expected serde_json::from_str to reject unknown field");
    let msg = err.to_string();
    let expected = format!("unknown field `{}`", field_name);
    assert!(
        msg.contains(&expected),
        "Expected serde_json unknown field error for {:?}, got {:?}",
        field_name,
        msg
    );
}

fn make_key(seed_byte: u8) -> SigningKey {
    SigningKey::from_bytes(&[seed_byte; 32])
}

#[test]
fn test_direct_crypto_derivations_and_constants() {
    let alice_sk = make_key(1);
    let bob_sk = make_key(2);
    let bob_vk = bob_sk.verifying_key();
    let alice_vk = alice_sk.verifying_key();

    // Symmetry: X25519(x(a), x(B)) == X25519(x(b), x(A))
    let shared_ab = derive_post_shared_secret(&alice_sk, &bob_vk).unwrap();
    let shared_ba = derive_post_shared_secret(&bob_sk, &alice_vk).unwrap();
    assert_eq!(shared_ab, shared_ba);
    assert_ne!(shared_ab, [0u8; 32]);

    let eph = [3u8; 32];
    let rec = [4u8; 32];
    let nonce = [7u8; 24];
    let tag = compute_post_tag16(&shared_ab, &eph, &rec, &nonce);
    assert_ne!(tag, [0u8; 16]);
    assert_ne!(
        tag,
        compute_post_tag16(&shared_ab, &[5u8; 32], &rec, &nonce)
    );

    let k_box = derive_post_box_key(&shared_ab, &eph, &rec, &nonce).unwrap();
    assert_ne!(k_box, [0u8; 32]);
    assert_ne!(
        k_box,
        derive_post_box_key(&shared_ab, &[5u8; 32], &rec, &nonce).unwrap()
    );

    assert_eq!(POST_SLOT_MAGIC, b"HMPOST02");
    assert_eq!(POST_ENTRY_HEADER_BYTES, 76);

    // Ticket & base64url helpers
    let salt1 = [0x11u8; 16];
    let salt2 = [0x22u8; 16];
    let t1 = derive_personal_post_ticket(&alice_sk, &bob_vk, &salt1).unwrap();
    let t2 = derive_personal_post_ticket(&alice_sk, &bob_vk, &salt2).unwrap();
    assert_ne!(t1, t2);
    assert_ne!(hash_post_ticket_16(&t1), hash_post_ticket_16(&t2));

    let tok = [0xABu8; 16];
    let tok_b64 = encode_open_token_b64(&tok);
    assert_eq!(tok_b64.len(), 22);
    assert_eq!(decode_open_token_b64(&tok_b64).unwrap(), tok);
    assert_validation_err(
        decode_open_token_b64("too-short"),
        "open_token must be 22-char unpadded base64url",
    );

    let slot_hex = hex::encode([0xCDu8; 32]);
    let slot_b64 = encode_slot_id_b64(&slot_hex).unwrap();
    assert_eq!(slot_b64.len(), 43);
    assert_eq!(decode_slot_id_b64(&slot_b64).unwrap(), slot_hex);
    assert_validation_err(
        decode_slot_id_b64("short"),
        "slot_id base64url must be 43 chars",
    );
}

fn sample_envelope(
    sender_sk: &SigningKey,
    recipient_vk: &ed25519_dalek::VerifyingKey,
    msg_id: &str,
    byte_len: usize,
) -> PostEnvelope {
    let sender_did = create_user_id(&sender_sk.verifying_key()).unwrap();
    PostEnvelope::new_signed(
        sender_sk,
        sender_did,
        recipient_vk,
        msg_id,
        1_700_000_000,
        vec![DropDescriptor {
            write_url: "https://drop.example.com/write".to_string(),
            read_url: "https://drop.example.com/read".to_string(),
            slot_id: Some("11".repeat(32)),
            drop_pub: hex::encode([7u8; 32]),
        }],
        Some([0x5Au8; 16]),
        vec![42u8; byte_len],
    )
    .unwrap()
}

#[test]
fn test_post_ephemeral_sealing_forwarding_and_tamper_rejection() {
    let alice_sk = make_key(1);
    let alice_vk = alice_sk.verifying_key();
    let alice_did = create_user_id(&alice_vk).unwrap();

    let bob_sk = make_key(2);
    let bob_vk = bob_sk.verifying_key();

    let charlie_sk = make_key(3);
    let charlie_vk = charlie_sk.verifying_key();

    let envelope = sample_envelope(&alice_sk, &bob_vk, "msg-001", 120);

    // Alice seals ephemeral box for Bob; two seals of identical envelope yield distinct ephemeral PKs & ciphertexts
    let entry = seal_post_box(&alice_sk, &bob_vk, &envelope).unwrap();
    let entry_dup = seal_post_box(&alice_sk, &bob_vk, &envelope).unwrap();
    assert_eq!(entry.ciphertext.len(), POST_BOX_TIERS[0]);
    assert_ne!(entry.ephemeral_pk, entry_dup.ephemeral_pk);

    // Bob opens successfully in O(1) without sender lookup
    let opened = try_open_post_box(&bob_sk, &bob_vk, &entry).unwrap();
    assert_eq!(opened, Some(envelope.clone()));

    // Charlie tries to open Bob's box -> tag16 mismatch returns Ok(None) cleanly
    let charlie_opened = try_open_post_box(&charlie_sk, &charlie_vk, &entry).unwrap();
    assert_eq!(charlie_opened, None);

    // (§7.2) Forwarding attack: Bob opens Alice's signed envelope and tries to seal/forward it to Charlie
    let fwd_err = seal_post_box(&alice_sk, &charlie_vk, &envelope);
    assert_crypto_err(fwd_err, "recipient_did binding mismatch");

    // And even if Bob crafts a raw signed envelope for Charlie with Alice's sender_did using Bob's key -> rejected
    let forged = PostEnvelope::new_signed(
        &bob_sk,
        alice_did,
        &charlie_vk,
        "msg-001",
        1_700_000_000,
        vec![],
        None,
        vec![42u8; 32],
    );
    assert!(matches!(forged, Err(MarketError::Identity(_))));

    // Manipulating fields breaks inner signature verification
    for mut tampered in [
        {
            let mut e = envelope.clone();
            e.msg_id.push('x');
            e
        },
        {
            let mut e = envelope.clone();
            e.reply_drops[0].write_url.push('x');
            e
        },
        {
            let mut e = envelope.clone();
            e.reply_open_token_b64 = Some(encode_open_token_b64(&[0x99u8; 16]));
            e
        },
        {
            let mut e = envelope.clone();
            e.container_bytes[0] ^= 0xFF;
            e
        },
    ] {
        let sig_err = verify_post_envelope_signature(&tampered, &bob_vk);
        assert_crypto_err(sig_err, "Invalid inner PostEnvelope sender signature");
        tampered.recipient_did = create_user_id(&charlie_vk).unwrap();
        assert_crypto_err(
            verify_post_envelope_signature(&tampered, &bob_vk),
            "recipient_did binding mismatch",
        );
    }

    // Mutating ephemeral_pk to low-order / all-zero point silently rejects without erroring
    for bad_pk in [[0u8; 32], {
        let mut b = [0u8; 32];
        b[0] = 1;
        b
    }] {
        let mut weak_entry = entry.clone();
        weak_entry.ephemeral_pk = bad_pk;
        assert_eq!(
            try_open_post_box(&bob_sk, &bob_vk, &weak_entry).unwrap(),
            None
        );
    }

    // CardItem::PostOpenToken SD-card roundtrip
    let card = sign_sd_card(
        CardPayloadInput {
            did: create_user_id(&alice_vk).unwrap(),
            v: 1_795_000_000,
            valid_until: 1_895_000_000,
            max_hops: 2,
            ad_count: 0,
            allow_inquiries: true,
            drops: vec![],
        },
        vec![
            (
                CardItem::Name {
                    first_name: Some("Alice".to_string()),
                    last_name: None,
                },
                2,
            ),
            (
                CardItem::PostOpenToken(encode_open_token_b64(&[0x3Cu8; 16])),
                2,
            ),
        ],
        &alice_sk,
    )
    .unwrap();
    validate_sd_card(&card, 4096).unwrap();
    assert_eq!(extract_card_post_open_token(&card), Some([0x3Cu8; 16]));
}

#[test]
fn test_fixed_tier_padding_and_aad_tamper_detection() {
    let alice_sk = make_key(10);
    let bob_sk = make_key(20);
    let bob_vk = bob_sk.verifying_key();

    let env_small = sample_envelope(&alice_sk, &bob_vk, "small", 50);
    let entry_small = seal_post_box(&alice_sk, &bob_vk, &env_small).unwrap();
    assert_eq!(entry_small.ciphertext.len(), 4_096);

    let env_med = sample_envelope(&alice_sk, &bob_vk, "med", 3_000);
    let entry_med = seal_post_box(&alice_sk, &bob_vk, &env_med).unwrap();
    assert_eq!(entry_med.ciphertext.len(), 16_384);

    let env_large = sample_envelope(&alice_sk, &bob_vk, "large", 15_000);
    let entry_large = seal_post_box(&alice_sk, &bob_vk, &env_large).unwrap();
    assert_eq!(entry_large.ciphertext.len(), 65_536);

    let env_xl = sample_envelope(&alice_sk, &bob_vk, "xlarge", 60_000);
    let entry_xl = seal_post_box(&alice_sk, &bob_vk, &env_xl).unwrap();
    assert_eq!(entry_xl.ciphertext.len(), 262_144);

    let env_xxl = sample_envelope(&alice_sk, &bob_vk, "xxlarge", 115_000);
    let entry_xxl = seal_post_box(&alice_sk, &bob_vk, &env_xxl).unwrap();
    assert_eq!(entry_xxl.ciphertext.len(), POST_BOX_MAX_TIER_BYTES);

    let env_too_large = sample_envelope(&alice_sk, &bob_vk, "too_large", 200_000);
    let err = seal_post_box(&alice_sk, &bob_vk, &env_too_large);
    let expected_limit = format!("exceeds maximum post box tier {POST_BOX_MAX_TIER_BYTES}");
    assert_payload_too_large_err(err, &expected_limit);

    let mut tampered_entry = entry_small.clone();
    tampered_entry.ciphertext[100] ^= 0xFF;
    let tamper_res = try_open_post_box(&bob_sk, &bob_vk, &tampered_entry);
    assert_crypto_err(tamper_res, "AEAD authentication failed:");

    let mut nonce_tampered = entry_small.clone();
    nonce_tampered.msg_nonce[0] ^= 0xFF;
    assert_eq!(
        try_open_post_box(&bob_sk, &bob_vk, &nonce_tampered).unwrap(),
        None
    );
}

#[test]
fn test_encode_decode_post_inbox_and_single_entry_roundtrip() {
    let alice_sk = make_key(1);
    let bob_sk = make_key(2);
    let bob_vk = bob_sk.verifying_key();

    let e1 = seal_post_box(
        &alice_sk,
        &bob_vk,
        &sample_envelope(&alice_sk, &bob_vk, "m1", 30),
    )
    .unwrap();
    let e2 = seal_post_box(
        &alice_sk,
        &bob_vk,
        &sample_envelope(&alice_sk, &bob_vk, "m2", 40),
    )
    .unwrap();

    let wire1 = encode_post_box_entry(&e1).unwrap();
    assert_eq!(wire1.len(), 76 + e1.ciphertext.len());
    assert_eq!(decode_post_box_entry(&wire1).unwrap(), e1);

    let inbox_0 = encode_post_inbox(&[]).unwrap();
    assert_eq!(decode_post_slot(&inbox_0).unwrap(), vec![]);

    let inbox_2 = encode_post_inbox(&[e1.clone(), e2.clone()]).unwrap();
    let decoded_2 = decode_post_slot(&inbox_2).unwrap();
    assert_eq!(decoded_2, vec![e1, e2]);
}

#[test]
fn test_decode_post_slot_corruptions() {
    let alice_sk = make_key(1);
    let bob_vk = make_key(2).verifying_key();
    let e1 = seal_post_box(
        &alice_sk,
        &bob_vk,
        &sample_envelope(&alice_sk, &bob_vk, "c1", 20),
    )
    .unwrap();
    let e2 = seal_post_box(
        &alice_sk,
        &bob_vk,
        &sample_envelope(&alice_sk, &bob_vk, "c2", 20),
    )
    .unwrap();

    let valid_slot = encode_post_inbox(&[e1, e2]).unwrap();
    assert_eq!(decode_post_slot(&valid_slot).unwrap().len(), 2);

    assert_slot_err(
        decode_post_slot(&valid_slot[0..8]),
        "Post slot too short: 8 bytes",
    );

    let mut bad_magic = valid_slot.clone();
    bad_magic[0] = b'X';
    assert_slot_err(
        decode_post_slot(&bad_magic),
        "Invalid post slot magic header",
    );

    assert_slot_err(
        decode_post_slot(&valid_slot[0..20]),
        "Truncated post box header at entry 0",
    );

    // Invalid tier length on entry 0 (bytes 82..86 hold u32_be ct_len after 10B slot header + 72B prefix)
    let mut bad_tier = valid_slot.clone();
    bad_tier[82..86].copy_from_slice(&1234u32.to_be_bytes());
    assert_slot_err(
        decode_post_slot(&bad_tier),
        "Invalid post box tier length 1234 at entry 0",
    );

    assert_slot_err(
        decode_post_slot(&valid_slot[..valid_slot.len() - 1]),
        "Truncated ciphertext for entry 1:",
    );

    let mut trailing = valid_slot.clone();
    trailing.push(0xAA);
    assert_slot_err(
        decode_post_slot(&trailing),
        "Trailing unexpected bytes in post slot:",
    );
}

#[test]
fn test_message_thread_models_and_rate_limiting() {
    let ad_context = ThreadContext::Ad {
        ad_id: "0123456789abcdef".to_string(),
        ad_title: "Fresh Bio Honey".to_string(),
    };
    let start_ad = MessageThreadStart {
        thread_id: "thr-123".to_string(),
        context: ad_context,
        text: "Hello! Is this still available for pickup this weekend?".to_string(),
        created_at: 1700000000,
    };
    assert_eq!(validate_message_thread_start(&start_ad), Ok(()));

    let start_skill = MessageThreadStart {
        thread_id: "thr-456".to_string(),
        context: ThreadContext::Skill {
            skill_title: "Honey Maker".to_string(),
        },
        text: "Hi, can you make custom honey?".to_string(),
        created_at: 1700000000,
    };
    assert_eq!(validate_message_thread_start(&start_skill), Ok(()));

    let start_direct = MessageThreadStart {
        thread_id: "thr-789".to_string(),
        context: ThreadContext::Direct,
        text: "Hi, just saying hello!".to_string(),
        created_at: 1700000000,
    };
    assert_eq!(validate_message_thread_start(&start_direct), Ok(()));

    // Empty message
    let mut empty_msg = start_ad.clone();
    empty_msg.text = "   ".to_string();
    assert_validation_err(
        validate_message_thread_start(&empty_msg),
        "text cannot be empty",
    );

    // Text exceeding 500 chars
    let mut long_msg = start_ad.clone();
    long_msg.text = "A".repeat(MAX_MESSAGE_CHARS + 1);
    assert_validation_err(
        validate_message_thread_start(&long_msg),
        "text length 501 exceeds MAX_MESSAGE_CHARS (500)",
    );

    // Exact 500 chars is accepted
    long_msg.text = "A".repeat(MAX_MESSAGE_CHARS);
    assert_eq!(validate_message_thread_start(&long_msg), Ok(()));

    // Control characters in context title rejected
    let mut bad_title = start_skill.clone();
    bad_title.context = ThreadContext::Skill {
        skill_title: "Honey\nSpoof".to_string(),
    };
    assert_validation_err(
        validate_message_thread_start(&bad_title),
        "control characters",
    );

    // Thread reply testing
    let reply_ok = MessageThreadReply {
        thread_id: "thr-123".to_string(),
        msg_id: "msg-2".to_string(),
        text: "Does 4pm work?".to_string(),
        created_at: 1700002000,
    };
    assert_eq!(validate_message_thread_reply(&reply_ok), Ok(()));

    let mut blank_reply = reply_ok.clone();
    blank_reply.text = "   ".to_string();
    assert_validation_err(
        validate_message_thread_reply(&blank_reply),
        "text cannot be empty",
    );

    let mut long_reply = reply_ok.clone();
    long_reply.text = "B".repeat(MAX_MESSAGE_CHARS + 1);
    assert_validation_err(
        validate_message_thread_reply(&long_reply),
        "text length 501 exceeds MAX_MESSAGE_CHARS (500)",
    );

    long_reply.text = "B".repeat(MAX_MESSAGE_CHARS);
    assert_eq!(validate_message_thread_reply(&long_reply), Ok(()));

    // Rate tracker testing (max 3 for testing)
    let mut tracker = MessageRateTracker::new(3);
    let context_key = "ad:0123456789abcdef";

    let sender_1 = "aaaa".repeat(16);
    let sender_2 = "bbbb".repeat(16);
    let sender_3 = "cccc".repeat(16);
    let sender_4 = "dddd".repeat(16);

    assert_eq!(tracker.record_thread(&sender_1, context_key), Ok(()));
    assert_eq!(tracker.open_count(context_key), 1);
    assert!(tracker.has_open_thread(&sender_1, context_key));

    let dup_err = tracker.record_thread(&sender_1, context_key);
    assert_validation_err(
        dup_err,
        "already has an open tracked thread for context ad:0123456789abcdef",
    );

    assert_eq!(tracker.record_thread(&sender_2, context_key), Ok(()));
    assert_eq!(tracker.record_thread(&sender_3, context_key), Ok(()));
    assert_eq!(tracker.open_count(context_key), 3);

    let cap_err = tracker.record_thread(&sender_4, context_key);
    assert_validation_err(
        cap_err,
        "Context ad:0123456789abcdef reached maximum open tracked threads (3)",
    );

    assert!(tracker.resolve_thread(&sender_1, context_key));
    assert_eq!(tracker.open_count(context_key), 2);
    assert!(!tracker.has_open_thread(&sender_1, context_key));

    assert_eq!(tracker.record_thread(&sender_4, context_key), Ok(()));
    assert_eq!(tracker.open_count(context_key), 3);
}

#[test]
fn test_auxiliary_payload_validations() {
    let receipt = PostDeliveryReceipt {
        acknowledged_msg_id: "msg-001".to_string(),
        acknowledged_tag16_hex: hex::encode([5u8; 16]),
        bundle_id: Some("bundle-xyz".to_string()),
        received_at: 1700000000,
    };
    assert_eq!(validate_post_delivery_receipt(&receipt), Ok(()));

    let mut bad_receipt = receipt.clone();
    bad_receipt.acknowledged_tag16_hex = "short".to_string();
    assert_validation_err(
        validate_post_delivery_receipt(&bad_receipt),
        "acknowledged_tag16_hex must be a valid 32-lowercase-hex string",
    );

    let alice_sk = make_key(1);
    let alice_did = create_user_id(&alice_sk.verifying_key()).unwrap();

    let handshake = WotHandshakeAssertion {
        sender_did: alice_did.clone(),
        sender_name: Some("Alice".to_string()),
        proposed_level: 1,
        wot_sync_json: "{\"version\":1}".to_string(),
        reply_requested: true,
        created_at: 1700000000,
    };
    assert_eq!(validate_wot_handshake_assertion(&handshake), Ok(()));

    let mut level0_handshake = handshake.clone();
    level0_handshake.proposed_level = 0; // level 0 stays strictly local
    assert_validation_err(
        validate_wot_handshake_assertion(&level0_handshake),
        "proposed_level must be 1, got 0",
    );

    let mut bad_level = handshake.clone();
    bad_level.proposed_level = 2; // only 1 allowed
    assert_validation_err(
        validate_wot_handshake_assertion(&bad_level),
        "proposed_level must be 1, got 2",
    );

    // sender_name boundaries: 128 chars / 512 UTF-8 bytes allowed; 129 chars rejected
    let mut name_ok_ascii = handshake.clone();
    name_ok_ascii.sender_name = Some("a".repeat(128));
    assert_eq!(validate_wot_handshake_assertion(&name_ok_ascii), Ok(()));

    let mut name_too_many_chars = handshake.clone();
    name_too_many_chars.sender_name = Some("a".repeat(129));
    assert_validation_err(
        validate_wot_handshake_assertion(&name_too_many_chars),
        "sender_name exceeds maximum length",
    );

    let mut name_ok_utf8_512b = handshake.clone();
    name_ok_utf8_512b.sender_name = Some("😀".repeat(128));
    assert_eq!(name_ok_utf8_512b.sender_name.as_ref().unwrap().len(), 512);
    assert_eq!(validate_wot_handshake_assertion(&name_ok_utf8_512b), Ok(()));

    let mut name_too_long_utf8 = handshake.clone();
    name_too_long_utf8.sender_name = Some("😀".repeat(129));
    assert_validation_err(
        validate_wot_handshake_assertion(&name_too_long_utf8),
        "sender_name exceeds maximum length",
    );

    // wot_sync_json boundaries: empty/whitespace rejected; exact 256 KiB allowed; +1 rejected
    let mut empty_wot = handshake.clone();
    empty_wot.wot_sync_json = "   ".to_string();
    assert_validation_err(
        validate_wot_handshake_assertion(&empty_wot),
        "wot_sync_json must be non-empty",
    );

    let mut exact_wot = handshake.clone();
    exact_wot.wot_sync_json = "x".repeat(256 * 1024);
    assert_eq!(validate_wot_handshake_assertion(&exact_wot), Ok(()));

    let mut oversized_wot = handshake.clone();
    oversized_wot.wot_sync_json = "x".repeat(256 * 1024 + 1);
    assert_validation_err(
        validate_wot_handshake_assertion(&oversized_wot),
        "wot_sync_json must be non-empty",
    );

    // ThreadContext context_key tests
    let ad_t = ThreadContext::Ad {
        ad_id: "abcdef0123456789".to_string(),
        ad_title: "Title".to_string(),
    };
    assert_eq!(ad_t.context_key(), "ad:abcdef0123456789");

    let skill_t = ThreadContext::Skill {
        skill_title: "Garden Work".to_string(),
    };
    assert_eq!(skill_t.context_key(), "skill:garden work");

    let direct_t = ThreadContext::Direct;
    assert_eq!(direct_t.context_key(), "direct");
}

// ---------------------------------------------------------------------------
// Proptest Invariants
// ---------------------------------------------------------------------------

proptest! {
    #![proptest_config(ProptestConfig::with_cases(32))]

    #[test]
    fn proptest_decode_post_slot_arbitrary_bytes_no_panic(bytes in prop::collection::vec(any::<u8>(), 0..1024)) {
        let res = decode_post_slot(&bytes);
        if bytes.len() < 10 {
            prop_assert!(
                matches!(&res, Err(MarketError::Slot(msg)) if msg.contains("Post slot too short:")),
                "expected short slot error for len={}, got {:?}",
                bytes.len(),
                res
            );
        } else if &bytes[0..8] != POST_SLOT_MAGIC {
            prop_assert!(
                matches!(&res, Err(MarketError::Slot(msg)) if msg.contains("Invalid post slot magic header")),
                "expected bad magic error, got {:?}",
                res
            );
        } else {
            match res {
                Ok(entries) => {
                    prop_assert!(entries.iter().all(|e| POST_BOX_TIERS.contains(&e.ciphertext.len())));
                }
                Err(MarketError::Slot(_)) => {}
                other => prop_assert!(false, "unexpected error variant on arbitrary post slot: {:?}", other),
            }
        }
    }

    #[test]
    fn proptest_seal_and_open_roundtrip(
        payload_len in 1usize..2000,
        msg_id in "[a-z0-9]{1,16}",
    ) {
        let alice_sk = make_key(5);
        let bob_sk = make_key(6);
        let bob_vk = bob_sk.verifying_key();

        let env = sample_envelope(&alice_sk, &bob_vk, &msg_id, payload_len);
        let entry = seal_post_box(&alice_sk, &bob_vk, &env).unwrap();

        assert!(POST_BOX_TIERS.contains(&entry.ciphertext.len()));

        let opened = try_open_post_box(&bob_sk, &bob_vk, &entry).unwrap();
        prop_assert_eq!(opened, Some(env));
    }
}

#[test]
fn s02_x3_deny_unknown_fields_on_market_and_post_wire_structs() {
    use humoco_market::{Ad, Skill};

    let ok_skill: Skill = serde_json::from_str(r#"{"title":"Repair"}"#).unwrap();
    assert_eq!(ok_skill.title, "Repair");
    assert_unknown_field_err(
        serde_json::from_str::<Skill>(r#"{"title":"Repair","unknownField":true}"#),
        "unknownField",
    );

    let ok_ad: Ad = serde_json::from_str(
        r#"{"id":"0123456789abcdef","kind":"offer","title":"Honey","publishedAt":100,"expiresAt":200}"#,
    )
    .unwrap();
    assert_eq!(ok_ad.id, "0123456789abcdef");
    assert_unknown_field_err(
        serde_json::from_str::<Ad>(
            r#"{"id":"0123456789abcdef","kind":"offer","title":"Honey","publishedAt":100,"expiresAt":200,"extra":1}"#,
        ),
        "extra",
    );

    let ok_drop: DropDescriptor = serde_json::from_str(
        r#"{"write_url":"https://a/w","read_url":"https://a/r","drop_pub":"aa"}"#,
    )
    .unwrap();
    assert_eq!(ok_drop.drop_pub, "aa");
    assert_unknown_field_err(
        serde_json::from_str::<DropDescriptor>(
            r#"{"write_url":"https://a/w","read_url":"https://a/r","drop_pub":"aa","extra":true}"#,
        ),
        "extra",
    );

    let ok_ad_ctx: ThreadContext =
        serde_json::from_str(r#"{"kind":"ad","ad_id":"0123456789abcdef","ad_title":"Honey"}"#)
            .unwrap();
    assert_eq!(ok_ad_ctx.context_key(), "ad:0123456789abcdef");
    assert_unknown_field_err(
        serde_json::from_str::<ThreadContext>(
            r#"{"kind":"ad","ad_id":"0123456789abcdef","ad_title":"Honey","extra":1}"#,
        ),
        "extra",
    );

    let ok_skill_ctx: ThreadContext =
        serde_json::from_str(r#"{"kind":"skill","skill_title":"Baking"}"#).unwrap();
    assert_eq!(ok_skill_ctx.context_key(), "skill:baking");
    assert_unknown_field_err(
        serde_json::from_str::<ThreadContext>(
            r#"{"kind":"skill","skill_title":"Baking","extra":1}"#,
        ),
        "extra",
    );

    let ok_direct_ctx: ThreadContext = serde_json::from_str(r#"{"kind":"direct"}"#).unwrap();
    assert_eq!(ok_direct_ctx.context_key(), "direct");
    assert_unknown_field_err(
        serde_json::from_str::<ThreadContext>(r#"{"kind":"direct","extra":1}"#),
        "extra",
    );

    let ok_start: MessageThreadStart = serde_json::from_str(
        r#"{"thread_id":"t1","context":{"kind":"direct"},"text":"Hi","created_at":100}"#,
    )
    .unwrap();
    assert_eq!(ok_start.thread_id, "t1");
    assert_unknown_field_err(
        serde_json::from_str::<MessageThreadStart>(
            r#"{"thread_id":"t1","context":{"kind":"direct"},"text":"Hi","created_at":100,"decision":"confirm"}"#,
        ),
        "decision",
    );
    assert_unknown_field_err(
        serde_json::from_str::<MessageThreadReply>(
            r#"{"thread_id":"t1","msg_id":"m1","text":"Hi","created_at":100,"payment_uri":"humoco://pay?to=x"}"#,
        ),
        "payment_uri",
    );

    let ok_receipt: PostDeliveryReceipt = serde_json::from_str(
        r#"{"acknowledged_msg_id":"m1","acknowledged_tag16_hex":"00000000000000000000000000000000","received_at":100}"#,
    )
    .unwrap();
    assert_eq!(ok_receipt.acknowledged_msg_id, "m1");
    assert_unknown_field_err(
        serde_json::from_str::<PostDeliveryReceipt>(
            r#"{"acknowledged_msg_id":"m1","acknowledged_tag16_hex":"00000000000000000000000000000000","received_at":100,"extra":1}"#,
        ),
        "extra",
    );

    let ok_handshake: WotHandshakeAssertion = serde_json::from_str(
        r#"{"sender_did":"did:key:z6Mki","proposed_level":1,"wot_sync_json":"{}","reply_requested":true,"created_at":100}"#,
    )
    .unwrap();
    assert_eq!(ok_handshake.proposed_level, 1);
    assert_unknown_field_err(
        serde_json::from_str::<WotHandshakeAssertion>(
            r#"{"sender_did":"did:key:z6Mki","proposed_level":1,"wot_sync_json":"{}","reply_requested":true,"created_at":100,"extra":1}"#,
        ),
        "extra",
    );
}

#[test]
fn test_512kb_tier_seals_340kb_and_fits_max_entry_wire_budget() {
    use humoco_market::{DROP_POST_MAX_BYTES, POST_BOX_MAX_TIER_BYTES, POST_BOX_TIERS};

    let alice_sk = make_key(31);
    let bob_sk = make_key(32);
    let bob_vk = bob_sk.verifying_key();

    let env_340k = sample_envelope(&alice_sk, &bob_vk, "large-340k", 115_000);
    let entry = seal_post_box(&alice_sk, &bob_vk, &env_340k).unwrap();
    assert_eq!(entry.ciphertext.len(), POST_BOX_MAX_TIER_BYTES);
    assert_eq!(entry.ciphertext.len(), POST_BOX_TIERS[4]);

    let opened = try_open_post_box(&bob_sk, &bob_vk, &entry)
        .unwrap()
        .expect("340 KB envelope must decrypt back to original");
    assert_eq!(opened, env_340k);

    let wire = encode_post_box_entry(&entry).unwrap();
    assert!(wire.len() + 10 <= DROP_POST_MAX_BYTES);

    let too_big = sample_envelope(&alice_sk, &bob_vk, "too-big", POST_BOX_MAX_TIER_BYTES);
    let err = seal_post_box(&alice_sk, &bob_vk, &too_big).unwrap_err();
    assert!(matches!(err, MarketError::PayloadTooLarge(_)));
}

#[test]
fn test_post_box_exact_tier0_and_overflow_tier_boundaries_and_inner_len_guard() {
    use chacha20poly1305::aead::{Aead, KeyInit, Payload};
    use chacha20poly1305::{XChaCha20Poly1305, XNonce};
    use human_money_core::services::crypto::dh::ed25519_pub_to_x25519;
    use humoco_market::derive_post_box_key;
    use x25519_dalek::{PublicKey as X25519PublicKey, StaticSecret as X25519StaticSecret};

    let alice_sk = make_key(41);
    let bob_sk = make_key(42);
    let bob_vk = bob_sk.verifying_key();

    // Find byte_len producing envelope JSON == 4076 (4 + 4076 + 16 = 4096 == exact tier 0 capacity, zero random pad!)
    // and byte_len producing envelope JSON == 4077 (must overflow into tier 1 = 16_384).
    let probe = sample_envelope(&alice_sk, &bob_vk, "p", 10);
    let base_json_len = serde_json::to_vec(&probe).unwrap().len();
    let exact_env = humoco_market::PostEnvelope::new_signed(
        &alice_sk,
        create_user_id(&alice_sk.verifying_key()).unwrap(),
        &bob_vk,
        "exact",
        1_700_000_000,
        vec![],
        None,
        vec![0u8; 1950],
    )
    .unwrap();
    let cur_len = serde_json::to_vec(&exact_env).unwrap().len();
    let delta_bytes = (4076isize - cur_len as isize) / 2;
    let exact_raw_len = (1950isize + delta_bytes) as usize;
    let mut env_exact = humoco_market::PostEnvelope::new_signed(
        &alice_sk,
        create_user_id(&alice_sk.verifying_key()).unwrap(),
        &bob_vk,
        "exact",
        1_700_000_000,
        vec![],
        None,
        vec![0u8; exact_raw_len],
    )
    .unwrap();
    // Adjust msg_id length by 1 byte if JSON len was odd
    while serde_json::to_vec(&env_exact).unwrap().len() < 4076 {
        let mut id = env_exact.msg_id.clone();
        id.push('a');
        env_exact = humoco_market::PostEnvelope::new_signed(
            &alice_sk,
            create_user_id(&alice_sk.verifying_key()).unwrap(),
            &bob_vk,
            id,
            1_700_000_000,
            vec![],
            None,
            vec![0u8; exact_raw_len],
        )
        .unwrap();
    }
    while serde_json::to_vec(&env_exact).unwrap().len() > 4076 {
        let shrunk = env_exact.container_bytes.len() - 1;
        env_exact = humoco_market::PostEnvelope::new_signed(
            &alice_sk,
            create_user_id(&alice_sk.verifying_key()).unwrap(),
            &bob_vk,
            "exact",
            1_700_000_000,
            vec![],
            None,
            vec![0u8; shrunk],
        )
        .unwrap();
    }
    assert_eq!(serde_json::to_vec(&env_exact).unwrap().len(), 4076);
    let _ = base_json_len;

    let entry_exact = seal_post_box(&alice_sk, &bob_vk, &env_exact).unwrap();
    assert_eq!(entry_exact.ciphertext.len(), 4_096);
    assert_eq!(
        try_open_post_box(&bob_sk, &bob_vk, &entry_exact).unwrap(),
        Some(env_exact.clone())
    );

    let mut id_over = env_exact.msg_id.clone();
    id_over.push('z');
    let env_over = humoco_market::PostEnvelope::new_signed(
        &alice_sk,
        create_user_id(&alice_sk.verifying_key()).unwrap(),
        &bob_vk,
        id_over,
        1_700_000_000,
        vec![],
        None,
        env_exact.container_bytes.clone(),
    )
    .unwrap();
    assert_eq!(serde_json::to_vec(&env_over).unwrap().len(), 4077);
    let entry_over = seal_post_box(&alice_sk, &bob_vk, &env_over).unwrap();
    assert_eq!(entry_over.ciphertext.len(), 16_384);

    // Crafted AEAD box whose inner_len exceeds decrypted length (4080) MUST return MarketError::Slot
    let eph_sk = X25519StaticSecret::from([9u8; 32]);
    let eph_pk = *X25519PublicKey::from(&eph_sk).as_bytes();
    let rec_x = ed25519_pub_to_x25519(&bob_vk);
    let shared = *eph_sk.diffie_hellman(&rec_x).as_bytes();
    let msg_nonce = [8u8; 24];
    let tag16 = compute_post_tag16(&shared, &eph_pk, rec_x.as_bytes(), &msg_nonce);
    let k_box = derive_post_box_key(&shared, &eph_pk, rec_x.as_bytes(), &msg_nonce).unwrap();
    let mut plain = vec![0u8; 4_080];
    plain[..4].copy_from_slice(&4081u32.to_be_bytes());
    let mut aad = [0u8; 48];
    aad[..32].copy_from_slice(&eph_pk);
    aad[32..].copy_from_slice(&tag16);
    let ct = XChaCha20Poly1305::new_from_slice(&k_box)
        .unwrap()
        .encrypt(
            XNonce::from_slice(&msg_nonce),
            Payload {
                msg: &plain,
                aad: &aad,
            },
        )
        .unwrap();
    let bogus_len_entry = humoco_market::PostBoxEntry {
        ephemeral_pk: eph_pk,
        msg_nonce,
        tag16,
        ciphertext: ct,
    };
    assert_slot_err(
        try_open_post_box(&bob_sk, &bob_vk, &bogus_len_entry),
        "Invalid inner envelope length 4081",
    );
}
