// src-tauri/src/lib.rs
// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(test)]
mod chaos_e2e;
pub mod commands;
#[cfg(feature = "e2e-pilot")]
mod e2e_pilot;
mod gateway_resolver;
pub(crate) mod intent_reconciliation;
pub mod l2_lifecycle;
pub mod logging;
pub mod models;
pub mod biometric;
pub mod pin_keystore;
pub mod services;
pub mod session;
pub mod settings;
pub mod state;
pub mod sync_client;
pub mod sync_zip;
#[cfg(test)]
pub(crate) mod test_support;

pub use state::AppState;

use chrono::Local;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use std::fs;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use std::io::{Read, Write};
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use std::time::Duration;

use human_money_core::app_service::AppService;
use log::info;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use rand::RngCore;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_fs::FsExt;
use tauri_plugin_log::{
    log::LevelFilter, Builder as LogBuilder, RotationStrategy, Target, TargetKind, TimezoneStrategy,
};

use crate::commands::{
    auth::*, backup::*, contacts::*, hmnn::*, integrity::*, l2::*, local_peer::*, market::*,
    post::*, profile::*, queries::*, recovery::*, settings_cmd::*, standards::*, sync::*,
    transfers::*, update::*, utils::*, vouchers::*, wot::*,
};

#[cfg(not(any(target_os = "android", target_os = "ios")))]
const INSTANCE_IPC_PREFIX: &str = "HUMOCO_IPC_V1 ";
#[cfg(not(any(target_os = "android", target_os = "ios")))]
const INSTANCE_IPC_ACK: &[u8] = b"HUMOCO_IPC_OK\n";
#[cfg(not(any(target_os = "android", target_os = "ios")))]
const MAX_INSTANCE_IPC_BYTES: usize = 65_536;
const MAX_STARTUP_LAUNCH_ITEMS: usize = 64;
const SUPPORTED_LAUNCH_FILE_EXTENSIONS: &[&str] = &[
    "transfer",
    "hmcbundle",
    "hmc",
    "hmcpost",
    "ask",
    "humocoreq",
    "sig",
    "humocosig",
    "wot",
    "hmcwot",
    "standard",
    "toml",
    "hmcs",
    "hmcproof",
    "hmcard",
    "humoco",
    "hmcbackup",
];

const MAX_LAUNCH_FILE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_NATIVE_DROP_PATHS: usize = 16;
pub(crate) const INCOMING_LAUNCH_SUBDIR: &str = "incoming_launch";
const INCOMING_LAUNCH_ORPHAN_TTL_SECS: u64 = 24 * 60 * 60;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum NativeFileDropEvent {
    Enter,
    Leave,
    Drop {
        #[serde(skip_serializing_if = "Option::is_none")]
        path: Option<String>,
        #[serde(rename = "deepLink", skip_serializing_if = "Option::is_none")]
        deep_link: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        rejection: Option<&'static str>,
    },
}

pub(crate) fn classify_native_drop_paths(
    paths: &[std::path::PathBuf],
    max_bytes: u64,
) -> Option<NativeFileDropEvent> {
    if paths.is_empty() {
        return None;
    }
    let mut first_rejection: Option<&'static str> = None;
    for path in paths.iter().take(MAX_NATIVE_DROP_PATHS) {
        if let Some(raw) = path.to_str() {
            let trimmed = raw.trim();
            if let Some(canonical) = humoco_market::normalize_share_link(trimmed) {
                return Some(NativeFileDropEvent::Drop {
                    path: None,
                    deep_link: Some(canonical),
                    rejection: None,
                });
            }
        }
        match std::fs::metadata(path) {
            Err(_) => {
                first_rejection.get_or_insert("unreadable");
            }
            Ok(meta) if !meta.is_file() => {
                first_rejection.get_or_insert("not_a_file");
            }
            Ok(meta) if meta.len() > max_bytes => {
                first_rejection.get_or_insert("too_large");
            }
            Ok(_) => {
                return Some(NativeFileDropEvent::Drop {
                    path: Some(path.to_string_lossy().to_string()),
                    deep_link: None,
                    rejection: None,
                });
            }
        }
    }
    Some(NativeFileDropEvent::Drop {
        path: None,
        deep_link: None,
        rejection: first_rejection.or(Some("unreadable")),
    })
}

fn has_supported_launch_extension(path: &std::path::Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            SUPPORTED_LAUNCH_FILE_EXTENSIONS
                .iter()
                .any(|allowed| ext.eq_ignore_ascii_case(allowed))
        })
}

fn is_supported_launch_file(path: &std::path::Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() || meta.len() > MAX_LAUNCH_FILE_BYTES {
        return false;
    }
    has_supported_launch_extension(path)
}

pub(crate) fn cleanup_startup_staging_dirs(cache_dir: &std::path::Path, now_secs: u64) {
    crate::commands::utils::cleanup_share_out_dir(
        &cache_dir.join(crate::commands::utils::SHARE_OUT_SUBDIR),
        now_secs,
        crate::commands::utils::SHARE_OUT_STARTUP_TTL_SECS,
        crate::commands::utils::SHARE_OUT_MAX_ENTRIES,
        crate::commands::utils::SHARE_OUT_MAX_TOTAL_BYTES,
    );
    let incoming_dir = cache_dir.join(INCOMING_LAUNCH_SUBDIR);
    let Ok(entries) = std::fs::read_dir(&incoming_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let created_secs =
            crate::commands::utils::parse_epoch_prefix_or_mtime(&path, meta.modified().ok());
        if now_secs.saturating_sub(created_secs) >= INCOMING_LAUNCH_ORPHAN_TTL_SECS {
            let _ = std::fs::remove_file(&path);
        }
    }
}

pub(crate) fn collect_staged_incoming_launch_files(cache_dir: &std::path::Path) -> Vec<String> {
    let incoming_dir = cache_dir.join(INCOMING_LAUNCH_SUBDIR);
    let Ok(entries) = std::fs::read_dir(&incoming_dir) else {
        return Vec::new();
    };
    let mut collected: Vec<String> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if name.starts_with('.') || name.ends_with(".tmp") {
            continue;
        }
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_LAUNCH_FILE_BYTES {
            continue;
        }
        if !has_supported_launch_extension(&path) {
            continue;
        }
        if let Ok(canon) = std::fs::canonicalize(&path) {
            collected.push(canon.to_string_lossy().to_string());
        }
    }
    collected.sort();
    collected
}

