use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ed25519_dalek::SigningKey;
use humoco_market::local_peer::{
    build_peer_connect_uri, decode_fixed_hex, derive_peer_session_keys, is_private_lan_ipv4,
    parse_peer_connect_uri_with_options, sanitize_peer_label, sign_peer_auth_transcript,
    verify_peer_auth_transcript, verify_session_token_ct, PeerCipher, PeerHello,
    PeerPayloadEnvelope, PeerRole, PeerTransferItem, MAX_PEER_FRAME_BYTES,
};
use log::{debug, info, warn};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{watch, Notify};
use x25519_dalek::{EphemeralSecret, PublicKey, StaticSecret};

const HOST_SESSION_TTL_SECS: u64 = 5 * 60;
const IO_TIMEOUT: Duration = Duration::from_secs(10);
const TCP_CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const MAX_STORED_HOST_EXCHANGES: usize = 16;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LocalPeerSyncSummaryDto {
    pub peer_did: String,
    pub peer_trust_level: u8,
    pub sent_own_card: bool,
    pub sent_cards_count: usize,
    pub sent_wot_entries: usize,
    pub cards_imported: usize,
    pub wot_lists_imported: usize,
    pub wot_entries_updated: usize,
    pub warnings: Vec<String>,
}

pub type HostExchangeHandler = Arc<
    dyn Fn(
            &str,
            &[PeerTransferItem],
        ) -> Result<(Vec<PeerTransferItem>, Option<LocalPeerSyncSummaryDto>), String>
        + Send
        + Sync,
>;

