use crate::models::{FrontendError, MnemonicLanguage, VoucherStandardInfo};
use crate::services::common::BUNDLED_VOUCHER_STANDARD_ENTRIES;
use crate::services::fs_helpers::{
    create_dir_all_restricted, is_safe_filename_component, read_regular_file_bounded,
};
use crate::state::AppState;
use human_money_core::app_service::AppService;
use human_money_core::models::voucher_standard_definition::VoucherStandardDefinition;
use log::{debug, error, info, warn};
use std::collections::HashMap;
use std::fs;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::Manager;

const MAX_STANDARD_TOML_BYTES: usize = 1024 * 1024;
const MAX_FRONTEND_LOG_MESSAGE_CHARS: usize = 2048;
const MAX_LATEST_LOGS_BYTES: usize = 512 * 1024;
pub(crate) const SHARE_OUT_SUBDIR: &str = "share_out";
pub(crate) const MAX_SHARE_FILE_BYTES: usize = 20 * 1024 * 1024;
pub(crate) const SHARE_OUT_TTL_SECS: u64 = 30 * 60;
pub(crate) const SHARE_OUT_STARTUP_TTL_SECS: u64 = 15 * 60;
pub(crate) const SHARE_OUT_MAX_ENTRIES: usize = 10;
pub(crate) const SHARE_OUT_MAX_TOTAL_BYTES: u64 = 20 * 1024 * 1024;
const MAX_SHARE_FILENAME_LEN: usize = 96;

#[tauri::command]
pub fn generate_mnemonic(
    word_count: u32,
    language: MnemonicLanguage,
) -> Result<String, FrontendError> {
    info!(
        "Generating a new {}-word mnemonic in language {:?}",
        word_count, language
    );
    let core_language = language.into();
    AppService::generate_mnemonic(word_count, core_language).map_err(FrontendError::from)
}

#[tauri::command]
pub fn validate_mnemonic(
    mnemonic: String,
    language: MnemonicLanguage,
) -> Result<(), FrontendError> {
    debug!("Validating mnemonic with language {:?}...", language);
    let core_language = language.into();
    AppService::validate_mnemonic(&mnemonic, core_language).map_err(FrontendError::from)
}

fn write_atomic_standard_toml(target_path: &Path, content: &str) -> Result<(), String> {
    if let Some(parent) = target_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create standard directory: {}", e))?;
    }
    let tmp_path = target_path.with_extension(format!("toml.tmp.{}", uuid::Uuid::new_v4()));
    let write_res = (|| -> std::io::Result<()> {
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)?;
        f.write_all(content.as_bytes())?;
        f.sync_all()?;
        Ok(())
    })();
    if let Err(e) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("Failed to write standard file: {}", e));
    }
    if let Err(e) = fs::rename(&tmp_path, target_path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("Failed to install standard file: {}", e));
    }
    Ok(())
}

/// Seeds bundled standards on first run (`standards_dir` missing/empty) and safely updates
/// **only already-installed** bundled standards in-place when `logic_hash` matches and
/// `bundled.mutable.revision > installed.mutable.revision`. Explicitly deleted standards are
/// never recreated, and higher local revisions are never downgraded.
const SEEDED_BUNDLED_MARKER_FILE: &str = ".seeded_bundled_slugs";