pub(crate) fn ingest_staged_incoming_launch_files(app: &AppHandle, state: &AppState) {
    let Ok(cache_dir) = app.path().app_cache_dir() else {
        return;
    };
    let staged = collect_staged_incoming_launch_files(&cache_dir);
    if staged.is_empty() {
        return;
    }
    for item in &staged {
        allow_launch_file_in_fs_scope(app, item);
    }
    if let Ok(mut guard) = state.startup_launch_items.lock() {
        for item in staged {
            if guard.len() >= MAX_STARTUP_LAUNCH_ITEMS {
                break;
            }
            if !guard.contains(&item) {
                guard.push(item);
            }
        }
    }
}

pub(crate) fn delete_staged_incoming_launch_file(cache_dir: &std::path::Path, item: &str) {
    let incoming_dir = cache_dir.join(INCOMING_LAUNCH_SUBDIR);
    let Ok(canon_dir) = std::fs::canonicalize(&incoming_dir) else {
        return;
    };
    let item_path = std::path::Path::new(item);
    let Ok(meta) = std::fs::symlink_metadata(item_path) else {
        return;
    };
    if !meta.is_file() {
        return;
    }
    let Ok(canon_item) = std::fs::canonicalize(item_path) else {
        return;
    };
    if canon_item.starts_with(&canon_dir) && canon_item != canon_dir {
        let _ = std::fs::remove_file(&canon_item);
    }
}

fn allow_launch_file_in_fs_scope(app: &AppHandle, item: &str) {
    if item.to_ascii_lowercase().starts_with("humoco://")
        || humoco_market::normalize_share_link(item).is_some()
    {
        return;
    }
    let path = std::path::Path::new(item);
    if is_supported_launch_file(path) {
        if let Some(scope) = app.try_fs_scope() {
            let _ = scope.allow_file(path);
        }
    }
}

pub(crate) fn has_allow_multiple_flag<I, S>(args: I) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    args.into_iter()
        .any(|arg| arg.as_ref().trim() == "--allow-multiple")
}

pub(crate) fn extract_launch_items_from_args<I, S>(args: I) -> Vec<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    args.into_iter()
        .filter_map(|raw| {
            let trimmed = raw.as_ref().trim();
            if trimmed.is_empty() || trimmed.starts_with("--") {
                return None;
            }
            let lower = trimmed.to_ascii_lowercase();
            if lower.starts_with("https://hmon.me/") || lower.starts_with("humoco://") {
                return humoco_market::normalize_share_link(trimmed);
            }
            if lower.starts_with("file://") {
                if let Ok(parsed) = url::Url::parse(trimmed) {
                    if let Ok(path) = parsed.to_file_path() {
                        if is_supported_launch_file(&path) {
                            return Some(path.to_string_lossy().to_string());
                        }
                    }
                }
                return None;
            }
            if is_supported_launch_file(std::path::Path::new(trimmed)) {
                return Some(trimmed.to_string());
            }
            None
        })
        .collect()
}

