use ed25519_dalek::{Signer, SigningKey};
use human_money_app_lib::models::error::FrontendError;
use human_money_app_lib::sync_client::{validate_sync_protocol_version, SyncClientError};
use human_money_core::app_service::AppFacadeError;
use human_money_core::humoco_proto::{
    causal::{LockEntry, LOCK_ENTRY_MAGIC, LOCK_ENTRY_VERSION},
    manifest::{AnchorManifest, ServerEntry},
    types::{LockReceipt, LockReceiptKind},
};
use humoco_market::format_lock_delegate_signature_message;
use humoco_market::MarketError;
use humoco_wot::{WotError, WotLockDelegation, WotLockReceipt};

const FROZEN_LOCK_ENTRY_V1_HEX: &str = "484d4c4b01000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000777777777777777777777777777777777777777777777777777777777777777788888888888888888888888888888888888888888888888888888888888888889999999999999999999999999999999999999999999999999999999999999999000000000000000000000000000000000000000000000000000000000000000000aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa01bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbcccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc40e2010000000000";

const FROZEN_LOCK_RECEIPT_V1_DIGEST_HEX: &str =
    "fbc0d0410e5b8423bf894bc6e81db8aff31ebc3387b1303482ad69741adc8e3d";
const FROZEN_LOCK_RECEIPT_V1_JSON: &str = r#"{"kind":"first_write","lock_pub":"d54207da194977dcf46adbfec2bc2e75b52d5a8a42184fedfdc00024f0e3e8da","bucket":"1111111111111111111111111111111111111111111111111111111111111111","slot":"2222222222222222222222222222222222222222222222222222222222222222","child_lock":"3333333333333333333333333333333333333333333333333333333333333333","entry_hash":"4444444444444444444444444444444444444444444444444444444444444444","retain_until_quarter":8111,"write_seq":42,"bucket_head":"5555555555555555555555555555555555555555555555555555555555555555","recipient_nonce":"6666666666666666666666666666666666666666666666666666666666666666","sig":"7deade070e9aa65770f6073bdda1d99869b78c11d5268aeb5f2859e5a64be95f9c9022fe60a65a5832d62d7cff7661f94e592b17ebd74f97960d1ec7a4591503"}"#;
const FROZEN_ANCHOR_ID_V1_HEX: &str =
    "a421f9b2687427d857890adb92fccfd0b7ba1a95c07ab383c7dbff62c70ad150";
const FROZEN_ANCHOR_MANIFEST_V1_JSON: &str = r#"{"threshold":2,"servers":[{"write_url":"https://s1.example.org/sync.php","read_url":"https://s1.example.org/d","admin_pub":"8a88e3dd7409f195fd52db2d3cba5d72ca6709bf1d94121bf3748801b40f6f5c","lock_pub":"d62f016a1efd1e4fdf793eb42cd84471e1ba9f0cf04d1287b5cc71f616287cb8","locator_issued_at":1760000000,"locator_sig":"fed54faca2cc8d9b03711f6abe5b226b3eadd3b456a5f4059054a0cc931879e3237a1ce61dfb1bd43c211134cdeff04eeb9a50bdeade6bcfe4d332b9cc075100"},{"write_url":"https://s2.example.org/sync.php","read_url":"https://s2.example.org/d","admin_pub":"8139770ea87d175f56a35466c34c7ecccb8d8a91b4ee37a25df60f5b8fc9b394","lock_pub":"34b4d9043156cb6dcf0beb0a2949b7559c940d2bcb6dbe8c53a9b30278e3a746","locator_issued_at":1760000000,"locator_sig":"2cf6ac8235f00a8c2a33a7c4b0a10a507dacd39c61070cbffe248c39277dedccbaf4012362b8eac546ca5c0f8ff43aeeb5c7927aae6aa1b42a26c5c1a1c83b0d"},{"write_url":"https://s3.example.org/sync.php","read_url":"https://s3.example.org/d","admin_pub":"ed4928c628d1c2c6eae90338905995612959273a5c63f93636c14614ac8737d1","lock_pub":"12a41592c8b7c17d4059e7b29b61e8ff96c7415f2f803348f2f017e05b9ea1da","locator_issued_at":1760000000,"locator_sig":"26d64528413bb1dfda20729c5dc45d6ed0bfabdb4e3bc96119db86feee30ee38bcb5728d7d8ccf8a11fb9204ff8a80514fae69bef3f6e1eb26148b6914b79d09"}],"creator_root_pub":"a7f6dfaf8f38b89ba8ce649b594f91e4d01fdc57f9c9493df43b5e50a9987367","issued_at_ms":1760000000000,"retain_until_quarter":8143}"#;