fn load_seeded_bundled_slugs(standards_dir: &Path) -> std::collections::BTreeSet<String> {
    let marker_path = standards_dir.join(SEEDED_BUNDLED_MARKER_FILE);
    fs::read_to_string(marker_path)
        .map(|raw| {
            raw.lines()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn save_seeded_bundled_slugs(
    standards_dir: &Path,
    slugs: &std::collections::BTreeSet<String>,
) -> Result<(), String> {
    let marker_path = standards_dir.join(SEEDED_BUNDLED_MARKER_FILE);
    let mut content = slugs.iter().cloned().collect::<Vec<_>>().join("\n");
    if !content.is_empty() {
        content.push('\n');
    }
    write_atomic_standard_toml(&marker_path, &content)
}

pub(crate) fn sync_bundled_standards_in_dir(
    standards_dir: &Path,
    bundled: &[(&str, &str)],
) -> Result<(), String> {
    let dir_exists = standards_dir.exists();
    let mut installed_by_uuid: HashMap<String, (std::path::PathBuf, String, u64, bool)> =
        HashMap::new();
    let mut has_any_standard = false;

    if dir_exists {
        let entries = fs::read_dir(standards_dir).map_err(|e| {
            format!(
                "Could not read existing standards directory '{}': {}",
                standards_dir.display(),
                e
            )
        })?;
        for entry in entries.flatten() {
            let sub_path = entry.path();
            if !fs::symlink_metadata(&sub_path).is_ok_and(|m| m.file_type().is_dir()) {
                continue;
            }
            let toml_path = sub_path.join("standard.toml");
            if !toml_path.is_file() {
                continue;
            }
            has_any_standard = true;
            if let Ok(bytes) = read_regular_file_bounded(&toml_path, MAX_STANDARD_TOML_BYTES) {
                if let Ok(raw) = String::from_utf8(bytes) {
                    if let Ok((def, logic_hash)) = VoucherStandardDefinition::from_toml(&raw) {
                        installed_by_uuid.insert(
                            def.immutable.identity.uuid.clone(),
                            (
                                toml_path,
                                logic_hash,
                                def.mutable.revision,
                                def.immutable.features.test_only,
                            ),
                        );
                    }
                }
            }
        }
    }

    let mut seeded_slugs = if dir_exists {
        load_seeded_bundled_slugs(standards_dir)
    } else {
        std::collections::BTreeSet::new()
    };
    let mut seeded_changed = false;

    if !dir_exists || !has_any_standard {
        fs::create_dir_all(standards_dir)
            .map_err(|e| format!("Failed to create standards directory in app data: {}", e))?;
        for &(slug, raw_toml) in bundled {
            if !is_safe_filename_component(slug) {
                continue;
            }
            write_atomic_standard_toml(&standards_dir.join(slug).join("standard.toml"), raw_toml)?;
            seeded_changed |= seeded_slugs.insert(slug.to_string());
        }
        if seeded_changed || !standards_dir.join(SEEDED_BUNDLED_MARKER_FILE).exists() {
            save_seeded_bundled_slugs(standards_dir, &seeded_slugs)?;
        }
        return Ok(());
    }

    for &(slug, raw_toml) in bundled {
        let Ok((bundled_def, bundled_logic_hash)) = VoucherStandardDefinition::from_toml(raw_toml)
        else {
            continue;
        };
        let uuid = &bundled_def.immutable.identity.uuid;
        if let Some((installed_path, installed_logic_hash, installed_rev, installed_test_only)) =
            installed_by_uuid.get(uuid)
        {
            seeded_changed |= seeded_slugs.insert(slug.to_string());
            let should_replace = crate::services::common::should_bundled_replace_installed(
                installed_logic_hash,
                *installed_rev,
                *installed_test_only,
                &bundled_logic_hash,
                bundled_def.mutable.revision,
                bundled_def.immutable.features.test_only,
            );
            if should_replace {
                write_atomic_standard_toml(installed_path, raw_toml)?;
                if *installed_logic_hash != bundled_logic_hash {
                    warn!(
                        "Refreshed bundled test_only voucher standard '{}' ({}) after immutable hash change",
                        slug, uuid
                    );
                }
            } else if *installed_logic_hash != bundled_logic_hash {
                warn!(
                    "Preserving installed voucher standard '{}' ({}): immutable hash differs from bundled definition",
                    slug, uuid
                );
            }
        } else if !seeded_slugs.contains(slug) && is_safe_filename_component(slug) {
            write_atomic_standard_toml(&standards_dir.join(slug).join("standard.toml"), raw_toml)?;
            seeded_changed |= seeded_slugs.insert(slug.to_string());
        }
    }
    if seeded_changed {
        save_seeded_bundled_slugs(standards_dir, &seeded_slugs)?;
    }

    Ok(())
}

#[tauri::command]
pub fn get_voucher_standards(
    app: tauri::AppHandle,
) -> Result<Vec<VoucherStandardInfo>, FrontendError> {
    debug!("Loading voucher standards from app data directory");

    let app_data_dir = app
        .path()
        .app_data_dir()
        .map_err(|e| FrontendError::from(e.to_string()))?;
    let standards_dir_in_data = app_data_dir.join("voucher_standards");

    sync_bundled_standards_in_dir(&standards_dir_in_data, BUNDLED_VOUCHER_STANDARD_ENTRIES)
        .map_err(FrontendError::from)?;

    let standards = load_voucher_standards_from_dir(&standards_dir_in_data)?;

    debug!(
        "Loaded {} voucher standard(s): {:?}",
        standards.len(),
        standards.iter().map(|s| &s.id).collect::<Vec<_>>()
    );
    Ok(standards)
}

pub(crate) fn load_voucher_standards_from_dir(
    standards_dir_in_data: &Path,
) -> Result<Vec<VoucherStandardInfo>, FrontendError> {
    let mut standards = Vec::new();
    let entries = fs::read_dir(standards_dir_in_data).map_err(|e| {
        FrontendError::from(format!(
            "Failed to read standards directory '{}': {}",
            standards_dir_in_data.display(),
            e
        ))
    })?;

    for entry in entries.flatten() {
        let path = entry.path();
        if !fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_dir()) {
            continue;
        }
        let Some(standard_id) = path
            .file_name()
            .and_then(|s| s.to_str())
            .map(str::to_string)
        else {
            warn!("Skipping non-UTF-8 standard directory");
            continue;
        };
        if !is_safe_filename_component(&standard_id) {
            warn!("Skipping unsafe standard directory ID: '{}'", standard_id);
            continue;
        }
        let toml_path = path.join("standard.toml");
        if matches!(
            fs::symlink_metadata(&toml_path),
            Err(ref e) if e.kind() == std::io::ErrorKind::NotFound
        ) {
            continue;
        }
        let bytes = match read_regular_file_bounded(&toml_path, MAX_STANDARD_TOML_BYTES) {
            Ok(b) => b,
            Err(e) => {
                warn!(
                    "Skipping unreadable standard '{}': {}",
                    standard_id, e.message
                );
                continue;
            }
        };
        let content = match String::from_utf8(bytes) {
            Ok(s) => s,
            Err(e) => {
                warn!("Skipping non-UTF-8 standard '{}': {}", standard_id, e);
                continue;
            }
        };
        let display_name = match human_money_core::models::voucher_standard_definition::VoucherStandardDefinition::from_toml(&content) {
            Ok((def, _)) => def.immutable.identity.name.clone(),
            Err(e) => {
                warn!("Skipping unparseable standard TOML for '{}': {}", standard_id, e);
                continue;
            }
        };

        standards.push(VoucherStandardInfo {
            id: standard_id,
            display_name,
            content,
        });
    }

    standards.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(standards)
}

#[tauri::command]
pub fn get_bip39_wordlist(language: MnemonicLanguage) -> Vec<&'static str> {
    debug!(
        "Fetching BIP-39 wordlist for language {:?} for frontend.",
        language
    );
    let core_language = language.into();
    AppService::get_mnemonic_wordlist(core_language)
}

pub(crate) fn sanitize_frontend_log_message(message: &str) -> String {
    message
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(MAX_FRONTEND_LOG_MESSAGE_CHARS)
        .collect()
}

#[tauri::command]
pub async fn log_to_backend(level: String, message: String) -> Result<(), FrontendError> {
    let sanitized = sanitize_frontend_log_message(&message);
    match level.as_str() {
        "debug" => debug!("[Frontend]: {}", sanitized),
        "info" => info!("[Frontend]: {}", sanitized),
        "warn" => warn!("[Frontend]: {}", sanitized),
        "error" => error!("[Frontend]: {}", sanitized),
        _ => info!("[Frontend]: {}", sanitized),
    }
    Ok(())
}

#[tauri::command]
pub fn get_local_instance_id(app: tauri::AppHandle) -> Result<String, FrontendError> {
    crate::services::fs_helpers::resolve_or_create_local_instance_id(&app)
        .map_err(FrontendError::from)
}

fn read_log_tail_bounded_with_truncation(
    log_file_path: &Path,
    max_bytes: usize,
) -> Result<(String, bool), FrontendError> {
    let meta = match fs::symlink_metadata(log_file_path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((String::new(), false)),
        Err(e) => {
            return Err(FrontendError::from(format!(
                "Failed to inspect log file: {}",
                e
            )))
        }
    };
    if !meta.file_type().is_file() {
        return Err(FrontendError::from(
            "Log file path is not a regular file".to_string(),
        ));
    }

    let mut file = fs::File::open(log_file_path)
        .map_err(|e| FrontendError::from(format!("Failed to read log file: {}", e)))?;
    let file_len = meta.len();
    let max_u64 = max_bytes as u64;
    let truncated = max_u64 > 0 && file_len > max_u64;
    if truncated {
        file.seek(SeekFrom::Start(file_len - max_u64))
            .map_err(|e| FrontendError::from(format!("Failed to seek log file: {}", e)))?;
    }

    let mut buf = Vec::new();
    file.take(max_u64.max(1))
        .read_to_end(&mut buf)
        .map_err(|e| FrontendError::from(format!("Failed to read log file: {}", e)))?;
    if max_bytes == 0 {
        return Ok((String::new(), file_len > 0));
    }

    let mut start = 0usize;
    if truncated {
        // Advance past any partial leading UTF-8 continuation bytes.
        while start < buf.len() && (buf[start] & 0b1100_0000) == 0b1000_0000 {
            start += 1;
        }
    }
    let text = String::from_utf8_lossy(&buf[start..]);
    if truncated {
        if let Some(nl_pos) = text.find('\n') {
            return Ok((text[nl_pos + 1..].to_string(), true));
        }
    }
    Ok((text.into_owned(), truncated))
}

pub(crate) fn read_log_tail_bounded(
    log_file_path: &Path,
    max_bytes: usize,
) -> Result<String, FrontendError> {
    read_log_tail_bounded_with_truncation(log_file_path, max_bytes).map(|(text, _)| text)
}

pub(crate) fn read_combined_log_tail_bounded(
    log_dir: &Path,
    base_name: &str,
    max_bytes: usize,
) -> Result<String, FrontendError> {
    if max_bytes == 0 {
        return Ok(String::new());
    }

    let active_path = log_dir.join(format!("{base_name}.log"));
    let (active_tail, active_truncated) =
        read_log_tail_bounded_with_truncation(&active_path, max_bytes)?;
    if active_truncated || active_tail.len() >= max_bytes {
        return Ok(active_tail);
    }

    let prefix = format!("{base_name}_");
    let mut rotated_candidates: Vec<(String, std::path::PathBuf)> = Vec::new();
    if let Ok(entries) = fs::read_dir(log_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_file()) {
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if let Some(suffix) = name
                .strip_prefix(&prefix)
                .and_then(|s| s.strip_suffix(".log"))
            {
                if !suffix.is_empty() {
                    rotated_candidates.push((suffix.to_string(), path));
                }
            }
        }
    }
    rotated_candidates.sort_by(|a, b| a.0.cmp(&b.0));

    let Some((_, newest_rotated)) = rotated_candidates.pop() else {
        return Ok(active_tail);
    };

    if active_tail.is_empty() {
        return read_log_tail_bounded(&newest_rotated, max_bytes);
    }

    let remaining = max_bytes
        .saturating_sub(active_tail.len())
        .saturating_sub(1);
    if remaining == 0 {
        return Ok(active_tail);
    }
    let rotated_tail = read_log_tail_bounded(&newest_rotated, remaining)?;
    if rotated_tail.is_empty() {
        return Ok(active_tail);
    }

    let mut combined = String::with_capacity(rotated_tail.len() + active_tail.len() + 1);
    combined.push_str(&rotated_tail);
    if !rotated_tail.ends_with('\n') {
        combined.push('\n');
    }
    combined.push_str(&active_tail);
    Ok(combined)
}