#[derive(Clone)]
pub enum HostSessionMode {
    StaticReply {
        expected_peer_did: Option<String>,
        items: Vec<PeerTransferItem>,
    },
    SyncHandler(HostExchangeHandler),
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ReceivedLocalPeerExchangeDto {
    pub peer_did: String,
    pub peer_label: String,
    pub sas_code: String,
    pub remote_addr: String,
    pub received_at_unix: u64,
    pub items: Vec<PeerTransferItem>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sync_summary: Option<LocalPeerSyncSummaryDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LocalPeerHostSessionDto {
    pub active: bool,
    pub session_id: String,
    pub connect_uri: String,
    pub local_ips: Vec<String>,
    pub port: u16,
    pub expires_at_unix: u64,
    pub received_exchanges: Vec<ReceivedLocalPeerExchangeDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LocalPeerExchangeResultDto {
    pub peer_did: String,
    pub peer_label: String,
    pub sas_code: String,
    pub remote_addr: String,
    pub rtt_ms: u64,
    pub sent_count: usize,
    pub received_items: Vec<PeerTransferItem>,
}

pub struct ActiveLocalPeerHostHandle {
    pub session_id: String,
    pub connect_uri: String,
    pub local_ips: Vec<String>,
    pub port: u16,
    pub expires_at_unix: u64,
    cancel_tx: watch::Sender<bool>,
    received: Arc<Mutex<Vec<ReceivedLocalPeerExchangeDto>>>,
    pub exchange_notify: Arc<Notify>,
}

impl ActiveLocalPeerHostHandle {
    pub fn stop(&self) {
        let _ = self.cancel_tx.send(true);
    }

    pub fn snapshot(&self) -> LocalPeerHostSessionDto {
        let received_exchanges = self
            .received
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let now = unix_now_secs();
        LocalPeerHostSessionDto {
            active: !*self.cancel_tx.borrow() && now < self.expires_at_unix,
            session_id: self.session_id.clone(),
            connect_uri: self.connect_uri.clone(),
            local_ips: self.local_ips.clone(),
            port: self.port,
            expires_at_unix: self.expires_at_unix,
            received_exchanges,
        }
    }
}

impl Drop for ActiveLocalPeerHostHandle {
    fn drop(&mut self) {
        let _ = self.cancel_tx.send(true);
    }
}

fn unix_now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// Detects active local RFC1918 IPv4 addresses via non-sending kernel UDP route probes,
/// prioritizing standard Wi-Fi/LAN subnets (`192.168.*`, `10.*`) over `172.16-31.*` bridges.
pub fn detect_local_lan_ipv4s() -> Vec<Ipv4Addr> {
    const PROBE_TARGETS: [&str; 7] = [
        "192.0.2.1:80",
        "192.168.2.1:80",
        "192.168.1.1:80",
        "192.168.0.1:80",
        "192.168.43.1:80",
        "10.0.0.1:80",
        "172.16.0.1:80",
    ];
    let mut found: Vec<Ipv4Addr> = Vec::new();
    for target in PROBE_TARGETS {
        let Ok(sock) = std::net::UdpSocket::bind("0.0.0.0:0") else {
            continue;
        };
        if sock.connect(target).is_err() {
            continue;
        }
        if let Ok(SocketAddr::V4(local)) = sock.local_addr() {
            let ip = *local.ip();
            if is_private_lan_ipv4(ip) && !found.contains(&ip) {
                found.push(ip);
            }
        }
    }
    found.sort_by_key(|ip| match ip.octets() {
        [192, 168, ..] => (0u8, ip.octets()),
        [10, ..] => (1u8, ip.octets()),
        _ => (2u8, ip.octets()),
    });
    found
}

async fn write_framed(stream: &mut TcpStream, data: &[u8]) -> Result<(), String> {
    if data.is_empty() || data.len() > MAX_PEER_FRAME_BYTES + 256 {
        return Err("Peer frame size out of bounds".to_string());
    }
    let len_bytes = (data.len() as u32).to_be_bytes();
    tokio::time::timeout(IO_TIMEOUT, async {
        stream.write_all(&len_bytes).await?;
        stream.write_all(data).await?;
        stream.flush().await?;
        Ok::<(), std::io::Error>(())
    })
    .await
    .map_err(|_| "Timed out writing peer frame".to_string())?
    .map_err(|e| format!("Peer write failed: {e}"))
}

async fn read_framed(stream: &mut TcpStream) -> Result<Vec<u8>, String> {
    tokio::time::timeout(IO_TIMEOUT, async {
        let mut len_buf = [0u8; 4];
        stream.read_exact(&mut len_buf).await?;
        let len = u32::from_be_bytes(len_buf) as usize;
        if len == 0 || len > MAX_PEER_FRAME_BYTES + 256 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "Peer frame length out of bounds",
            ));
        }
        let mut payload = vec![0u8; len];
        stream.read_exact(&mut payload).await?;
        Ok(payload)
    })
    .await
    .map_err(|_| "Timed out reading peer frame".to_string())?
    .map_err(|e| format!("Peer read failed: {e}"))
}