#[test]
fn cross_crate_kat_proto_lock_receipt_matches_wot_verifier_and_delegation() {
    let lock_sk = SigningKey::from_bytes(&[21u8; 32]);
    let admin_sk = SigningKey::from_bytes(&[22u8; 32]);
    let lock_pub: [u8; 32] = lock_sk.verifying_key().to_bytes();
    let admin_pub: [u8; 32] = admin_sk.verifying_key().to_bytes();

    // 1. Construct humoco-proto static LockReceipt (257-byte digest) and sign its canonical digest.
    let mut proto_receipt = LockReceipt {
        kind: LockReceiptKind::FirstWrite,
        lock_pub,
        bucket: [0x11u8; 32],
        slot: [0x22u8; 32],
        child_lock: [0x33u8; 32],
        entry_hash: [0x44u8; 32],
        retain_until_quarter: 2027 * 4 + 3,
        write_seq: 42,
        bucket_head: [0x55u8; 32],
        recipient_nonce: [0x66u8; 32],
        sig: [0u8; 64],
    };
    let digest = proto_receipt.digest();
    assert_eq!(hex::encode(digest), FROZEN_LOCK_RECEIPT_V1_DIGEST_HEX);
    proto_receipt.sig = lock_sk.sign(&digest).to_bytes();
    assert!(proto_receipt.verify_signature());

    // 2. Pin frozen JSON bytes and deserialize across crates into both LockReceipt & WotLockReceipt.
    let json = serde_json::to_string(&proto_receipt).unwrap();
    assert_eq!(json, FROZEN_LOCK_RECEIPT_V1_JSON);
    assert!(!json.contains("manifest_revision"));
    let parsed_proto: LockReceipt = serde_json::from_str(FROZEN_LOCK_RECEIPT_V1_JSON)
        .expect("LockReceipt must parse frozen V1 JSON");
    assert_eq!(parsed_proto, proto_receipt);
    assert!(parsed_proto.verify_signature());
    let wot_receipt: WotLockReceipt = serde_json::from_str(FROZEN_LOCK_RECEIPT_V1_JSON)
        .expect("WotLockReceipt must parse frozen humoco-proto LockReceipt JSON");
    assert_eq!(wot_receipt.digest(), digest);
    wot_receipt
        .verify_signature()
        .expect("WotLockReceipt must verify signature generated for humoco-proto LockReceipt");

    // 3. Cross-check HUMOCO-LOCK-DELEGATE-V1 canonical signing message between market & wot.
    let issued_at = 1_795_000_000u64;
    let write_url = "https://sync.example.org/sync.php";
    let read_url = "https://sync.example.org/d";
    let market_msg = format_lock_delegate_signature_message(
        &hex::encode(admin_pub),
        &hex::encode(lock_pub),
        write_url,
        read_url,
        issued_at,
    );
    let sig = admin_sk.sign(market_msg.as_bytes()).to_bytes();
    let delegation = WotLockDelegation {
        admin_pub,
        lock_pub,
        write_url: write_url.to_string(),
        read_url: read_url.to_string(),
        issued_at,
        sig,
    };
    assert_eq!(delegation.canonical_message(), market_msg);
    delegation.verify().expect(
        "WotLockDelegation must verify signature built from humoco-market canonical string",
    );
}

#[test]
fn frozen_l2_lock_entry_701b_roundtrip_and_v2_rejection() {
    let mut wire = hex::decode(FROZEN_LOCK_ENTRY_V1_HEX).expect("frozen hex must decode");
    assert_eq!(wire.len(), 701);
    assert_eq!(&wire[0..4], &LOCK_ENTRY_MAGIC);
    assert_eq!(wire[4], LOCK_ENTRY_VERSION);

    let decoded = LockEntry::from_wire_bytes(&wire).expect("frozen 701B LockEntry must decode");
    assert_eq!(decoded.pow_nonce, 123_456);
    assert_eq!(decoded.child_lock, [0x77u8; 32]);
    assert_eq!(
        hex::encode(decoded.to_wire_bytes().unwrap()),
        FROZEN_LOCK_ENTRY_V1_HEX
    );

    wire[4] = 2;
    assert_eq!(
        LockEntry::from_wire_bytes(&wire).unwrap_err(),
        "unsupported LockEntry version"
    );
}