#[tauri::command]
pub fn get_latest_logs(app: tauri::AppHandle) -> Result<String, FrontendError> {
    let log_dir = app
        .path()
        .app_log_dir()
        .map_err(|e| FrontendError::from(e.to_string()))?;
    let body = read_combined_log_tail_bounded(&log_dir, "human_money_app", MAX_LATEST_LOGS_BYTES)?;
    if body.is_empty() {
        return Ok(String::new());
    }
    let header = crate::logging::format_diagnostics_header(
        &app.package_info().version.to_string(),
        crate::logging::is_debug_logging_enabled(),
    );
    let compacted = crate::logging::compact_consecutive_log_entries(&body);
    Ok(format!("{}{}", header, compacted))
}

#[tauri::command]
pub fn get_debug_logging() -> bool {
    crate::logging::is_debug_logging_enabled()
}

#[tauri::command]
pub fn set_debug_logging(enabled: bool) -> bool {
    crate::logging::set_debug_logging_enabled(enabled)
}

pub(crate) fn peek_startup_launch_items_from_state(
    state: &AppState,
) -> Result<Vec<String>, FrontendError> {
    let guard = state
        .startup_launch_items
        .lock()
        .map_err(|_| FrontendError::from("Startup launch items unavailable".to_string()))?;
    Ok(guard.clone())
}

pub(crate) fn ack_startup_launch_item_from_state(
    state: &AppState,
    item: &str,
) -> Result<bool, FrontendError> {
    let mut guard = state
        .startup_launch_items
        .lock()
        .map_err(|_| FrontendError::from("Startup launch items unavailable".to_string()))?;
    if let Some(pos) = guard.iter().position(|existing| existing == item) {
        guard.remove(pos);
        Ok(true)
    } else {
        Ok(false)
    }
}

pub(crate) fn sanitize_share_filename(raw: &str) -> String {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or(raw).trim();
    let mut cleaned: String = base
        .chars()
        .filter(|c| *c != '\0')
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    while cleaned.contains("..") {
        cleaned = cleaned.replace("..", ".");
    }
    let trimmed = cleaned.trim_start_matches('.');
    let mut out = if trimmed.is_empty() {
        "humoco-export.humoco".to_string()
    } else {
        trimmed.to_string()
    };
    if out.len() > MAX_SHARE_FILENAME_LEN {
        if let Some(dot_idx) = out.rfind('.') {
            let ext = &out[dot_idx..];
            if ext.len() <= 16 && dot_idx > 0 {
                let stem_max = MAX_SHARE_FILENAME_LEN.saturating_sub(ext.len()).max(1);
                let stem = &out[..stem_max.min(dot_idx)];
                out = format!("{}{}", stem, ext);
            } else {
                out.truncate(MAX_SHARE_FILENAME_LEN);
            }
        } else {
            out.truncate(MAX_SHARE_FILENAME_LEN);
        }
    }
    out
}