fn push_and_emit_launch_items(app: &AppHandle, raw_items: Vec<String>) {
    let mut items = extract_launch_items_from_args(raw_items);
    items.truncate(MAX_STARTUP_LAUNCH_ITEMS);
    if !items.is_empty() {
        for item in &items {
            allow_launch_file_in_fs_scope(app, item);
        }
        let state = app.state::<AppState>();
        if let Ok(mut guard) = state.startup_launch_items.lock() {
            for item in &items {
                if guard.len() >= MAX_STARTUP_LAUNCH_ITEMS {
                    break;
                }
                if !guard.contains(item) {
                    guard.push(item.clone());
                }
            }
        }
        let _ = app.emit("humoco://launch-items", &items);
    }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) fn write_ipc_addr_file(
    path: &std::path::Path,
    addr: SocketAddr,
    token: &str,
) -> std::io::Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| std::path::Path::new("."));
    fs::create_dir_all(parent)?;
    let tmp_path = parent.join(format!("instance_ipc.addr.tmp.{}", uuid::Uuid::new_v4()));
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let write_res = (|| -> std::io::Result<()> {
        let mut file = opts.open(&tmp_path)?;
        let content = format!("{} {}\n", addr, token);
        file.write_all(content.as_bytes())?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    Ok(())
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) fn parse_ipc_addr_file(content: &str) -> Option<(SocketAddr, String)> {
    let mut parts = content.split_whitespace();
    let addr_str = parts.next()?;
    let token = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    let addr = addr_str.parse::<SocketAddr>().ok()?;
    if !addr.ip().is_loopback() {
        return None;
    }
    if token.len() != 32 || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Some((addr, token.to_string()))
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff: u8 = 0;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) fn parse_authenticated_ipc_frame(
    buf: &[u8],
    expected_token: &str,
) -> Option<Vec<String>> {
    let newline_pos = buf.iter().position(|&b| b == b'\n')?;
    let expected_header = format!("{}{}", INSTANCE_IPC_PREFIX, expected_token);
    if !constant_time_eq(&buf[..newline_pos], expected_header.as_bytes()) {
        return None;
    }
    let json_slice = &buf[newline_pos + 1..];
    let items = serde_json::from_slice::<Vec<String>>(json_slice).ok()?;
    if items.len() > MAX_STARTUP_LAUNCH_ITEMS {
        return None;
    }
    Some(items)
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) fn read_bounded_ipc_frame<R: Read>(
    stream: &mut R,
    max_bytes: usize,
    deadline: std::time::Instant,
) -> std::io::Result<Vec<u8>> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        if std::time::Instant::now() > deadline {
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "IPC frame read deadline exceeded",
            ));
        }
        match stream.read(&mut chunk) {
            Ok(0) => return Ok(buf),
            Ok(n) => {
                if buf.len().saturating_add(n) > max_bytes {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "IPC frame exceeds maximum allowed size",
                    ));
                }
                buf.extend_from_slice(&chunk[..n]);
            }
            Err(ref e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn try_forward_to_running_instance(ipc_addr_path: &std::path::Path, items: &[String]) -> bool {
    let Ok(addr_str) = fs::read_to_string(ipc_addr_path) else {
        return false;
    };
    let Some((addr, token)) = parse_ipc_addr_file(&addr_str) else {
        return false;
    };
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(150)) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_millis(250)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(250)));

    let capped_items = &items[..items.len().min(MAX_STARTUP_LAUNCH_ITEMS)];
    let Ok(payload) = serde_json::to_vec(capped_items) else {
        return false;
    };
    let header = format!("{}{}\n", INSTANCE_IPC_PREFIX, token);
    if stream.write_all(header.as_bytes()).is_err()
        || stream.write_all(&payload).is_err()
        || stream.shutdown(Shutdown::Write).is_err()
    {
        return false;
    }

    let mut ack = [0u8; 32];
    let Ok(n) = stream.read(&mut ack) else {
        return false;
    };
    n == INSTANCE_IPC_ACK.len() && &ack[..n] == INSTANCE_IPC_ACK
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn start_instance_ipc_listener(app_handle: AppHandle, ipc_addr_path: std::path::PathBuf) {
    let Ok(listener) = TcpListener::bind("127.0.0.1:0") else {
        return;
    };
    let Ok(local_addr) = listener.local_addr() else {
        return;
    };
    let mut token_bytes = [0u8; 16];
    rand::rngs::OsRng.fill_bytes(&mut token_bytes);
    let token = hex::encode(token_bytes);
    if write_ipc_addr_file(&ipc_addr_path, local_addr, &token).is_err() {
        return;
    }

    std::thread::spawn(move || {
        for stream_res in listener.incoming() {
            let Ok(mut stream) = stream_res else {
                continue;
            };
            let _ = stream.set_read_timeout(Some(Duration::from_millis(250)));
            let _ = stream.set_write_timeout(Some(Duration::from_millis(250)));
            let deadline = std::time::Instant::now() + Duration::from_millis(500);
            let Ok(buf) = read_bounded_ipc_frame(&mut stream, MAX_INSTANCE_IPC_BYTES, deadline)
            else {
                continue;
            };
            let Some(items) = parse_authenticated_ipc_frame(&buf, &token) else {
                continue;
            };
            if stream.write_all(INSTANCE_IPC_ACK).is_err() || stream.flush().is_err() {
                continue;
            }
            push_and_emit_launch_items(&app_handle, items);
        }
    });
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
pub(crate) fn format_linux_desktop_entry(exe_str: &str) -> Option<String> {
    if exe_str.is_empty() || exe_str.chars().any(|c| c.is_control()) {
        return None;
    }
    let mut escaped = String::with_capacity(exe_str.len());
    for ch in exe_str.chars() {
        match ch {
            '\\' => escaped.push_str("\\\\"),
            '"' => escaped.push_str("\\\""),
            '`' => escaped.push_str("\\`"),
            '$' => escaped.push_str("\\$"),
            '%' => escaped.push_str("%%"),
            _ => escaped.push(ch),
        }
    }
    Some(format!(
        "[Desktop Entry]\nType=Application\nName=Human Money\nExec=\"{}\" %u\nTerminal=false\nNoDisplay=true\nMimeType=x-scheme-handler/humoco;\n",
        escaped
    ))
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn register_os_url_scheme_best_effort() {
    #[cfg(target_os = "linux")]
    {
        std::thread::spawn(|| {
            let Ok(exe) = std::env::current_exe() else {
                return;
            };
            let Some(exe_str) = exe.to_str() else {
                return;
            };
            let Some(content) = format_linux_desktop_entry(exe_str) else {
                return;
            };
            let data_dir = std::env::var_os("XDG_DATA_HOME")
                .map(std::path::PathBuf::from)
                .or_else(|| {
                    std::env::var_os("HOME")
                        .map(|h| std::path::PathBuf::from(h).join(".local/share"))
                });
            let Some(applications_dir) = data_dir.map(|d| d.join("applications")) else {
                return;
            };
            if fs::create_dir_all(&applications_dir).is_err() {
                return;
            }
            let desktop_path = applications_dir.join("humoco-url-handler.desktop");
            let needs_write = fs::read_to_string(&desktop_path).ok().as_deref() != Some(&content);
            if needs_write && fs::write(&desktop_path, &content).is_err() {
                return;
            }
            let _ = std::process::Command::new("xdg-mime")
                .args([
                    "default",
                    "humoco-url-handler.desktop",
                    "x-scheme-handler/humoco",
                ])
                .status();
        });
    }
    #[cfg(target_os = "windows")]
    {
        std::thread::spawn(|| {
            let Ok(exe) = std::env::current_exe() else {
                return;
            };
            let Some(exe_str) = exe.to_str() else {
                return;
            };
            if exe_str.is_empty() || exe_str.chars().any(|c| c.is_control() || c == '"') {
                return;
            }
            let cmd_val = format!("\"{}\" \"%1\"", exe_str);
            let _ = std::process::Command::new("reg")
                .args([
                    "add",
                    r"HKCU\Software\Classes\humoco",
                    "/ve",
                    "/d",
                    "URL:HuMoCo Protocol",
                    "/f",
                ])
                .status();
            let _ = std::process::Command::new("reg")
                .args([
                    "add",
                    r"HKCU\Software\Classes\humoco",
                    "/v",
                    "URL Protocol",
                    "/d",
                    "",
                    "/f",
                ])
                .status();
            let _ = std::process::Command::new("reg")
                .args([
                    "add",
                    r"HKCU\Software\Classes\humoco\shell\open\command",
                    "/ve",
                    "/d",
                    &cmd_val,
                    "/f",
                ])
                .status();
        });
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    crate::logging::install_panic_hook();

    let builder = tauri::Builder::default()
        .setup(|app| {
            let raw_args: Vec<String> = std::env::args().skip(1).collect();
            let allow_multiple = has_allow_multiple_flag(&raw_args);
            let mut startup_items = extract_launch_items_from_args(&raw_args);
            if let Ok(cache_dir) = app.path().app_cache_dir() {
                let now_secs = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs();
                cleanup_startup_staging_dirs(&cache_dir, now_secs);
                for staged in collect_staged_incoming_launch_files(&cache_dir) {
                    if !startup_items.contains(&staged) {
                        startup_items.push(staged);
                    }
                }
            }
            startup_items.truncate(MAX_STARTUP_LAUNCH_ITEMS);

            // Get the application's data directory
            #[cfg(feature = "e2e-pilot")]
            let data_dir = match std::env::var("HUMOCO_DATA_DIR") {
                Ok(custom) if !custom.trim().is_empty() => std::path::PathBuf::from(custom.trim()),
                _ => app
                    .path()
                    .app_data_dir()
                    .expect("Failed to find app data directory"),
            };
            #[cfg(not(feature = "e2e-pilot"))]
            let data_dir = app
                .path()
                .app_data_dir()
                .expect("Failed to find app data directory");

            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            let ipc_addr_path = data_dir.join("instance_ipc.addr");

            if !allow_multiple {
                #[cfg(not(any(target_os = "android", target_os = "ios")))]
                if try_forward_to_running_instance(&ipc_addr_path, &startup_items) {
                    std::process::exit(0);
                }
            } else {
                info!(
                    "Multi-instance mode enabled (--allow-multiple); skipping single-instance IPC forwarding."
                );
            }

            info!(
                "App started: v{} ({}/{})",
                app.package_info().version,
                std::env::consts::OS,
                std::env::consts::ARCH
            );

            let wallet_path = data_dir.join("wallet_data");
            if !wallet_path.exists() {
                crate::services::fs_helpers::create_dir_all_restricted(&wallet_path)
                    .expect("Failed to create wallet data directory");
            }
            crate::services::fs_helpers::exclude_path_from_os_backup(&data_dir);
            crate::services::fs_helpers::exclude_path_from_os_backup(&wallet_path);
            if let Ok(config_dir) = app.path().app_config_dir() {
                if config_dir.exists() {
                    crate::services::fs_helpers::exclude_path_from_os_backup(&config_dir);
                }
            }
            log::debug!("Wallet data directory initialized");

            if let Err(e) = crate::commands::utils::sync_bundled_standards_in_dir(
                &data_dir.join("voucher_standards"),
                crate::services::common::BUNDLED_VOUCHER_STANDARD_ENTRIES,
            ) {
                log::warn!("Startup bundled standard sync failed: {}", e);
            }

            let service = AppService::new(&wallet_path).expect("Failed to create AppService");
            let app_state =
                AppState::new(service).with_session_lock_dir(data_dir.join("session_locks"));
            for item in &startup_items {
                allow_launch_file_in_fs_scope(app.handle(), item);
            }
            if let Ok(mut guard) = app_state.startup_launch_items.lock() {
                *guard = startup_items;
            }
            app.manage(app_state);
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            if !allow_multiple {
                start_instance_ipc_listener(app.handle().clone(), ipc_addr_path);
                register_os_url_scheme_best_effort();
            }
            crate::intent_reconciliation::spawn_intent_reconciliation_worker(app.handle().clone());
            crate::services::sync_coordinator::spawn_background_sync_coordinator(app.handle().clone());
            #[cfg(feature = "e2e-pilot")]
            crate::e2e_pilot::maybe_start(app.handle());

            Ok(())
        })
        .plugin(
            LogBuilder::default()
                .targets([
                    Target::new(TargetKind::Stdout),
                    Target::new(TargetKind::LogDir {
                        file_name: Some("human_money_app".into()),
                    }),
                ])
                .max_file_size(512 * 1024)
                .rotation_strategy(RotationStrategy::KeepSome(2))
                .level(LevelFilter::Debug)
                .filter(|metadata| {
                    crate::logging::should_log_record(
                        metadata.target(),
                        metadata.level(),
                        crate::logging::is_debug_logging_enabled(),
                    )
                })
                .timezone_strategy(TimezoneStrategy::UseLocal)
                .format(move |out, message, record| {
                    let now = Local::now();
                    let date = now.format("%Y-%m-%d");
                    let time = now.format("%H:%M:%S");
                    let target = crate::logging::compact_target(record.target());
                    out.finish(format_args!(
                        "[{date} {time}][{level}][{target}] {message}",
                        date = date,
                        time = time,
                        level = record.level(),
                        target = target,
                        message = message
                    ));
                })
                .build(),
        )
        // Add the new plugins here
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_opener::init());
    #[cfg(target_os = "android")]
    let builder = builder.plugin(crate::biometric::init_plugin());
    let app = builder
        .invoke_handler(tauri::generate_handler![
            list_profiles,
            create_profile,
            login,
            login_with_pin,
            login_with_biometric,
            get_profile_pin_status,
            get_session_status,
            unlock_session_with_pin,
            unlock_session_with_biometric,
            enable_profile_pin,
            disable_profile_pin,
            enable_profile_biometric,
            disable_profile_biometric,
            purge_retained_mnemonic,
            elevate_session_with_password,
            change_profile_password,
            recover_wallet_and_set_new_password,
            logout,
            delete_profile,
            rename_profile,
            verify_profile_password,
            handover_to_this_device,
            unlock_session,
            lock_session,
            refresh_session_activity,
            confirm_forward_clock_advance,
            generate_mnemonic,
            get_bip39_wordlist,
            get_voucher_standards,
            validate_mnemonic,
            get_local_instance_id,
            get_latest_logs,
            get_debug_logging,
            set_debug_logging,
            peek_startup_launch_items,
            ack_startup_launch_item,
            prepare_android_share_file,
            get_user_id,
            get_user_profile,
            get_total_balance_by_currency,
            get_endorsement_overview,
            get_creator_balances,
            get_voucher_summaries,
            get_voucher_details,
            get_active_asset_classes,
            create_new_voucher,
            confirm_restored_voucher_unspent,
            create_transfer_bundle,
            receive_bundle,
            reject_and_return_delayed_bundle,
            get_transaction_history,
            prepare_transfer_plan,
            get_app_config,
            patch_ui_preferences,
            patch_security_policy,
            get_reach_preset,
            get_storage_usage_summary,
            clear_local_cache,
            log_to_backend,
            // Multi-signature commands
            create_signing_request_bundle,
            open_voucher_signing_request,
            create_detached_signature_response_bundle,
            process_and_attach_signature,
            evaluate_signature_suitability,
            evaluate_guarantor_anchor_check,
            remove_voucher_signature,
            get_double_spend_conflicts,
            get_proof_of_double_spend,
            get_proof_id_for_voucher,
            check_reputation,
            set_conflict_local_override,
            get_event_history,
            parse_standard_toml,
            export_voucher_standard,
            inspect_voucher_standard_file,
            import_voucher_standard,
            delete_voucher_standard,
            // Address Book
            get_contacts,
            save_contact,
            delete_contact,
            get_my_quick_contact,
            encode_text_qr_svg,
            // Local LAN Peer Exchange
            start_local_peer_session,
            stop_local_peer_session,
            get_local_peer_session_status,
            sync_with_local_peer,
            // WalletSeal / Sync Locks
            check_voucher_l2_status,
            get_lock_protection_overview,
            set_lock_server_trust,
            refresh_lock_servers,
            prewarm_l2_checkout,
            create_guarantor_claim_bundle,
            abandon_dead_quorum_l2_intent,
            // HMNN v2+ Cooperative Cells
            list_hmnn_cells,
            join_hmnn_cell,
            refresh_hmnn_cell,
            switch_hmnn_primary_issuer,
            remove_hmnn_cell,
            // Integrity
            check_wallet_integrity,
            repair_wallet_integrity,
            export_double_spend_proof,
            import_double_spend_proof,
            endorse_conflict_resolution,
            // Wallet Backups
            probe_wallet_backup,
            export_wallet_backup_file,
            mark_wallet_backup_exported,
            sync_wallet_backup_folder,
            inspect_wallet_backup,
            restore_wallet_backup,
            get_backup_status,
            sync_backup,
            probe_sync_backup,
            preview_mnemonic_identity,
            stage_dropped_backup_bytes,
            reset_local_password_via_backup,
            reconcile_restored_wallet_l2,
            dismiss_wallet_sync_alert,
            // Web of Trust (WoT)
            get_wot_summary,
            get_wot_network_graph,
            get_wot_node_details,
            find_wot_path,
            set_wot_max_hops,
            export_wot_package,
            import_wot_package,
            evaluate_voucher_trust_preview,
            get_wot_providers,
            set_wot_provider_trust,
            remove_wot_provider,
            refresh_wot_provider_url,
            // Marketplace
            get_my_market_profile,
            save_my_market_profile,
            set_card_published,
            set_card_max_hops,
            upsert_ad,
            set_ad_published,
            renew_ad,
            delete_ad,
            get_ad_image,
            get_market_view,
            get_known_card_names,
            export_forward_card,
            resolve_card_recipient,
            import_contact_card,
            get_app_notices,
            mark_app_notices_read,
            clear_app_notices,
            mark_market_ads_seen,
            // Sync Services
            prepare_sync_setup,
            finalize_sync_setup,
            test_sync_connection,
            get_sync_admin_status,
            update_sync_admin_config,
            delete_sync_admin,
            revoke_own_sync_server,
            complete_own_sync_relocation,
            discover_available_syncs,
            probe_contact_syncs,
            set_selected_upload_syncs,
            sync_market_channels,
            update_network_status,
            wake_sync_coordinator,
            preview_contact_trust_change,
            probe_public_sync,
            probe_sync_or_list,
            save_public_sync,
            probe_sync_connect_candidate,
            start_background_pow_connect,
            get_sync_connect_status,
            recheck_pending_public_syncs,
            cancel_sync_connect,
            remove_public_sync,
            delete_public_sync_account,
            get_sync_overview_status,
            deposit_transfer_to_post,
            send_signing_request_via_post,
            get_sent_sign_requests,
            record_sent_sign_request,
            send_payment_request_via_post,
            send_resolution_endorsement_via_post,
            reply_detached_signature_via_post,
            accept_wot_handshake,
            start_message_thread_via_post,
            send_thread_reply_via_post,
            mark_message_thread_read,
            dismiss_message_thread,
            dismiss_pending_post_item,
            confirm_pending_post_payment,
            accept_pending_non_contact_payment,
            dismiss_pending_non_contact_payment,
            return_pending_non_contact_payment,
            unmute_post_sender,
            rotate_post_open_token,
            get_post_inbox_summary,
            sync_post_channels,
            export_profile_mnemonic,
            confirm_emergency_sheet_saved,
            get_recovery_protection_status,
            setup_social_recovery_guardians,
            revoke_social_recovery,
            start_social_recovery_session,
            get_active_recovery_session,
            cancel_social_recovery_session,
            import_guardian_recovery_reply,
            inspect_guardian_recovery_request,
            approve_guardian_recovery_request,
            complete_social_recovery,
            inspect_emergency_kit_uri,
            export_guardian_share_package,
            import_recovery_package,
            verify_recovery_rehearsal,
            snooze_recovery_rehearsal,
            export_sync_update_zip,
            get_update_settings,
            set_update_auto_check,
            check_for_updates,
            download_verified_update,
        ])
        .on_window_event(|window, event| {
            #[cfg(desktop)]
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                use std::sync::atomic::{AtomicBool, Ordering};
                static FLUSHING_CLOSE: AtomicBool = AtomicBool::new(false);
                if !FLUSHING_CLOSE.swap(true, Ordering::SeqCst) {
                    let app_handle = window.app_handle().clone();
                    let state = app_handle.state::<AppState>();
                    let needs_flush = state
                        .service
                        .try_lock()
                        .ok()
                        .and_then(|mut s| {
                            let (has_local_auto, has_active_sync) =
                                crate::services::sync_coordinator::resolve_auto_backup_targets(
                                    &state, &mut s,
                                );
                            let is_online = state.sync_control_snapshot().is_online;
                            if !has_local_auto && !(is_online && has_active_sync) {
                                return Some(false);
                            }
                            state
                                .get_or_load_internal_lifecycle(&mut s, None)
                                .ok()
                                .map(|lc| lc.critical_backup_pending || lc.backup_dirty)
                        })
                        .unwrap_or(false);
                    if needs_flush {
                        api.prevent_close();
                        let win = window.clone();
                        tauri::async_runtime::spawn(async move {
                            crate::services::sync_coordinator::flush_critical_backup_best_effort(
                                &app_handle,
                                std::time::Duration::from_secs(2),
                            )
                            .await;
                            let _ = win.close();
                            FLUSHING_CLOSE.store(false, Ordering::SeqCst);
                        });
                        return;
                    }
                    FLUSHING_CLOSE.store(false, Ordering::SeqCst);
                }
            }
            if let tauri::WindowEvent::DragDrop(drag_event) = event {
                let target_label = window.label();
                match drag_event {
                    tauri::DragDropEvent::Enter { paths, .. } => {
                        if !paths.is_empty() {
                            let _ = window.emit_to(
                                target_label,
                                "humoco://native-file-drop",
                                NativeFileDropEvent::Enter,
                            );
                        }
                    }
                    tauri::DragDropEvent::Leave => {
                        let _ = window.emit_to(
                            target_label,
                            "humoco://native-file-drop",
                            NativeFileDropEvent::Leave,
                        );
                    }
                    tauri::DragDropEvent::Drop { paths, .. } => {
                        if let Some(payload) =
                            classify_native_drop_paths(paths, MAX_LAUNCH_FILE_BYTES)
                        {
                            if let NativeFileDropEvent::Drop {
                                path: Some(ref file_path),
                                ..
                            } = payload
                            {
                                if let Some(scope) = window.try_fs_scope() {
                                    let _ = scope.allow_file(std::path::Path::new(file_path));
                                }
                            }
                            let _ = window.emit_to(
                                target_label,
                                "humoco://native-file-drop",
                                payload,
                            );
                        }
                    }
                    tauri::DragDropEvent::Over { .. } => {}
                    _ => {}
                }
            }
        })
        .build(tauri::generate_context!())
        .expect("error while building tauri application");

    app.run(|_app_handle, _event| {
        #[cfg(any(target_os = "macos", target_os = "ios", target_os = "android"))]
        if let tauri::RunEvent::Opened { urls } = _event {
            let items: Vec<String> = urls.into_iter().map(|u| u.to_string()).collect();
            push_and_emit_launch_items(_app_handle, items);
        }
    });
}

#[cfg(test)]
mod launch_tests {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    use super::{
        constant_time_eq, format_linux_desktop_entry, parse_authenticated_ipc_frame,
        parse_ipc_addr_file, read_bounded_ipc_frame, write_ipc_addr_file,
    };
    use super::{
        extract_launch_items_from_args, has_allow_multiple_flag, MAX_LAUNCH_FILE_BYTES,
        MAX_STARTUP_LAUNCH_ITEMS,
    };

    struct TempDirGuard(std::path::PathBuf);

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn test_has_allow_multiple_flag() {
        assert!(has_allow_multiple_flag(["--allow-multiple"]));
        assert!(has_allow_multiple_flag([
            "  --allow-multiple ",
            "humoco://pay?to=did:key:abc"
        ]));
        assert!(!has_allow_multiple_flag(["--allow-multiple=true"]));
        assert!(!has_allow_multiple_flag(["--other", "sample.transfer"]));
        assert!(!has_allow_multiple_flag::<[&str; 0], &str>([]));
    }

    #[test]
    fn test_extract_launch_items_accepts_humoco_links_and_file_urls() {
        let dir = TempDirGuard(
            std::env::temp_dir().join(format!("launch-args-{}", uuid::Uuid::new_v4())),
        );
        std::fs::create_dir_all(&dir.0).unwrap();
        let file_path = dir.0.join("sample.transfer");
        std::fs::write(&file_path, b"dummy").unwrap();
        let file_url = url::Url::from_file_path(&file_path).unwrap().to_string();

        let upper_path = dir.0.join("UPPER.HMCARD");
        std::fs::write(&upper_path, b"card").unwrap();

        let sub_dir = dir.0.join("dir.transfer");
        std::fs::create_dir_all(&sub_dir).unwrap();

        let exact_max_path = dir.0.join("exact_max.humoco");
        std::fs::File::create(&exact_max_path)
            .unwrap()
            .set_len(MAX_LAUNCH_FILE_BYTES)
            .unwrap();

        let over_max_path = dir.0.join("over_max.humoco");
        std::fs::File::create(&over_max_path)
            .unwrap()
            .set_len(MAX_LAUNCH_FILE_BYTES + 1)
            .unwrap();

        let txt_path = dir.0.join("secret.txt");
        std::fs::write(&txt_path, b"secret").unwrap();
        let json_path = dir.0.join("keys.json");
        std::fs::write(&json_path, b"{}").unwrap();
        let extless_path = dir.0.join("passwd");
        std::fs::write(&extless_path, b"root").unwrap();
        let txt_url = url::Url::from_file_path(&txt_path).unwrap().to_string();

        let extracted = extract_launch_items_from_args([
            "",
            "   ",
            "  humoco://pay?to=did:key:abc&amount=5 ",
            "HUMOCO://RECOVERY-REPLY?v=1&data=xyz",
            &file_url,
            file_path.to_str().unwrap(),
            upper_path.to_str().unwrap(),
            exact_max_path.to_str().unwrap(),
            over_max_path.to_str().unwrap(),
            sub_dir.to_str().unwrap(),
            txt_path.to_str().unwrap(),
            json_path.to_str().unwrap(),
            extless_path.to_str().unwrap(),
            &txt_url,
            "--allow-multiple",
            "--some-flag",
            "/nonexistent/path/to/file.transfer",
        ]);

        assert_eq!(extracted.len(), 6);
        assert_eq!(extracted[0], "humoco://pay?to=did:key:abc&amount=5");
        assert_eq!(extracted[1], "humoco://recovery-reply?v=1&data=xyz");
        assert_eq!(extracted[2], file_path.to_string_lossy());
        assert_eq!(extracted[3], file_path.to_string_lossy());
        assert_eq!(extracted[4], upper_path.to_string_lossy());
        assert_eq!(extracted[5], exact_max_path.to_string_lossy());
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    #[test]
    fn test_constant_time_eq_semantics() {
        assert!(constant_time_eq(b"", b""));
        assert!(constant_time_eq(b"secret-token", b"secret-token"));
        assert!(!constant_time_eq(b"abc", b"abcd"));
        assert!(!constant_time_eq(&[0x00, 0xFF], &[0x00, 0xFE]));
        assert!(!constant_time_eq(&[0x01], &[0x00]));
        assert!(!constant_time_eq(&[0x00; 4], &[0x00, 0x00, 0x01, 0x00]));
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    #[test]
    fn test_ipc_addr_file_parse_and_atomic_write() {
        let valid_token = "0123456789abcdef0123456789abcdef";
        // Non-loopback IP rejected
        assert!(parse_ipc_addr_file(&format!("192.168.1.10:12345 {}", valid_token)).is_none());
        // Missing token rejected
        assert!(parse_ipc_addr_file("127.0.0.1:12345").is_none());
        // Malformed token (wrong length / non-hex) rejected
        assert!(parse_ipc_addr_file("127.0.0.1:12345 deadbeef").is_none());
        assert!(parse_ipc_addr_file("127.0.0.1:12345 zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz").is_none());
        // Extra trailing field rejected
        assert!(parse_ipc_addr_file(&format!("127.0.0.1:12345 {} extra", valid_token)).is_none());

        let dir =
            TempDirGuard(std::env::temp_dir().join(format!("ipc-addr-{}", uuid::Uuid::new_v4())));
        let path = dir.0.join("instance_ipc.addr");
        let addr: std::net::SocketAddr = "127.0.0.1:45678".parse().unwrap();
        write_ipc_addr_file(&path, addr, valid_token).unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        let raw = std::fs::read_to_string(&path).unwrap();
        let (parsed_addr, parsed_token) = parse_ipc_addr_file(&raw).unwrap();
        assert_eq!(parsed_addr, addr);
        assert_eq!(parsed_token, valid_token);
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    #[test]
    fn test_parse_authenticated_ipc_frame_and_bounded_reader() {
        struct InterruptedOnceReader {
            data: Vec<u8>,
            offset: usize,
            interrupted: bool,
        }
        impl std::io::Read for InterruptedOnceReader {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                if !self.interrupted {
                    self.interrupted = true;
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::Interrupted,
                        "transient signal",
                    ));
                }
                let rem = self.data.len() - self.offset;
                if rem == 0 {
                    return Ok(0);
                }
                let n = rem.min(buf.len());
                buf[..n].copy_from_slice(&self.data[self.offset..self.offset + n]);
                self.offset += n;
                Ok(n)
            }
        }
        struct BrokenPipeReader;
        impl std::io::Read for BrokenPipeReader {
            fn read(&mut self, _buf: &mut [u8]) -> std::io::Result<usize> {
                Err(std::io::Error::new(
                    std::io::ErrorKind::BrokenPipe,
                    "pipe broken",
                ))
            }
        }

        let token = "abcdef0123456789abcdef0123456789";
        let wrong_token = "11111111111111111111111111111111";
        let payload = serde_json::to_vec(&vec!["humoco://pay?to=did:key:zAlice"]).unwrap();

        let mut valid_frame = format!("HUMOCO_IPC_V1 {}\n", token).into_bytes();
        valid_frame.extend_from_slice(&payload);
        assert_eq!(
            parse_authenticated_ipc_frame(&valid_frame, token).unwrap(),
            vec!["humoco://pay?to=did:key:zAlice".to_string()]
        );

        // Wrong token, missing newline, and invalid JSON rejected
        assert!(parse_authenticated_ipc_frame(&valid_frame, wrong_token).is_none());
        assert!(parse_authenticated_ipc_frame(
            format!("HUMOCO_IPC_V1 {}", token).as_bytes(),
            token
        )
        .is_none());
        assert!(parse_authenticated_ipc_frame(
            format!("HUMOCO_IPC_V1 {}\n{{not-json", token).as_bytes(),
            token
        )
        .is_none());

        // Missing token (legacy header) rejected
        let mut legacy_frame = b"HUMOCO_IPC_V1\n".to_vec();
        legacy_frame.extend_from_slice(&payload);
        assert!(parse_authenticated_ipc_frame(&legacy_frame, token).is_none());

        // Exact MAX_STARTUP_LAUNCH_ITEMS boundary is accepted; +1 is rejected
        let exact_max: Vec<String> = (0..MAX_STARTUP_LAUNCH_ITEMS)
            .map(|i| format!("humoco://pay?i={i}"))
            .collect();
        let mut max_frame = format!("HUMOCO_IPC_V1 {}\n", token).into_bytes();
        max_frame.extend_from_slice(&serde_json::to_vec(&exact_max).unwrap());
        assert_eq!(
            parse_authenticated_ipc_frame(&max_frame, token).unwrap(),
            exact_max
        );

        let too_many: Vec<String> = (0..=MAX_STARTUP_LAUNCH_ITEMS)
            .map(|i| format!("humoco://pay?i={i}"))
            .collect();
        let mut big_frame = format!("HUMOCO_IPC_V1 {}\n", token).into_bytes();
        big_frame.extend_from_slice(&serde_json::to_vec(&too_many).unwrap());
        assert!(parse_authenticated_ipc_frame(&big_frame, token).is_none());

        // Bounded reader accepts exact max_bytes, retries Interrupted, fails BrokenPipe, rejects oversized & expired deadline
        let exact_bytes = vec![0x42u8; 64];
        let mut exact_cursor = std::io::Cursor::new(exact_bytes.clone());
        let read_exact = read_bounded_ipc_frame(
            &mut exact_cursor,
            64,
            std::time::Instant::now() + std::time::Duration::from_secs(5),
        )
        .unwrap();
        assert_eq!(read_exact, exact_bytes);

        let mut interrupted_reader = InterruptedOnceReader {
            data: b"resumed-payload".to_vec(),
            offset: 0,
            interrupted: false,
        };
        let resumed = read_bounded_ipc_frame(
            &mut interrupted_reader,
            64,
            std::time::Instant::now() + std::time::Duration::from_secs(5),
        )
        .unwrap();
        assert_eq!(resumed, b"resumed-payload");

        let broken_err = read_bounded_ipc_frame(
            &mut BrokenPipeReader,
            64,
            std::time::Instant::now() + std::time::Duration::from_secs(5),
        )
        .unwrap_err();
        assert_eq!(broken_err.kind(), std::io::ErrorKind::BrokenPipe);

        let mut cursor = std::io::Cursor::new(vec![b'a'; 128]);
        let err = read_bounded_ipc_frame(
            &mut cursor,
            64,
            std::time::Instant::now() + std::time::Duration::from_secs(5),
        )
        .unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);

        let mut cursor2 = std::io::Cursor::new(b"abc".to_vec());
        let timeout_err = read_bounded_ipc_frame(
            &mut cursor2,
            64,
            std::time::Instant::now() - std::time::Duration::from_secs(1),
        )
        .unwrap_err();
        assert_eq!(timeout_err.kind(), std::io::ErrorKind::TimedOut);
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    #[test]
    fn test_format_linux_desktop_entry_rejects_control_and_escapes() {
        assert!(format_linux_desktop_entry("/tmp/app\nExec=sh").is_none());
        assert!(format_linux_desktop_entry("/tmp/app\r").is_none());
        assert!(format_linux_desktop_entry("").is_none());

        let entry = format_linux_desktop_entry(r#"/opt/hu"mo\co/$bin/`x`/%f"#).unwrap();
        assert!(entry.contains(r#"Exec="/opt/hu\"mo\\co/\$bin/\`x\`/%%f" %u"#));

        let plain = format_linux_desktop_entry("/opt/humoco/app").unwrap();
        assert!(plain.starts_with("[Desktop Entry]\n"));
        assert!(plain.contains("Name=Human Money\n"));
        assert!(plain.contains("Exec=\"/opt/humoco/app\" %u\n"));
        assert!(plain.contains("MimeType=x-scheme-handler/humoco;\n"));
    }

    #[test]
    fn test_collect_and_delete_staged_incoming_launch_files_enforces_containment() {
        let dir = TempDirGuard(
            std::env::temp_dir().join(format!("incoming-launch-{}", uuid::Uuid::new_v4())),
        );
        let cache_dir = &dir.0;
        let incoming_dir = cache_dir.join(super::INCOMING_LAUNCH_SUBDIR);
        std::fs::create_dir_all(&incoming_dir).unwrap();

        let outside_file = cache_dir.join("outside.transfer");
        std::fs::write(&outside_file, b"outside").unwrap();

        let tmp_file = incoming_dir.join("1000-uuid.tmp");
        std::fs::write(&tmp_file, b"partial").unwrap();

        let unsupported_file = incoming_dir.join("1000-uuid.txt");
        std::fs::write(&unsupported_file, b"plain").unwrap();

        let valid_a = incoming_dir.join("1000-a.transfer");
        std::fs::write(&valid_a, b"transfer-a").unwrap();
        let valid_b = incoming_dir.join("2000-b.hmcard");
        std::fs::write(&valid_b, b"card-b").unwrap();

        #[cfg(unix)]
        {
            let link_path = incoming_dir.join("3000-link.transfer");
            std::os::unix::fs::symlink(&outside_file, &link_path).unwrap();
        }

        let collected = super::collect_staged_incoming_launch_files(cache_dir);
        assert_eq!(collected.len(), 2);
        assert_eq!(
            collected[0],
            std::fs::canonicalize(&valid_a).unwrap().to_string_lossy()
        );
        assert_eq!(
            collected[1],
            std::fs::canonicalize(&valid_b).unwrap().to_string_lossy()
        );

        // Deleting an outside path MUST be refused
        super::delete_staged_incoming_launch_file(
            cache_dir,
            outside_file.to_string_lossy().as_ref(),
        );
        assert!(
            outside_file.is_file(),
            "outside file must never be deleted by launch ack"
        );

        // Deleting a staged file inside incoming_launch removes only that file
        super::delete_staged_incoming_launch_file(cache_dir, &collected[0]);
        assert!(!valid_a.exists());
        assert!(valid_b.is_file());
    }

    #[test]
    fn test_classify_native_drop_paths_validates_files_caps_and_deep_links() {
        // Empty slice is ignored (macOS spurious empty Drop guard)
        assert!(super::classify_native_drop_paths(&[], MAX_LAUNCH_FILE_BYTES).is_none());

        let dir = TempDirGuard(
            std::env::temp_dir().join(format!("native-drop-{}", uuid::Uuid::new_v4())),
        );
        std::fs::create_dir_all(&dir.0).unwrap();

        let sub_dir = dir.0.join("folder.transfer");
        std::fs::create_dir_all(&sub_dir).unwrap();

        let too_large = dir.0.join("huge.transfer");
        std::fs::File::create(&too_large)
            .unwrap()
            .set_len(MAX_LAUNCH_FILE_BYTES + 1)
            .unwrap();

        let exact_limit = dir.0.join("exact.transfer");
        std::fs::File::create(&exact_limit)
            .unwrap()
            .set_len(MAX_LAUNCH_FILE_BYTES)
            .unwrap();

        let valid_file = dir.0.join("ok.transfer");
        std::fs::write(&valid_file, b"{}").unwrap();

        // Directory rejected
        assert_eq!(
            super::classify_native_drop_paths(
                std::slice::from_ref(&sub_dir),
                MAX_LAUNCH_FILE_BYTES
            ),
            Some(super::NativeFileDropEvent::Drop {
                path: None,
                deep_link: None,
                rejection: Some("not_a_file"),
            })
        );

        // Oversized file rejected
        assert_eq!(
            super::classify_native_drop_paths(
                std::slice::from_ref(&too_large),
                MAX_LAUNCH_FILE_BYTES
            ),
            Some(super::NativeFileDropEvent::Drop {
                path: None,
                deep_link: None,
                rejection: Some("too_large"),
            })
        );

        // File at exact MAX_LAUNCH_FILE_BYTES boundary accepted
        assert_eq!(
            super::classify_native_drop_paths(
                std::slice::from_ref(&exact_limit),
                MAX_LAUNCH_FILE_BYTES
            ),
            Some(super::NativeFileDropEvent::Drop {
                path: Some(exact_limit.to_string_lossy().to_string()),
                deep_link: None,
                rejection: None,
            })
        );

        // Skips invalid leading entry and accepts valid file within cap
        assert_eq!(
            super::classify_native_drop_paths(
                &[sub_dir.clone(), valid_file.clone()],
                MAX_LAUNCH_FILE_BYTES
            ),
            Some(super::NativeFileDropEvent::Drop {
                path: Some(valid_file.to_string_lossy().to_string()),
                deep_link: None,
                rejection: None,
            })
        );

        // Capped at MAX_NATIVE_DROP_PATHS: valid file after cap is ignored
        let mut capped = vec![sub_dir.clone(); super::MAX_NATIVE_DROP_PATHS];
        capped.push(valid_file.clone());
        assert_eq!(
            super::classify_native_drop_paths(&capped, MAX_LAUNCH_FILE_BYTES),
            Some(super::NativeFileDropEvent::Drop {
                path: None,
                deep_link: None,
                rejection: Some("not_a_file"),
            })
        );

        // UTF-8 multi-byte char straddling byte index 9 (e.g. "müller" -> 'ü' at bytes 8..10) must never panic
        let umlaut_dir = dir.0.join("müller");
        std::fs::create_dir_all(&umlaut_dir).unwrap();
        let umlaut_file = umlaut_dir.join("ok.transfer");
        std::fs::write(&umlaut_file, b"{}").unwrap();
        assert_eq!(
            super::classify_native_drop_paths(
                std::slice::from_ref(&umlaut_file),
                MAX_LAUNCH_FILE_BYTES
            ),
            Some(super::NativeFileDropEvent::Drop {
                path: Some(umlaut_file.to_string_lossy().to_string()),
                deep_link: None,
                rejection: None,
            })
        );
        let synthetic_umlaut = std::path::PathBuf::from("/Users/müller/ok.transfer");
        assert_eq!(
            super::classify_native_drop_paths(
                std::slice::from_ref(&synthetic_umlaut),
                MAX_LAUNCH_FILE_BYTES
            ),
            Some(super::NativeFileDropEvent::Drop {
                path: None,
                deep_link: None,
                rejection: Some("unreadable"),
            })
        );

        // humoco:// URI-list forwarded as normalized canonical deep link
        let deep = std::path::PathBuf::from("  HUMOCO://pay?to=did:key:abc  ");
        assert_eq!(
            super::classify_native_drop_paths(std::slice::from_ref(&deep), MAX_LAUNCH_FILE_BYTES),
            Some(super::NativeFileDropEvent::Drop {
                path: None,
                deep_link: Some("humoco://pay?to=did:key:abc".to_string()),
                rejection: None,
            })
        );
        // Valid hmon.me share link normalizes to canonical humoco://; excluded /kit is rejected.
        let web_sync = std::path::PathBuf::from(
            "https://hmon.me/sync#dXJsPWh0dHBzJTNBJTJGJTJGcG9zdGZhY2guZXhhbXBsZS5vcmc",
        );
        assert_eq!(
            super::classify_native_drop_paths(
                std::slice::from_ref(&web_sync),
                MAX_LAUNCH_FILE_BYTES
            ),
            Some(super::NativeFileDropEvent::Drop {
                path: None,
                deep_link: Some("humoco://sync?url=https%3A%2F%2Fpostfach.example.org".to_string()),
                rejection: None,
            })
        );
        let excluded_kit = std::path::PathBuf::from("https://hmon.me/kit#dj0xJmVudD0wMA");
        assert_eq!(
            super::classify_native_drop_paths(
                std::slice::from_ref(&excluded_kit),
                MAX_LAUNCH_FILE_BYTES
            ),
            Some(super::NativeFileDropEvent::Drop {
                path: None,
                deep_link: None,
                rejection: Some("unreadable"),
            })
        );
    }
}

mod checkout;