#[allow(clippy::too_many_arguments)]
async fn handle_incoming_peer_connection(
    mut stream: TcpStream,
    remote_addr: SocketAddr,
    host_did: String,
    host_sk: SigningKey,
    host_label: String,
    host_secret: StaticSecret,
    host_epk: [u8; 32],
    token: [u8; 16],
    mode: HostSessionMode,
    received: Arc<Mutex<Vec<ReceivedLocalPeerExchangeDto>>>,
    exchange_notify: Arc<Notify>,
) -> Result<(), String> {
    let first_frame = read_framed(&mut stream).await?;
    if first_frame.len() < 32 + 16 {
        return Err("Malformed client hello frame".to_string());
    }
    let mut client_epk = [0u8; 32];
    client_epk.copy_from_slice(&first_frame[..32]);
    let ct_client_hello = &first_frame[32..];

    let shared = *host_secret
        .diffie_hellman(&PublicKey::from(client_epk))
        .as_bytes();
    let keys = derive_peer_session_keys(PeerRole::Host, &shared, &host_epk, &client_epk, &token)
        .map_err(|e| e.to_string())?;
    let sas_code = keys.sas_code.clone();
    let mut cipher = PeerCipher::new(PeerRole::Host, keys);

    let pt_client_hello = cipher
        .decrypt_frame(ct_client_hello)
        .map_err(|e| e.to_string())?;
    let client_hello: PeerHello = serde_json::from_slice(&pt_client_hello)
        .map_err(|e| format!("Malformed client hello JSON: {e}"))?;

    let token_hex = client_hello
        .token_hex
        .as_deref()
        .ok_or_else(|| "Missing session token in client hello".to_string())?;
    verify_session_token_ct(&token, token_hex).map_err(|e| e.to_string())?;
    let client_sig = decode_fixed_hex::<64>(&client_hello.sig_hex, "client.sigHex")
        .map_err(|e| e.to_string())?;
    verify_peer_auth_transcript(
        &client_hello.did,
        PeerRole::Client,
        &host_epk,
        &client_epk,
        &client_sig,
    )
    .map_err(|e| e.to_string())?;

    let host_sig =
        sign_peer_auth_transcript(&host_sk, PeerRole::Host, &host_epk, &client_epk, &host_did);

    if let HostSessionMode::StaticReply {
        expected_peer_did: Some(ref expected),
        ..
    } = &mode
    {
        let mismatch = match (
            crate::state::canonicalize_did(&client_hello.did),
            crate::state::canonicalize_did(expected),
        ) {
            (Ok(actual_can), Ok(expected_can)) => actual_can != expected_can,
            (Ok(_), Err(_)) => {
                return Err("Invalid expected recipient DID".to_string());
            }
            (Err(_), _) => true,
        };
        if mismatch {
            let reason = "This direct transfer is intended for a different recipient".to_string();
            let reject_hello = PeerHello {
                token_hex: None,
                did: host_did,
                display_name: host_label,
                sig_hex: hex::encode(host_sig),
                reject_reason: Some(reason.clone()),
            };
            if let Ok(json_bytes) = serde_json::to_vec(&reject_hello) {
                if let Ok(ct_reject) = cipher.encrypt_frame(&json_bytes) {
                    let _ = write_framed(&mut stream, &ct_reject).await;
                }
            }
            let _ = stream.shutdown().await;
            return Err(reason);
        }
    }

    let host_hello = PeerHello {
        token_hex: None,
        did: host_did,
        display_name: host_label,
        sig_hex: hex::encode(host_sig),
        reject_reason: None,
    };
    let ct_host_hello = cipher
        .encrypt_frame(&serde_json::to_vec(&host_hello).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    write_framed(&mut stream, &ct_host_hello).await?;

    // Receive client's payload envelope
    let ct_client_payload = read_framed(&mut stream).await?;
    let pt_client_payload = cipher
        .decrypt_frame(&ct_client_payload)
        .map_err(|e| e.to_string())?;
    let incoming_env: PeerPayloadEnvelope = serde_json::from_slice(&pt_client_payload)
        .map_err(|e| format!("Malformed client payload JSON: {e}"))?;
    incoming_env.validate().map_err(|e| e.to_string())?;

    // Build/send host's reply payload envelope (running sync I/O off the Tokio async worker)
    let (reply_vec, sync_summary) = match mode {
        HostSessionMode::StaticReply { items, .. } => (items, None),
        HostSessionMode::SyncHandler(handler) => {
            let peer_did = client_hello.did.clone();
            let incoming_items = incoming_env.items.clone();
            tokio::task::spawn_blocking(move || handler(&peer_did, &incoming_items))
                .await
                .map_err(|e| format!("Local peer sync task failed: {e}"))??
        }
    };
    let reply_env = PeerPayloadEnvelope { items: reply_vec };
    reply_env.validate().map_err(|e| e.to_string())?;
    let ct_reply = cipher
        .encrypt_frame(&serde_json::to_vec(&reply_env).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    write_framed(&mut stream, &ct_reply).await?;

    let record = ReceivedLocalPeerExchangeDto {
        peer_did: client_hello.did,
        peer_label: sanitize_peer_label(&client_hello.display_name),
        sas_code,
        remote_addr: remote_addr.to_string(),
        received_at_unix: unix_now_secs(),
        items: incoming_env.items,
        sync_summary,
    };
    let mut guard = received.lock().unwrap_or_else(|e| e.into_inner());
    if guard.len() >= MAX_STORED_HOST_EXCHANGES {
        guard.remove(0);
    }
    guard.push(record);
    drop(guard);
    exchange_notify.notify_waiters();
    Ok(())
}

/// Starts a short-lived authenticated local LAN host session (TCP listener, QR/URI pairing).
pub async fn start_host_session(
    host_did: String,
    host_sk: SigningKey,
    display_name: String,
    mode: HostSessionMode,
    allow_loopback_uri: bool,
) -> Result<ActiveLocalPeerHostHandle, String> {
    if let HostSessionMode::StaticReply { ref items, .. } = mode {
        let reply_env = PeerPayloadEnvelope {
            items: items.clone(),
        };
        reply_env.validate().map_err(|e| e.to_string())?;
    }

    let listener = TcpListener::bind("0.0.0.0:0")
        .await
        .map_err(|e| format!("Failed to bind local peer TCP listener: {e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("Failed to read local listener port: {e}"))?
        .port();

    let lan_ips = detect_local_lan_ipv4s();
    let mut addrs: Vec<SocketAddrV4> = lan_ips
        .iter()
        .map(|ip| SocketAddrV4::new(*ip, port))
        .collect();
    if addrs.is_empty() && allow_loopback_uri {
        addrs.push(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port));
    }
    if addrs.is_empty() {
        return Err(
            "No active local Wi-Fi or LAN IPv4 address found for direct peer session".to_string(),
        );
    }

    let host_secret = StaticSecret::random_from_rng(rand::thread_rng());
    let host_epk = *PublicKey::from(&host_secret).as_bytes();
    let mut token = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut token);
    let mut sid_bytes = [0u8; 8];
    rand::thread_rng().fill_bytes(&mut sid_bytes);
    let session_id = hex::encode(sid_bytes);
    let clean_label = sanitize_peer_label(&display_name);
    let connect_uri = build_peer_connect_uri(&addrs, &host_epk, &token, &clean_label);

    let now_secs = unix_now_secs();
    let expires_at_unix = now_secs + HOST_SESSION_TTL_SECS;
    let (cancel_tx, mut tcp_rx) = watch::channel(false);
    let received = Arc::new(Mutex::new(Vec::new()));
    let exchange_notify = Arc::new(Notify::new());

    // Spawn TCP accept loop
    let recv_clone = Arc::clone(&received);
    let notify_clone = Arc::clone(&exchange_notify);
    tokio::spawn(async move {
        let deadline = Instant::now() + Duration::from_secs(HOST_SESSION_TTL_SECS);
        loop {
            if *tcp_rx.borrow() || Instant::now() >= deadline {
                break;
            }
            tokio::select! {
                biased;
                _ = tcp_rx.changed() => {
                    if *tcp_rx.borrow() {
                        break;
                    }
                }
                accept_res = listener.accept() => {
                    if *tcp_rx.borrow() || Instant::now() >= deadline {
                        break;
                    }
                    let Ok((stream, remote_addr)) = accept_res else {
                        break;
                    };
                    let did = host_did.clone();
                    let sk = host_sk.clone();
                    let lbl = clean_label.clone();
                    let sec = host_secret.clone();
                    let mode_conn = mode.clone();
                    let recv_conn = Arc::clone(&recv_clone);
                    let notify_conn = Arc::clone(&notify_clone);
                    tokio::spawn(async move {
                        if let Err(err) = handle_incoming_peer_connection(
                            stream,
                            remote_addr,
                            did,
                            sk,
                            lbl,
                            sec,
                            host_epk,
                            token,
                            mode_conn,
                            recv_conn,
                            notify_conn,
                        ).await {
                            warn!("Local peer host rejected connection from {remote_addr}: {err}");
                        } else {
                            info!("Local peer exchange completed with {remote_addr}");
                        }
                    });
                }
                _ = tokio::time::sleep(Duration::from_secs(1)) => {}
            }
        }
        debug!("Local peer host listener stopped");
    });

    Ok(ActiveLocalPeerHostHandle {
        session_id,
        connect_uri,
        local_ips: lan_ips.into_iter().map(|ip| ip.to_string()).collect(),
        port,
        expires_at_unix,
        cancel_tx,
        received,
        exchange_notify,
    })
}

/// Connects to a host `humoco://peer?...` URI, performs mutual encrypted Ed25519 authentication,
/// sends `outgoing_items`, and returns the host's reply items.
pub async fn connect_and_exchange_core(
    connect_uri: &str,
    client_did: String,
    client_sk: SigningKey,
    client_label: String,
    outgoing_items: Vec<PeerTransferItem>,
    allow_loopback: bool,
) -> Result<LocalPeerExchangeResultDto, String> {
    connect_and_exchange_with_builder(
        connect_uri,
        client_did,
        client_sk,
        client_label,
        |_peer_did| Ok(outgoing_items),
        allow_loopback,
    )
    .await
}

/// Connects to a host `humoco://peer?...` URI, verifies the peer's Ed25519 identity FIRST,
/// and invokes `build_outgoing(&host_did)` only after mutual authentication succeeds.
pub async fn connect_and_exchange_with_builder<F>(
    connect_uri: &str,
    client_did: String,
    client_sk: SigningKey,
    client_label: String,
    build_outgoing: F,
    allow_loopback: bool,
) -> Result<LocalPeerExchangeResultDto, String>
where
    F: FnOnce(&str) -> Result<Vec<PeerTransferItem>, String>,
{
    let parsed = parse_peer_connect_uri_with_options(connect_uri, allow_loopback)
        .map_err(|e| e.to_string())?;

    let started = Instant::now();
    let mut connected_stream: Option<(TcpStream, SocketAddrV4)> = None;
    let mut last_err = String::from("No LAN addresses in connect URI");
    for addr in &parsed.addrs {
        match tokio::time::timeout(TCP_CONNECT_TIMEOUT, TcpStream::connect(*addr)).await {
            Ok(Ok(stream)) => {
                connected_stream = Some((stream, *addr));
                break;
            }
            Ok(Err(e)) => {
                last_err = format!("{addr}: {e}");
            }
            Err(_) => {
                last_err = format!("{addr}: connection timed out");
            }
        }
    }
    let (mut stream, remote_addr) = connected_stream.ok_or_else(|| {
        format!(
            "Could not reach peer over local network ({last_err}). This Wi-Fi may isolate devices from each other."
        )
    })?;

    let client_esk = EphemeralSecret::random_from_rng(rand::thread_rng());
    let client_epk = *PublicKey::from(&client_esk).as_bytes();
    let shared = *client_esk
        .diffie_hellman(&PublicKey::from(parsed.host_epk))
        .as_bytes();

    let keys = derive_peer_session_keys(
        PeerRole::Client,
        &shared,
        &parsed.host_epk,
        &client_epk,
        &parsed.token,
    )
    .map_err(|e| e.to_string())?;
    let sas_code = keys.sas_code.clone();
    let mut cipher = PeerCipher::new(PeerRole::Client, keys);

    let client_sig = sign_peer_auth_transcript(
        &client_sk,
        PeerRole::Client,
        &parsed.host_epk,
        &client_epk,
        &client_did,
    );
    let client_hello = PeerHello {
        token_hex: Some(hex::encode(parsed.token)),
        did: client_did,
        display_name: sanitize_peer_label(&client_label),
        sig_hex: hex::encode(client_sig),
        reject_reason: None,
    };
    let ct_client_hello = cipher
        .encrypt_frame(&serde_json::to_vec(&client_hello).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    let mut first_frame = Vec::with_capacity(32 + ct_client_hello.len());
    first_frame.extend_from_slice(&client_epk);
    first_frame.extend_from_slice(&ct_client_hello);
    write_framed(&mut stream, &first_frame).await?;

    let ct_host_hello = read_framed(&mut stream).await?;
    let pt_host_hello = cipher
        .decrypt_frame(&ct_host_hello)
        .map_err(|e| e.to_string())?;
    let host_hello: PeerHello = serde_json::from_slice(&pt_host_hello)
        .map_err(|e| format!("Malformed host hello JSON: {e}"))?;
    let host_sig =
        decode_fixed_hex::<64>(&host_hello.sig_hex, "host.sigHex").map_err(|e| e.to_string())?;
    verify_peer_auth_transcript(
        &host_hello.did,
        PeerRole::Host,
        &parsed.host_epk,
        &client_epk,
        &host_sig,
    )
    .map_err(|e| e.to_string())?;

    if let Some(reason) = host_hello.reject_reason {
        let clean: String = reason
            .chars()
            .filter(|c| !c.is_control())
            .take(240)
            .collect();
        let msg = clean.trim();
        return Err(if msg.is_empty() {
            "Connection rejected by peer".to_string()
        } else {
            msg.to_string()
        });
    }

    let outgoing_items = build_outgoing(&host_hello.did)?;
    let outgoing_env = PeerPayloadEnvelope {
        items: outgoing_items,
    };
    outgoing_env.validate().map_err(|e| e.to_string())?;
    let sent_count = outgoing_env.items.len();

    let ct_outgoing = cipher
        .encrypt_frame(&serde_json::to_vec(&outgoing_env).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    write_framed(&mut stream, &ct_outgoing).await?;

    let ct_reply = read_framed(&mut stream).await?;
    let pt_reply = cipher.decrypt_frame(&ct_reply).map_err(|e| e.to_string())?;
    let reply_env: PeerPayloadEnvelope =
        serde_json::from_slice(&pt_reply).map_err(|e| format!("Malformed host reply JSON: {e}"))?;
    reply_env.validate().map_err(|e| e.to_string())?;

    Ok(LocalPeerExchangeResultDto {
        peer_did: host_hello.did,
        peer_label: sanitize_peer_label(&host_hello.display_name),
        sas_code,
        remote_addr: remote_addr.to_string(),
        rtt_ms: started.elapsed().as_millis() as u64,
        sent_count,
        received_items: reply_env.items,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use human_money_core::crypto::{create_user_id, generate_ed25519_keypair_for_tests};

    #[tokio::test]
    async fn local_peer_loopback_bidirectional_exchange_and_wrong_token_rejection() {
        let (alice_pk, alice_sk) = generate_ed25519_keypair_for_tests(Some("lan-alice"));
        let alice_did = create_user_id(&alice_pk).unwrap();
        let (bob_pk, bob_sk) = generate_ed25519_keypair_for_tests(Some("lan-bob"));
        let bob_did = create_user_id(&bob_pk).unwrap();

        let host_reply = vec![PeerTransferItem {
            filename: "alice.hmcard".to_string(),
            kind: "card".to_string(),
            bytes: b"{\"card_wire\":\"alice_wire\"}".to_vec(),
        }];
        let handle = start_host_session(
            alice_did.clone(),
            alice_sk,
            "Alice".to_string(),
            HostSessionMode::StaticReply {
                expected_peer_did: None,
                items: host_reply.clone(),
            },
            true,
        )
        .await
        .unwrap();

        let bob_outgoing = vec![PeerTransferItem {
            filename: "bob.transfer".to_string(),
            kind: "transfer".to_string(),
            bytes: b"{\"c\":\"TransactionBundle\",\"v\":1}".to_vec(),
        }];
        let result = connect_and_exchange_core(
            &handle.connect_uri,
            bob_did.clone(),
            bob_sk.clone(),
            "Bob".to_string(),
            bob_outgoing.clone(),
            true,
        )
        .await
        .unwrap();

        assert_eq!(result.peer_did, alice_did);
        assert_eq!(result.peer_label, "Alice");
        assert_eq!(result.sent_count, 1);
        assert_eq!(result.received_items.len(), 1);
        assert_eq!(result.received_items[0].filename, "alice.hmcard");
        assert_eq!(result.received_items[0].bytes, host_reply[0].bytes);

        let status = handle.snapshot();
        assert_eq!(status.received_exchanges.len(), 1);
        assert_eq!(status.received_exchanges[0].peer_did, bob_did);
        assert_eq!(status.received_exchanges[0].sas_code, result.sas_code);
        assert_eq!(
            status.received_exchanges[0].items[0].bytes,
            bob_outgoing[0].bytes
        );

        // Tampered token in URI MUST be rejected by host
        let parsed = parse_peer_connect_uri_with_options(&handle.connect_uri, true).unwrap();
        let bad_uri =
            build_peer_connect_uri(&parsed.addrs, &parsed.host_epk, &[0x00u8; 16], "Tampered");
        let err = connect_and_exchange_core(
            &bad_uri,
            bob_did,
            bob_sk,
            "Bob".to_string(),
            bob_outgoing,
            true,
        )
        .await
        .expect_err("wrong token must be rejected");
        assert!(
            err.contains("authentication")
                || err.contains("Peer read failed")
                || err.contains("token"),
            "unexpected wrong-token error: {err}"
        );

        handle.stop();
    }

    #[tokio::test]
    async fn recipient_bound_static_reply_rejects_wrong_recipient_before_sending_and_delivers_to_intended(
    ) {
        let (alice_pk, alice_sk) = generate_ed25519_keypair_for_tests(Some("xfer-alice"));
        let alice_did = create_user_id(&alice_pk).unwrap();
        let (bob_pk, bob_sk) = generate_ed25519_keypair_for_tests(Some("xfer-bob"));
        let bob_did = create_user_id(&bob_pk).unwrap();
        let (carol_pk, carol_sk) = generate_ed25519_keypair_for_tests(Some("xfer-carol"));
        let carol_did = create_user_id(&carol_pk).unwrap();

        let transfer_item = PeerTransferItem {
            filename: "payment_bob.transfer".to_string(),
            kind: "transfer".to_string(),
            bytes: b"{\"c\":\"TransactionBundle\",\"to\":\"bob\"}".to_vec(),
        };
        let handle = start_host_session(
            alice_did.clone(),
            alice_sk,
            "Alice".to_string(),
            HostSessionMode::StaticReply {
                expected_peer_did: Some(bob_did.clone()),
                items: vec![transfer_item.clone()],
            },
            true,
        )
        .await
        .unwrap();

        // Carol (wrong recipient) MUST be rejected before receiving any reply payload
        let err = connect_and_exchange_core(
            &handle.connect_uri,
            carol_did,
            carol_sk,
            "Carol".to_string(),
            vec![],
            true,
        )
        .await
        .expect_err("wrong recipient must be rejected before transfer delivery");
        assert!(
            err.contains("different recipient"),
            "unexpected wrong-recipient error: {err}"
        );
        assert!(
            handle.snapshot().received_exchanges.is_empty(),
            "rejected peer must not be recorded as a completed handover"
        );

        // Intended recipient Bob MUST receive the exact .transfer bytes
        let ok = connect_and_exchange_core(
            &handle.connect_uri,
            bob_did.clone(),
            bob_sk,
            "Bob".to_string(),
            vec![],
            true,
        )
        .await
        .unwrap();
        assert_eq!(ok.peer_did, alice_did);
        assert_eq!(ok.received_items, vec![transfer_item]);
        assert_eq!(handle.snapshot().received_exchanges.len(), 1);
        assert_eq!(handle.snapshot().received_exchanges[0].peer_did, bob_did);

        handle.stop();
    }

    #[tokio::test]
    async fn clear_all_caches_stops_active_local_peer_host() {
        let dir = crate::services::fs_helpers::TempDirGuard(crate::test_support::temp_test_dir(
            "local_peer_logout",
        ));
        let mut service = human_money_core::app_service::AppService::new(&dir.0).unwrap();
        let pw = "pw-logout-peer";
        service
            .create_profile(
                "Alice",
                "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
                None,
                pw,
                human_money_core::MnemonicLanguage::English,
                "dev-logout".to_string(),
                true,
                human_money_core::ProfileCreationOrigin::Fresh,
            )
            .unwrap();
        let folder = service.list_profiles().unwrap()[0].folder_name.clone();
        service
            .login(&folder, pw, false, "dev-logout".to_string())
            .unwrap();
        let (did, sk) = service
            .with_wallet_and_identity(|_, id| (id.user_id.clone(), id.signing_key.clone()))
            .unwrap();
        let state = crate::AppState::new(service);

        let handle = start_host_session(
            did,
            sk,
            "Alice".to_string(),
            HostSessionMode::StaticReply {
                expected_peer_did: None,
                items: vec![],
            },
            true,
        )
        .await
        .unwrap();
        let uri = handle.connect_uri.clone();
        {
            let mut guard = state.local_peer_host.lock().unwrap();
            *guard = Some(handle);
        }
        assert!(state.local_peer_host.lock().unwrap().is_some());

        state.clear_all_caches();
        assert!(state.local_peer_host.lock().unwrap().is_none());

        // Listener must stop accepting new handshakes after clear_all_caches()
        let (_bob_pk, bob_sk) = generate_ed25519_keypair_for_tests(Some("post-logout-bob"));
        let bob_did = create_user_id(&_bob_pk).unwrap();
        let err = connect_and_exchange_core(&uri, bob_did, bob_sk, "Bob".to_string(), vec![], true)
            .await
            .expect_err("stopped host must reject subsequent connection");
        assert!(
            err.contains("Could not reach peer") || err.contains("Peer read failed"),
            "unexpected post-stop error: {err}"
        );
    }

    #[ignore = "Manual live LAN test against physical device via HUMOCO_LIVE_PEER_MODE"]
    #[tokio::test]
    async fn live_lan_peer_probe() {
        let mode = std::env::var("HUMOCO_LIVE_PEER_MODE").unwrap_or_else(|_| "client".into());
        let (pc_pk, pc_sk) = generate_ed25519_keypair_for_tests(Some("pc-live-probe"));
        let pc_did = create_user_id(&pc_pk).unwrap();

        match mode.as_str() {
            "client" => {
                let uri = std::env::var("HUMOCO_LIVE_PEER_URI")
                    .expect("HUMOCO_LIVE_PEER_URI must be set for client");
                let outgoing = vec![PeerTransferItem {
                    filename: "from-pc.transfer".to_string(),
                    kind: "transfer".to_string(),
                    bytes: b"{\"c\":\"TransactionBundle\",\"from\":\"pc\"}".to_vec(),
                }];
                let res = connect_and_exchange_core(
                    &uri,
                    pc_did,
                    pc_sk,
                    "Linux-PC".to_string(),
                    outgoing,
                    false,
                )
                .await
                .unwrap();
                println!(
                    "LIVE_CLIENT_RESULT={}",
                    serde_json::to_string(&res).unwrap()
                );
            }
            "host" => {
                let reply = vec![PeerTransferItem {
                    filename: "from-pc-host.hmcard".to_string(),
                    kind: "card".to_string(),
                    bytes: b"{\"card_wire\":\"pc_host_wire\"}".to_vec(),
                }];
                let handle = start_host_session(
                    pc_did,
                    pc_sk,
                    "Linux-PC-Host".to_string(),
                    HostSessionMode::StaticReply {
                        expected_peer_did: None,
                        items: reply,
                    },
                    false,
                )
                .await
                .unwrap();
                println!("LIVE_HOST_URI={}", handle.connect_uri);
                println!("LIVE_HOST_SESSION_ID={}", handle.session_id);
                let wait_secs: u64 = std::env::var("HUMOCO_LIVE_HOST_SECS")
                    .ok()
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(20);
                if tokio::time::timeout(
                    Duration::from_secs(wait_secs),
                    handle.exchange_notify.notified(),
                )
                .await
                .is_err()
                {
                    eprintln!("LIVE_HOST_WAIT_TIMED_OUT after {wait_secs}s");
                }
                println!(
                    "LIVE_HOST_STATUS={}",
                    serde_json::to_string(&handle.snapshot()).unwrap()
                );
                handle.stop();
            }
            other => panic!("Unsupported HUMOCO_LIVE_PEER_MODE={other}"),
        }
    }
}