pub(crate) fn parse_epoch_prefix_or_mtime(path: &Path, fallback_mtime: Option<SystemTime>) -> u64 {
    if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
        if let Some((prefix, _)) = name.split_once('-') {
            if !prefix.is_empty() && prefix.bytes().all(|b| b.is_ascii_digit()) {
                if let Ok(parsed) = prefix.parse::<u64>() {
                    return parsed;
                }
            }
        }
    }
    fallback_mtime
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn dir_regular_bytes(dir: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let mut total = 0u64;
    for entry in entries.flatten() {
        let p = entry.path();
        if let Ok(meta) = fs::symlink_metadata(&p) {
            if meta.is_file() {
                total = total.saturating_add(meta.len());
            }
        }
    }
    total
}

pub(crate) fn cleanup_share_out_dir(
    share_root: &Path,
    now_secs: u64,
    ttl_secs: u64,
    max_entries: usize,
    max_total_bytes: u64,
) {
    let Ok(entries) = fs::read_dir(share_root) else {
        return;
    };
    let mut remaining: Vec<(u64, u64, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.is_dir() {
            let _ = fs::remove_file(&path);
            continue;
        }
        let created_secs = parse_epoch_prefix_or_mtime(&path, meta.modified().ok());
        if now_secs.saturating_sub(created_secs) >= ttl_secs {
            let _ = fs::remove_dir_all(&path);
            continue;
        }
        let size = dir_regular_bytes(&path);
        remaining.push((created_secs, size, path));
    }

    remaining.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.2.cmp(&b.2)));
    let mut total_bytes: u64 = remaining
        .iter()
        .fold(0u64, |acc, item| acc.saturating_add(item.1));
    let mut idx = 0usize;
    while (remaining.len().saturating_sub(idx) > max_entries || total_bytes > max_total_bytes)
        && idx < remaining.len()
    {
        let (_, size, ref path) = remaining[idx];
        let _ = fs::remove_dir_all(path);
        total_bytes = total_bytes.saturating_sub(size);
        idx += 1;
    }
}