#[test]
fn static_anchor_manifest_roundtrip_relocation_preserves_anchor_id_and_rejects_tampering() {
    let mk_srv = |seed: u8, domain: &str, issued_at: u64| -> ServerEntry {
        let admin_sk = SigningKey::from_bytes(&[seed; 32]);
        let lock_sk = SigningKey::from_bytes(&[seed + 100; 32]);
        let admin_pub = admin_sk.verifying_key().to_bytes();
        let lock_pub = lock_sk.verifying_key().to_bytes();
        let write_url = format!("https://{domain}/sync.php");
        let read_url = format!("https://{domain}/d");
        let msg = format_lock_delegate_signature_message(
            &hex::encode(admin_pub),
            &hex::encode(lock_pub),
            &write_url,
            &read_url,
            issued_at,
        );
        ServerEntry {
            write_url,
            read_url,
            admin_pub,
            lock_pub,
            locator_issued_at: issued_at,
            locator_sig: admin_sk.sign(msg.as_bytes()).to_bytes(),
        }
    };

    let manifest = AnchorManifest {
        threshold: 2,
        servers: vec![
            mk_srv(1, "s1.example.org", 1_760_000_000),
            mk_srv(2, "s2.example.org", 1_760_000_000),
            mk_srv(3, "s3.example.org", 1_760_000_000),
        ],
        creator_root_pub: SigningKey::from_bytes(&[99u8; 32])
            .verifying_key()
            .to_bytes(),
        issued_at_ms: 1_760_000_000_000,
        retain_until_quarter: 8143,
    };
    manifest
        .validate()
        .expect("static AnchorManifest must validate");
    let anchor_id = manifest.anchor_id().unwrap();
    assert_eq!(hex::encode(anchor_id), FROZEN_ANCHOR_ID_V1_HEX);

    // JSON roundtrip must match frozen V1 wire bytes, omit legacy rotation fields, and preserve anchor_id.
    let json = serde_json::to_string(&manifest).unwrap();
    assert_eq!(json, FROZEN_ANCHOR_MANIFEST_V1_JSON);
    assert!(!json.contains("revision"));
    assert!(!json.contains("migration_chain"));
    assert!(!json.contains("nominated_by"));
    let decoded: AnchorManifest = serde_json::from_str(FROZEN_ANCHOR_MANIFEST_V1_JSON).unwrap();
    assert_eq!(decoded, manifest);
    assert_eq!(decoded.anchor_id().unwrap(), anchor_id);
    assert_eq!(decoded.servers.len(), 3);

    // Pubkey-pinned domain relocation updates URLs & locator_sig while preserving anchor_id.
    let mut relocated = manifest.clone();
    relocated.servers[0] = mk_srv(1, "s1-new-domain.example.org", 1_760_500_000);
    assert_eq!(relocated.anchor_id().unwrap(), anchor_id);
    assert!(relocated.same_identity(&manifest));

    // Tampered locator delegation signature must fail manifest validation.
    let mut tampered = manifest;
    tampered.servers[0].locator_sig[0] ^= 0xff;
    assert_eq!(
        tampered.validate().unwrap_err(),
        "invalid server locator_sig delegation signature"
    );
}

#[test]
fn sync_protocol_version_and_frontend_error_mapping() {
    assert_eq!(validate_sync_protocol_version(None), Ok(()));
    assert_eq!(validate_sync_protocol_version(Some(1)), Ok(()));
    assert!(matches!(
        validate_sync_protocol_version(Some(0)),
        Err(SyncClientError::InvalidPayload(_))
    ));
    let sync_err = validate_sync_protocol_version(Some(2)).unwrap_err();
    assert_eq!(
        sync_err,
        SyncClientError::UnsupportedFutureFormat {
            component: "SyncProtocol".to_string(),
            found: 2,
            max_supported: 1,
        }
    );

    let cases = vec![
        (FrontendError::from(sync_err), "SyncProtocol", "2", "1"),
        (
            FrontendError::from(MarketError::UnsupportedFutureFormat {
                component: "SlotBlob".to_string(),
                found: 3,
                max_supported: 2,
            }),
            "SlotBlob",
            "3",
            "2",
        ),
        (
            FrontendError::from(WotError::UnsupportedFutureFormat {
                component: "WotSyncPackage".to_string(),
                found: 2,
                max_supported: 1,
            }),
            "WotSyncPackage",
            "2",
            "1",
        ),
        (
            FrontendError::from(AppFacadeError::UnsupportedFutureFormat {
                component: "voucher".to_string(),
                found: 2,
                max_supported: 1,
            }),
            "voucher",
            "2",
            "1",
        ),
    ];

    for (fe, comp, found, max_sup) in cases {
        assert_eq!(fe.code, "error.storage.unsupportedFutureFormat");
        assert_eq!(fe.details.get("component").map(String::as_str), Some(comp));
        assert_eq!(fe.details.get("found").map(String::as_str), Some(found));
        assert_eq!(
            fe.details.get("maxSupported").map(String::as_str),
            Some(max_sup)
        );
    }
}