pub(crate) fn stage_share_file_in_dir(
    cache_dir: &Path,
    bytes: &[u8],
    raw_filename: &str,
    now_secs: u64,
) -> Result<String, FrontendError> {
    if bytes.is_empty() {
        return Err(FrontendError::from("Share payload is empty".to_string()));
    }
    if bytes.len() > MAX_SHARE_FILE_BYTES {
        return Err(FrontendError::from(
            "Share payload exceeds maximum allowed size (20 MiB)".to_string(),
        ));
    }

    let share_root = cache_dir.join(SHARE_OUT_SUBDIR);
    create_dir_all_restricted(&share_root).map_err(|e| FrontendError::from(e.to_string()))?;
    cleanup_share_out_dir(
        &share_root,
        now_secs,
        SHARE_OUT_TTL_SECS,
        SHARE_OUT_MAX_ENTRIES.saturating_sub(1),
        SHARE_OUT_MAX_TOTAL_BYTES.saturating_sub(bytes.len() as u64),
    );

    let slot_name = format!("{}-{}", now_secs, uuid::Uuid::new_v4());
    let slot_dir = share_root.join(&slot_name);
    create_dir_all_restricted(&slot_dir).map_err(|e| FrontendError::from(e.to_string()))?;

    let filename = sanitize_share_filename(raw_filename);
    let target_path = slot_dir.join(&filename);
    let tmp_path = slot_dir.join(format!(".{}.tmp.{}", filename, uuid::Uuid::new_v4()));

    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let write_res = (|| -> std::io::Result<()> {
        let mut f = opts.open(&tmp_path)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        fs::rename(&tmp_path, &target_path)?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        let _ = fs::remove_dir_all(&slot_dir);
        return Err(FrontendError::from(err.to_string()));
    }

    Ok(format!("{}/{}", slot_name, filename))
}

#[tauri::command]
pub fn prepare_android_share_file(
    bytes: Vec<u8>,
    filename: String,
    app: tauri::AppHandle,
) -> Result<String, FrontendError> {
    let cache_dir = app
        .path()
        .app_cache_dir()
        .map_err(|e| FrontendError::from(e.to_string()))?;
    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    stage_share_file_in_dir(&cache_dir, &bytes, &filename, now_secs)
}

#[tauri::command]
pub fn peek_startup_launch_items(
    app: tauri::AppHandle,
    state: tauri::State<AppState>,
) -> Result<Vec<String>, FrontendError> {
    crate::ingest_staged_incoming_launch_files(&app, &state);
    peek_startup_launch_items_from_state(&state)
}

#[tauri::command]
pub fn ack_startup_launch_item(
    item: String,
    app: tauri::AppHandle,
    state: tauri::State<AppState>,
) -> Result<bool, FrontendError> {
    let removed = ack_startup_launch_item_from_state(&state, &item)?;
    if removed {
        if let Ok(cache_dir) = app.path().app_cache_dir() {
            crate::delete_staged_incoming_launch_file(&cache_dir, &item);
        }
    }
    Ok(removed)
}

#[cfg(test)]
mod launch_queue_tests {
    use super::{ack_startup_launch_item_from_state, peek_startup_launch_items_from_state};
    use crate::services::fs_helpers::TempDirGuard;
    use crate::test_support::{create_test_state, setup_test_app, temp_test_dir, ALICE_PHRASE};

    #[test]
    fn h9_peek_is_non_destructive_and_ack_removes_first_matching_fifo_item() {
        let dir_guard = TempDirGuard(temp_test_dir("h9_launch_queue"));
        let service = setup_test_app(&dir_guard.0, "Alice", ALICE_PHRASE, "pw123");
        let state = create_test_state(service);
        {
            let mut guard = state.startup_launch_items.lock().unwrap();
            *guard = vec![
                "humoco://pay?to=did:key:zAlice".to_string(),
                "/tmp/payment.transfer".to_string(),
            ];
        }

        // Peeking twice never clears the pending launch queue
        let first_peek = peek_startup_launch_items_from_state(&state).unwrap();
        let second_peek = peek_startup_launch_items_from_state(&state).unwrap();
        assert_eq!(first_peek.len(), 2);
        assert_eq!(first_peek, second_peek);

        // Acking removes only the acknowledged item in FIFO order
        assert!(ack_startup_launch_item_from_state(&state, &first_peek[0]).unwrap());
        assert!(!ack_startup_launch_item_from_state(&state, &first_peek[0]).unwrap());
        assert_eq!(
            peek_startup_launch_items_from_state(&state).unwrap(),
            vec!["/tmp/payment.transfer".to_string()]
        );

        assert!(ack_startup_launch_item_from_state(&state, "/tmp/payment.transfer").unwrap());
        assert!(peek_startup_launch_items_from_state(&state)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn s11_f7_standards_isolation_log_sanitization_and_bounded_tail() {
        let dir_guard = TempDirGuard(temp_test_dir("s11_f7_utils"));
        let dir = &dir_guard.0;
        let valid_toml = human_money_core::BUILTIN_MINUTO_V1_TOML;

        std::fs::create_dir_all(dir.join("zeta_std")).unwrap();
        std::fs::write(dir.join("zeta_std/standard.toml"), valid_toml).unwrap();

        std::fs::create_dir_all(dir.join("alpha_std")).unwrap();
        std::fs::write(dir.join("alpha_std/standard.toml"), valid_toml).unwrap();

        std::fs::create_dir_all(dir.join("broken_std")).unwrap();
        std::fs::write(dir.join("broken_std/standard.toml"), b"\xff\xfe\xfd").unwrap();

        std::fs::create_dir_all(dir.join("corrupt_toml")).unwrap();
        std::fs::write(dir.join("corrupt_toml/standard.toml"), "not = [valid").unwrap();

        std::fs::create_dir_all(dir.join("oversized_std")).unwrap();
        std::fs::write(
            dir.join("oversized_std/standard.toml"),
            vec![b'a'; super::MAX_STANDARD_TOML_BYTES + 64],
        )
        .unwrap();

        let loaded = super::load_voucher_standards_from_dir(dir).unwrap();
        let ids: Vec<&str> = loaded.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, vec!["alpha_std", "zeta_std"]);

        // Log message sanitization strips control/newlines and caps to 2048 chars
        let dirty = format!("ok\r\n[FAKE]: forged\x07 {}", "ä".repeat(2500));
        let clean = super::sanitize_frontend_log_message(&dirty);
        assert!(!clean.contains('\r'));
        assert!(!clean.contains('\n'));
        assert!(!clean.contains('\x07'));
        assert_eq!(clean.chars().count(), super::MAX_FRONTEND_LOG_MESSAGE_CHARS);

        // Log tail reading caps bytes cleanly on multi-byte lines
        let log_path = dir.join("app.log");
        let line = format!("LINE {}\n", "ä".repeat(400));
        let mut big = String::new();
        while big.len() < 1024 * 1024 {
            big.push_str(&line);
        }
        std::fs::write(&log_path, &big).unwrap();
        let tail = super::read_log_tail_bounded(&log_path, super::MAX_LATEST_LOGS_BYTES).unwrap();
        assert!(tail.len() <= super::MAX_LATEST_LOGS_BYTES);
        assert!(tail.ends_with(&line));
        assert!(tail.starts_with("LINE "));

        #[cfg(unix)]
        {
            let link_path = dir.join("link.log");
            std::os::unix::fs::symlink(&log_path, &link_path).unwrap();
            let link_err = super::read_log_tail_bounded(&link_path, super::MAX_LATEST_LOGS_BYTES)
                .expect_err("Symlink log path must be rejected");
            assert_eq!(link_err.message, "Log file path is not a regular file");
        }
    }

    #[test]
    fn test_read_log_tail_bounded_edge_cases() {
        let dir_guard = TempDirGuard(temp_test_dir("utils_read_log_tail_edges"));
        let dir = &dir_guard.0;

        assert_eq!(
            super::read_log_tail_bounded(&dir.join("missing.log"), 1024).unwrap(),
            ""
        );

        let dir_err = super::read_log_tail_bounded(dir, 1024)
            .expect_err("Directory path must be rejected as non-regular file");
        assert_eq!(dir_err.message, "Log file path is not a regular file");

        let exact_path = dir.join("exact.log");
        let content = "first\nsecond\n";
        std::fs::write(&exact_path, content).unwrap();
        assert_eq!(super::read_log_tail_bounded(&exact_path, 0).unwrap(), "");
        assert_eq!(
            super::read_log_tail_bounded(&exact_path, content.len()).unwrap(),
            content
        );

        let not_dir_err = super::read_log_tail_bounded(&exact_path.join("child.log"), 1024)
            .expect_err("Path under a regular file must fail metadata inspection");
        assert!(
            not_dir_err
                .message
                .starts_with("Failed to inspect log file:"),
            "unexpected error: {}",
            not_dir_err.message
        );

        // Slice offset lands inside a 2-byte 'ä' sequence before "\ntail\n".
        let utf8_path = dir.join("utf8.log");
        let utf8_body = format!("prefix\n{}\ntail\n", "ä".repeat(10));
        std::fs::write(&utf8_path, utf8_body.as_bytes()).unwrap();
        let tail_len = "\ntail\n".len();
        let cropped = super::read_log_tail_bounded(&utf8_path, tail_len + 3).unwrap();
        assert_eq!(cropped, "tail\n");

        // Without '\n', leading UTF-8 continuation bytes after seek must still be dropped.
        let no_nl_path = dir.join("utf8_no_nl.log");
        std::fs::write(&no_nl_path, "ä".repeat(5).as_bytes()).unwrap();
        let no_nl_cropped = super::read_log_tail_bounded(&no_nl_path, 5).unwrap();
        assert_eq!(no_nl_cropped, "ää");
    }

    #[test]
    fn test_read_combined_log_tail_bounded_merges_newest_rotated_file_and_ignores_symlinks() {
        let dir_guard = TempDirGuard(temp_test_dir("utils_combined_log_tail"));
        let dir = &dir_guard.0;

        assert_eq!(
            super::read_combined_log_tail_bounded(dir, "human_money_app", 256).unwrap(),
            ""
        );

        let older_rotated = dir.join("human_money_app_2026-11-28_09-00-00.log");
        let newer_rotated = dir.join("human_money_app_2026-11-28_10-00-00.log");
        let active = dir.join("human_money_app.log");
        std::fs::write(&older_rotated, "OLD_ENTRY\n").unwrap();
        std::fs::write(&newer_rotated, "ROTATED_1\nROTATED_2\n").unwrap();
        std::fs::write(&active, "ACTIVE_1\n").unwrap();

        #[cfg(unix)]
        {
            let link_rotated = dir.join("human_money_app_9999-12-31_23-59-59.log");
            std::os::unix::fs::symlink(&older_rotated, &link_rotated).unwrap();
        }

        let combined = super::read_combined_log_tail_bounded(dir, "human_money_app", 64).unwrap();
        assert!(combined.contains("ROTATED_1\nROTATED_2\n"));
        assert!(combined.ends_with("ACTIVE_1\n"));
        assert!(!combined.contains("OLD_ENTRY"));
        assert!(combined.len() <= 64);

        // When active file is truncated (even if active_tail.len() < max_bytes because a partial
        // leading line was stripped), rotated files must NEVER be stitched before the gap.
        std::fs::write(&newer_rotated, "ROT_2\n").unwrap();
        std::fs::write(&active, "ACTIVE_ENTRY_123456\n".repeat(5)).unwrap();
        let active_only =
            super::read_combined_log_tail_bounded(dir, "human_money_app", 50).unwrap();
        assert!(!active_only.contains("ROT_2"));
        assert!(active_only.len() <= 50);
        assert!(active_only.ends_with("ACTIVE_ENTRY_123456\n"));
    }

    fn render_signed_standard_toml(
        base_toml: &str,
        def: &human_money_core::models::voucher_standard_definition::VoucherStandardDefinition,
    ) -> String {
        let sig = &def.signature.as_ref().expect("signed standard").signature;
        base_toml
            .lines()
            .map(|line| {
                if line.starts_with("issuer_id = ") {
                    format!("issuer_id = \"{}\"", def.immutable.identity.issuer_id)
                } else if line.starts_with("uuid = ") {
                    format!("uuid = \"{}\"", def.immutable.identity.uuid)
                } else if line.starts_with("unit = ") {
                    format!("unit = \"{}\"", def.immutable.blueprint.unit)
                } else if line.starts_with("test_only = ") {
                    format!("test_only = {}", def.immutable.features.test_only)
                } else if line.starts_with("revision = ") {
                    format!("revision = {}", def.mutable.revision)
                } else if line.starts_with("signature = ") {
                    format!("signature = \"{}\"", sig)
                } else {
                    line.to_string()
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn test_sync_bundled_standards_in_dir_lifecycle_invariants() {
        let dir_guard = TempDirGuard(temp_test_dir("utils_sync_bundled_standards"));
        let standards_dir = dir_guard.0.join("voucher_standards");

        let real_entry = super::BUNDLED_VOUCHER_STANDARD_ENTRIES[0];
        let (parsed_real, _) =
            human_money_core::models::voucher_standard_definition::VoucherStandardDefinition::from_toml(real_entry.1)
                .expect("bundled standard must parse");

        // Sign valid rev-1, rev-3, and rev-2 variants sharing the same UUID and immutable rules
        let (def_rev1, hash_rev1) =
            human_money_core::test_utils::create_custom_standard(&parsed_real, |s| {
                s.mutable.revision = 1;
            });
        let (def_rev3, hash_rev3) =
            human_money_core::test_utils::create_custom_standard(&parsed_real, |s| {
                s.mutable.revision = 3;
            });
        let (def_rev2, _hash_rev2) =
            human_money_core::test_utils::create_custom_standard(&parsed_real, |s| {
                s.mutable.revision = 2;
            });
        let toml_rev1 = render_signed_standard_toml(real_entry.1, &def_rev1);
        let toml_rev3 = render_signed_standard_toml(real_entry.1, &def_rev3);
        let toml_rev2 = render_signed_standard_toml(real_entry.1, &def_rev2);
        assert_eq!(
            def_rev1.immutable.identity.uuid,
            def_rev3.immutable.identity.uuid
        );
        assert_eq!(hash_rev1, hash_rev3);

        // 1. Fresh dir -> seeds bundled entries cleanly
        let second_entry = ("demo_minuto", human_money_core::BUILTIN_MINUTO_V1_TOML);
        let (parsed_second, _) =
            human_money_core::models::voucher_standard_definition::VoucherStandardDefinition::from_toml(second_entry.1)
                .unwrap();
        super::sync_bundled_standards_in_dir(
            &standards_dir,
            &[(real_entry.0, toml_rev1.as_str()), second_entry],
        )
        .unwrap();
        assert!(standards_dir
            .join(real_entry.0)
            .join("standard.toml")
            .is_file());
        assert!(standards_dir
            .join(second_entry.0)
            .join("standard.toml")
            .is_file());

        // 1b. Existing but empty directory must still be seeded
        let empty_dir = dir_guard.0.join("empty_voucher_standards");
        std::fs::create_dir_all(&empty_dir).unwrap();
        super::sync_bundled_standards_in_dir(&empty_dir, &[(real_entry.0, toml_rev1.as_str())])
            .unwrap();
        assert!(empty_dir.join(real_entry.0).join("standard.toml").is_file());

        // 2. Delete second standard deliberately; keep first -> deleted standard stays deleted
        std::fs::remove_dir_all(standards_dir.join(second_entry.0)).unwrap();
        super::sync_bundled_standards_in_dir(
            &standards_dir,
            &[(real_entry.0, toml_rev1.as_str()), second_entry],
        )
        .unwrap();
        assert!(
            !standards_dir.join(second_entry.0).exists(),
            "explicitly deleted bundled standard '{}' ({}) must stay deleted",
            second_entry.0,
            parsed_second.immutable.identity.uuid
        );

        // 3. Matching logic_hash with newer bundled revision -> upgrades installed file in place
        super::sync_bundled_standards_in_dir(&standards_dir, &[(real_entry.0, toml_rev3.as_str())])
            .unwrap();
        let upgraded_raw =
            std::fs::read_to_string(standards_dir.join(real_entry.0).join("standard.toml"))
                .unwrap();
        let (upgraded_def, upgraded_hash) =
            human_money_core::models::voucher_standard_definition::VoucherStandardDefinition::from_toml(&upgraded_raw)
                .unwrap();
        assert_eq!(
            upgraded_def.immutable.identity.uuid,
            def_rev1.immutable.identity.uuid
        );
        assert_eq!(upgraded_hash, hash_rev1);
        assert_eq!(upgraded_def.mutable.revision, 3);

        // 4. Older bundled revision never downgrades installed higher revision
        super::sync_bundled_standards_in_dir(&standards_dir, &[(real_entry.0, toml_rev2.as_str())])
            .unwrap();
        let after_downgrade_raw =
            std::fs::read_to_string(standards_dir.join(real_entry.0).join("standard.toml"))
                .unwrap();
        let (after_downgrade_def, _) =
            human_money_core::models::voucher_standard_definition::VoucherStandardDefinition::from_toml(&after_downgrade_raw)
                .unwrap();
        assert_eq!(after_downgrade_def.mutable.revision, 3);

        // 5. Real (non-test_only) standard with same UUID and changed immutable rule NEVER overwrites
        let real_slug = "real_community";
        let (real_base, real_base_hash) =
            human_money_core::test_utils::create_custom_standard(&parsed_real, |s| {
                s.immutable.identity.uuid = "11111111-2222-4333-8444-555555555555".to_string();
                s.immutable.features.test_only = false;
                s.mutable.revision = 1;
            });
        let real_base_toml = render_signed_standard_toml(real_entry.1, &real_base);
        let real_dir = standards_dir.join(real_slug);
        std::fs::create_dir_all(&real_dir).unwrap();
        std::fs::write(real_dir.join("standard.toml"), &real_base_toml).unwrap();

        let (def_conflict, hash_conflict) =
            human_money_core::test_utils::create_custom_standard(&real_base, |s| {
                s.mutable.revision = 5;
                s.immutable.blueprint.unit = "HijackedUnit".to_string();
                s.immutable.features.test_only = false;
            });
        assert_ne!(hash_conflict, real_base_hash);
        let toml_conflict = render_signed_standard_toml(real_entry.1, &def_conflict);
        super::sync_bundled_standards_in_dir(
            &standards_dir,
            &[(real_slug, toml_conflict.as_str())],
        )
        .unwrap();
        let after_conflict_raw = std::fs::read_to_string(real_dir.join("standard.toml")).unwrap();
        let (after_conflict_def, after_conflict_hash) =
            human_money_core::models::voucher_standard_definition::VoucherStandardDefinition::from_toml(&after_conflict_raw)
                .unwrap();
        assert_eq!(after_conflict_def.mutable.revision, 1);
        assert_eq!(after_conflict_hash, real_base_hash);
        assert_eq!(after_conflict_def.immutable.blueprint.unit, "Taler");
    }

    #[test]
    fn test_sync_bundled_standards_refreshes_test_only_hash_and_keeps_deleted() {
        let dir_guard = TempDirGuard(temp_test_dir("utils_sync_bundled_test_only_refresh"));
        let standards_dir = dir_guard.0.join("voucher_standards");

        let real_entry = super::BUNDLED_VOUCHER_STANDARD_ENTRIES[0];
        let (parsed_real, orig_hash) =
            human_money_core::models::voucher_standard_definition::VoucherStandardDefinition::from_toml(real_entry.1)
                .expect("bundled standard must parse");
        assert!(parsed_real.immutable.features.test_only);

        let deleted_entry = ("demo_minuto", human_money_core::BUILTIN_MINUTO_V1_TOML);
        super::sync_bundled_standards_in_dir(&standards_dir, &[real_entry, deleted_entry]).unwrap();
        std::fs::remove_dir_all(standards_dir.join(deleted_entry.0)).unwrap();

        // Bundled test_only standard with same UUID and changed immutable hash refreshes cleanly
        let (test_refreshed_def, test_refreshed_hash) =
            human_money_core::test_utils::create_custom_standard(&parsed_real, |s| {
                s.immutable.features.test_only = true;
                s.mutable.revision = 1;
                s.immutable.blueprint.unit = "NewTestTaler".to_string();
            });
        assert_ne!(test_refreshed_hash, orig_hash);
        let toml_test_refreshed = render_signed_standard_toml(real_entry.1, &test_refreshed_def);
        super::sync_bundled_standards_in_dir(
            &standards_dir,
            &[(real_entry.0, toml_test_refreshed.as_str())],
        )
        .unwrap();
        let after_test_refresh_raw =
            std::fs::read_to_string(standards_dir.join(real_entry.0).join("standard.toml"))
                .unwrap();
        let (after_test_refresh_def, after_test_refresh_hash) =
            human_money_core::models::voucher_standard_definition::VoucherStandardDefinition::from_toml(&after_test_refresh_raw)
                .unwrap();
        assert!(after_test_refresh_def.immutable.features.test_only);
        assert_eq!(after_test_refresh_hash, test_refreshed_hash);
        assert_eq!(
            after_test_refresh_def.immutable.blueprint.unit,
            "NewTestTaler"
        );

        // Mixed test_only combinations must preserve the installed standard.
        let (non_test_bundled_def, _) =
            human_money_core::test_utils::create_custom_standard(&after_test_refresh_def, |s| {
                s.immutable.features.test_only = false;
                s.mutable.revision = 2;
                s.immutable.blueprint.unit = "NonTestBundled".to_string();
            });
        let toml_non_test_bundled =
            render_signed_standard_toml(real_entry.1, &non_test_bundled_def);
        super::sync_bundled_standards_in_dir(
            &standards_dir,
            &[(real_entry.0, toml_non_test_bundled.as_str())],
        )
        .unwrap();
        let after_mixed_1_raw =
            std::fs::read_to_string(standards_dir.join(real_entry.0).join("standard.toml"))
                .unwrap();
        let (after_mixed_1_def, after_mixed_1_hash) =
            human_money_core::models::voucher_standard_definition::VoucherStandardDefinition::from_toml(&after_mixed_1_raw)
                .unwrap();
        assert_eq!(after_mixed_1_hash, after_test_refresh_hash);
        assert_eq!(after_mixed_1_def.immutable.blueprint.unit, "NewTestTaler");

        // Switch installed to non-test_only; a test_only bundled standard with different hash must NOT overwrite it.
        let real_path = standards_dir.join(real_entry.0).join("standard.toml");
        std::fs::write(&real_path, &toml_non_test_bundled).unwrap();
        super::sync_bundled_standards_in_dir(
            &standards_dir,
            &[(real_entry.0, toml_test_refreshed.as_str())],
        )
        .unwrap();
        let after_mixed_2_raw = std::fs::read_to_string(&real_path).unwrap();
        let (after_mixed_2_def, _) =
            human_money_core::models::voucher_standard_definition::VoucherStandardDefinition::from_toml(&after_mixed_2_raw)
                .unwrap();
        assert!(!after_mixed_2_def.immutable.features.test_only);
        assert_eq!(after_mixed_2_def.immutable.blueprint.unit, "NonTestBundled");

        // Seed a test_only standard once, then delete it explicitly -> it must stay deleted even when bundled hash changes.
        let (deleted_test_def, _) =
            human_money_core::test_utils::create_custom_standard(&parsed_real, |s| {
                s.immutable.identity.uuid = "dddddddd-1111-4222-8333-444444444444".to_string();
                s.immutable.features.test_only = true;
                s.immutable.blueprint.unit = "OldDeletedTest".to_string();
            });
        let deleted_test_toml = render_signed_standard_toml(real_entry.1, &deleted_test_def);
        super::sync_bundled_standards_in_dir(
            &standards_dir,
            &[
                (real_entry.0, toml_non_test_bundled.as_str()),
                ("deleted_test", deleted_test_toml.as_str()),
            ],
        )
        .unwrap();
        assert!(standards_dir.join("deleted_test").is_dir());
        std::fs::remove_dir_all(standards_dir.join("deleted_test")).unwrap();
        super::sync_bundled_standards_in_dir(
            &standards_dir,
            &[
                (real_entry.0, toml_non_test_bundled.as_str()),
                ("deleted_test", deleted_test_toml.as_str()),
            ],
        )
        .unwrap();
        assert!(!standards_dir.join("deleted_test").exists());
        let (deleted_test_changed_def, _) =
            human_money_core::test_utils::create_custom_standard(&deleted_test_def, |s| {
                s.immutable.blueprint.unit = "NewDeletedTest".to_string();
            });
        let deleted_test_changed_toml =
            render_signed_standard_toml(real_entry.1, &deleted_test_changed_def);
        super::sync_bundled_standards_in_dir(
            &standards_dir,
            &[
                (real_entry.0, toml_non_test_bundled.as_str()),
                ("deleted_test", deleted_test_changed_toml.as_str()),
            ],
        )
        .unwrap();
        assert!(!standards_dir.join("deleted_test").exists());

        // Original deleted entry stays deleted too.
        assert!(!standards_dir.join(deleted_entry.0).exists());
        super::sync_bundled_standards_in_dir(
            &standards_dir,
            &[(real_entry.0, toml_test_refreshed.as_str()), deleted_entry],
        )
        .unwrap();
        assert!(!standards_dir.join(deleted_entry.0).exists());
    }

    #[test]
    fn share_staging_sanitizes_filenames_and_enforces_30m_ttl_and_20mib_cap() {
        let dir_guard = TempDirGuard(temp_test_dir("share_staging"));
        let cache_dir = &dir_guard.0;

        // 1. Path traversal & null/control chars are neutralized to a safe single-segment filename
        assert_eq!(
            super::sanitize_share_filename("../../evil\\dir/../../pay?.transfer\0"),
            "pay_.transfer"
        );
        assert_eq!(
            super::sanitize_share_filename("..."),
            "humoco-export.humoco"
        );
        let long_name = format!("{}.transfer", "a".repeat(120));
        let sanitized_long = super::sanitize_share_filename(&long_name);
        assert!(sanitized_long.len() <= super::MAX_SHARE_FILENAME_LEN);
        assert!(sanitized_long.ends_with(".transfer"));

        // 2. Empty and >20 MiB payloads are rejected with exact errors
        let empty_err = super::stage_share_file_in_dir(cache_dir, b"", "a.transfer", 10_000)
            .expect_err("empty share payload must fail");
        assert!(
            empty_err.message.contains("empty"),
            "unexpected empty error: {:?}",
            empty_err
        );
        let oversized = vec![0x42u8; super::MAX_SHARE_FILE_BYTES + 1];
        let oversized_err =
            super::stage_share_file_in_dir(cache_dir, &oversized, "big.transfer", 10_000)
                .expect_err("oversized share payload must fail");
        assert!(
            oversized_err.message.contains("20 MiB"),
            "unexpected size error: {:?}",
            oversized_err
        );

        // 3. Staging creates share_out/<epoch>-<uuid>/<sanitized> and preserves entries <30m old
        let rel1 =
            super::stage_share_file_in_dir(cache_dir, b"first", "../../tx1.transfer", 10_000)
                .unwrap();
        assert!(rel1.starts_with("10000-"));
        assert!(rel1.ends_with("/tx1.transfer"));
        let path1 = cache_dir.join(super::SHARE_OUT_SUBDIR).join(&rel1);
        assert_eq!(std::fs::read(&path1).unwrap(), b"first");

        // 29m59s later -> first share MUST still exist (async ACTION_SEND safety!)
        let rel2 =
            super::stage_share_file_in_dir(cache_dir, b"second", "tx2.transfer", 11_799).unwrap();
        let path2 = cache_dir.join(super::SHARE_OUT_SUBDIR).join(&rel2);
        assert!(path1.is_file(), "active share <30m must not be deleted");
        assert!(path2.is_file());

        // 30m00s after first share -> first share is pruned, second share stays
        let rel3 =
            super::stage_share_file_in_dir(cache_dir, b"third", "tx3.transfer", 11_800).unwrap();
        let path3 = cache_dir.join(super::SHARE_OUT_SUBDIR).join(&rel3);
        assert!(!path1.exists(), "share >=30m old must be pruned");
        assert!(path2.is_file());
        assert!(path3.is_file());
    }

    #[test]
    fn test_sync_bundled_standards_seeds_new_bundled_once_in_existing_profile_and_respects_delete() {
        let dir_guard = TempDirGuard(temp_test_dir("utils_sync_bundled_one_time_seed"));
        let standards_dir = dir_guard.0.join("voucher_standards");
        let freetaler = super::BUNDLED_VOUCHER_STANDARD_ENTRIES[0];
        let freetalent = super::BUNDLED_VOUCHER_STANDARD_ENTRIES[1];

        // Existing profile created before marker existed: only freetaler_v1 present
        std::fs::create_dir_all(standards_dir.join(freetaler.0)).unwrap();
        std::fs::write(
            standards_dir.join(freetaler.0).join("standard.toml"),
            freetaler.1,
        )
        .unwrap();

        // Sync seeds newly added freetalent_v1 exactly once
        super::sync_bundled_standards_in_dir(
            &standards_dir,
            super::BUNDLED_VOUCHER_STANDARD_ENTRIES,
        )
        .unwrap();
        assert!(standards_dir
            .join(freetalent.0)
            .join("standard.toml")
            .is_file());

        // User explicitly deletes freetalent_v1 -> next sync must NOT re-seed it
        std::fs::remove_dir_all(standards_dir.join(freetalent.0)).unwrap();
        super::sync_bundled_standards_in_dir(
            &standards_dir,
            super::BUNDLED_VOUCHER_STANDARD_ENTRIES,
        )
        .unwrap();
        assert!(
            !standards_dir.join(freetalent.0).exists(),
            "deleted newly-seeded bundled standard must stay deleted"
        );
    }
}
