//! Centralized device identity resolution and OS backup-exclusion guard.
//!
//! Single source of truth for:
//! - Protecting app directories (`data_dir`, `wallet_data`, `config_dir`, and on Windows
//!   `local_data_dir`) against OS backup / device-transfer cloning at startup.
//! - Resolving the authoritative local device ID (`device_id`) exclusively in Rust so the
//!   frontend cannot inject or spoof it over IPC.
//! - Sealing the Android device UUIDv4 with a non-exportable `AndroidKeyStore` AES-256-GCM
//!   key (`humoco_device_id_v1`) with strict 3-way error classification:
//!   `Resolved` | `CloneOrMissing` | `TransientFailure`.

use log::{info, warn};
#[cfg(any(target_os = "android", test))]
use serde::{Deserialize, Serialize};
use std::fs;
#[cfg(any(not(target_os = "android"), test))]
use std::fs::OpenOptions;
#[cfg(any(not(target_os = "android"), test))]
use std::io::Write;
use std::path::Path;
#[cfg(any(not(target_os = "android"), test))]
use std::path::PathBuf;
use std::sync::Mutex;
use tauri::Manager;

use crate::services::fs_helpers::{
    create_dir_all_restricted, read_regular_file_bounded, write_file_atomic,
};

pub(crate) const FALLBACK_INSTANCE_ID_FILE: &str = "instance_id_fallback";
#[cfg(any(target_os = "android", test))]
pub(crate) const SEALED_DEVICE_ID_FILE: &str = "device_instance.sealed";
#[cfg(any(target_os = "android", test))]
const SEALED_DEVICE_ID_VERSION: u32 = 1;
#[cfg(any(target_os = "android", test))]
const MAX_SEALED_DEVICE_ID_BYTES: usize = 4096;

static DEVICE_ID_CACHE: Mutex<Option<String>> = Mutex::new(None);

#[cfg(any(target_os = "ios", target_os = "macos", test))]
pub(crate) const APPLE_BACKUP_EXCLUDE_ATTR: &str = "com.apple.metadata:com_apple_backup_excludeItem";
/// Binary plist representation of `"com.apple.backupd"` used by macOS Time Machine backups.
#[cfg(any(target_os = "ios", target_os = "macos", test))]
pub(crate) const APPLE_BACKUP_EXCLUDE_PLIST: &[u8] = &[
    98, 112, 108, 105, 115, 116, 48, 48, 95, 16, 17, 99, 111, 109, 46, 97, 112, 112, 108, 101,
    46, 98, 97, 99, 107, 117, 112, 100, 8, 0, 0, 0, 0, 0, 0, 1, 1, 0, 0, 0, 0, 0, 0, 0, 1, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 28,
];

/// Marks `path` as excluded from macOS Time Machine backups (best-effort, never fails startup).
///
/// iOS uses native `NSURLIsExcludedFromBackupKey` once `gen/apple/` is added.
pub(crate) fn exclude_path_from_os_backup(path: &Path) {
    #[cfg(any(target_os = "ios", target_os = "macos"))]
    {
        use std::ffi::{c_char, c_int, c_void, CString};
        use std::os::unix::ffi::OsStrExt;

        extern "C" {
            fn setxattr(
                path: *const c_char,
                name: *const c_char,
                value: *const c_void,
                size: usize,
                position: u32,
                options: c_int,
            ) -> c_int;
        }

        let Ok(c_path) = CString::new(path.as_os_str().as_bytes()) else {
            warn!(
                "Cannot exclude path with NUL byte from OS backup: {:?}",
                path
            );
            return;
        };
        let Ok(c_name) = CString::new(APPLE_BACKUP_EXCLUDE_ATTR) else {
            return;
        };
        let rc = unsafe {
            setxattr(
                c_path.as_ptr(),
                c_name.as_ptr(),
                APPLE_BACKUP_EXCLUDE_PLIST.as_ptr() as *const c_void,
                APPLE_BACKUP_EXCLUDE_PLIST.len(),
                0,
                0,
            )
        };
        if rc != 0 {
            let err = std::io::Error::last_os_error();
            warn!(
                "Failed to exclude {} from OS backup: {}",
                path.display(),
                err
            );
        }
    }
    #[cfg(not(any(target_os = "ios", target_os = "macos")))]
    {
        let _ = path;
    }
}

/// Ensures `data_dir`, `wallet_dir`, `config_dir`, and (on Windows) `local_data_dir` exist
/// with restricted permissions (`0o700` on Unix) and applies OS backup exclusion once centrally.
pub(crate) fn ensure_protected_app_dirs(
    app: &tauri::AppHandle,
    data_dir: &Path,
    wallet_dir: &Path,
) {
    if !wallet_dir.exists() {
        create_dir_all_restricted(wallet_dir).expect("Failed to create wallet data directory");
    }
    exclude_path_from_os_backup(data_dir);
    exclude_path_from_os_backup(wallet_dir);

    if let Ok(config_dir) = app.path().app_config_dir() {
        ensure_dir_protected(&config_dir);
    }

    #[cfg(target_os = "windows")]
    if let Ok(local_data_dir) = app.path().app_local_data_dir() {
        ensure_dir_protected(&local_data_dir);
    }
}

pub(crate) fn ensure_dir_protected(dir: &Path) {
    if !dir.exists() {
        if let Err(e) = create_dir_all_restricted(dir) {
            warn!(
                "Failed to create protected directory {}: {}",
                dir.display(),
                e
            );
            return;
        }
    }
    exclude_path_from_os_backup(dir);
}

/// Three-way outcome for hardware-sealed device ID loading.
#[cfg(any(target_os = "android", test))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DeviceIdUnsealOutcome {
    /// Successfully decrypted the existing device ID.
    Resolved(String),
    /// Keystore entry is definitely missing or decryption failed (clone, restore, wipe, corruption).
    CloneOrMissing,
    /// Temporary OS/Binder/KeyStore error — caller MUST NOT rotate or overwrite the sealed file.
    TransientFailure(String),
}

/// Abstraction over hardware-backed sealing (Android Keystore in production, mock in unit tests).
#[cfg(any(target_os = "android", test))]
pub(crate) trait DeviceIdSealProvider {
    fn unseal(&self, iv_b64: &str, ciphertext_b64: &str) -> DeviceIdUnsealOutcome;
    fn seal(&self, plaintext: &str) -> Result<(String, String), String>;
}

#[cfg(any(target_os = "android", test))]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SealedDeviceIdRecord {
    version: u32,
    iv_b64: String,
    ciphertext_b64: String,
}

#[cfg(target_os = "android")]
struct AndroidKeystoreSealProvider<'a> {
    app: &'a tauri::AppHandle,
}

#[cfg(target_os = "android")]
impl DeviceIdSealProvider for AndroidKeystoreSealProvider<'_> {
    fn unseal(&self, iv_b64: &str, ciphertext_b64: &str) -> DeviceIdUnsealOutcome {
        let Some(handle) =
            self.app
                .try_state::<crate::biometric::AndroidBiometricHandle<tauri::Wry>>()
        else {
            return DeviceIdUnsealOutcome::TransientFailure(
                "Android keystore plugin handle is unavailable".to_string(),
            );
        };

        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct UnsealPayload<'a> {
            iv_b64: &'a str,
            ciphertext_b64: &'a str,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct UnsealResponse {
            plaintext: String,
        }

        match handle.0.run_mobile_plugin::<UnsealResponse>(
            "unsealDeviceId",
            UnsealPayload {
                iv_b64,
                ciphertext_b64,
            },
        ) {
            Ok(resp) => DeviceIdUnsealOutcome::Resolved(resp.plaintext),
            Err(e) => {
                let msg = e.to_string();
                if msg.contains("DEVICE_ID_CLONE_OR_MISSING") {
                    DeviceIdUnsealOutcome::CloneOrMissing
                } else {
                    DeviceIdUnsealOutcome::TransientFailure(msg)
                }
            }
        }
    }

    fn seal(&self, plaintext: &str) -> Result<(String, String), String> {
        let handle = self
            .app
            .try_state::<crate::biometric::AndroidBiometricHandle<tauri::Wry>>()
            .ok_or_else(|| "Android keystore plugin handle is unavailable".to_string())?;

        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct SealPayload<'a> {
            plaintext: &'a str,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct SealResponse {
            iv_b64: String,
            ciphertext_b64: String,
        }

        let res: SealResponse = handle
            .0
            .run_mobile_plugin("sealDeviceId", SealPayload { plaintext })
            .map_err(|e| e.to_string())?;
        Ok((res.iv_b64, res.ciphertext_b64))
    }
}

/// Resolves the authoritative device ID exclusively in Rust.
///
/// Precedence:
/// 1. `HUMOCO_E2E_INSTANCE_ID` override (only under `feature = "e2e-pilot"`, never cached).
/// 2. Process-wide `Mutex<Option<String>>` cache (errors are never cached).
/// 3. Platform provider:
///    - Android: `AndroidKeyStore`-sealed UUIDv4 in `device_instance.sealed`
///    - Desktop: `machine_uid::get()`, falling back to `instance_id_fallback` in the
///      local non-roaming config directory (`app_local_data_dir` on Windows, `app_config_dir`
///      on Unix)
pub(crate) fn resolve_device_id(app: &tauri::AppHandle) -> Result<String, String> {
    #[cfg(feature = "e2e-pilot")]
    if let Ok(override_id) = std::env::var("HUMOCO_E2E_INSTANCE_ID") {
        let trimmed = override_id.trim();
        if !trimmed.is_empty() {
            info!("Device binding: Using HUMOCO_E2E_INSTANCE_ID override.");
            return Ok(trimmed.to_string());
        }
    }

    resolve_device_id_cached(&DEVICE_ID_CACHE, || resolve_device_id_uncached(app))
}

/// Pure, lock-serialized cache wrapper so concurrent startup callers resolve exactly once
/// and transient errors are never cached.
pub(crate) fn resolve_device_id_cached<F>(
    cache: &Mutex<Option<String>>,
    resolver: F,
) -> Result<String, String>
where
    F: FnOnce() -> Result<String, String>,
{
    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(ref cached) = *guard {
        return Ok(cached.clone());
    }
    let resolved = resolver()?;
    let trimmed = resolved.trim().to_string();
    if trimmed.is_empty() {
        return Err("Resolved device ID must not be empty.".to_string());
    }
    *guard = Some(trimmed.clone());
    Ok(trimmed)
}

fn resolve_device_id_uncached(app: &tauri::AppHandle) -> Result<String, String> {
    #[cfg(target_os = "android")]
    {
        let config_dir = app.path().app_config_dir().map_err(|e| e.to_string())?;
        let provider = AndroidKeystoreSealProvider { app };
        return resolve_or_create_sealed_device_id_with_provider(&config_dir, &provider);
    }

    #[cfg(not(target_os = "android"))]
    {
        #[cfg(any(
            target_os = "windows",
            target_os = "macos",
            target_os = "linux",
            target_os = "freebsd"
        ))]
        {
            match machine_uid::get() {
                Ok(id) if !id.trim().is_empty() => {
                    info!("Device binding: Using OS Machine ID.");
                    return Ok(id.trim().to_string());
                }
                Ok(_) => {
                    warn!("OS Machine ID returned empty. Falling back to file-based ID.");
                }
                Err(e) => {
                    warn!(
                        "Failed to read OS Machine ID: {}. Falling back to file-based ID.",
                        e
                    );
                }
            }
        }

        let primary_dir = resolve_desktop_fallback_dir(app)?;
        let legacy_dir = resolve_legacy_fallback_dir(app);
        resolve_or_create_fallback_with_legacy(&primary_dir, legacy_dir.as_deref())
    }
}

#[cfg(not(target_os = "android"))]
fn resolve_desktop_fallback_dir(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    #[cfg(target_os = "windows")]
    {
        return app
            .path()
            .app_local_data_dir()
            .or_else(|_| app.path().app_config_dir())
            .map_err(|e| e.to_string());
    }
    #[cfg(not(target_os = "windows"))]
    {
        app.path().app_config_dir().map_err(|e| e.to_string())
    }
}

#[cfg(not(target_os = "android"))]
fn resolve_legacy_fallback_dir(app: &tauri::AppHandle) -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        // TEMP-COMPAT(v0.13.1): remove before v1.0
        // Previously the Windows fallback ID lived in roaming `app_config_dir`.
        return app.path().app_config_dir().ok();
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = app;
        None
    }
}

/// Resolves or creates the fallback UUIDv4, reusing a legacy directory entry if present
/// (used on Windows for `v0.13.1` `%APPDATA%` → `%LOCALAPPDATA%` compatibility).
#[cfg(any(not(target_os = "android"), test))]
pub(crate) fn resolve_or_create_fallback_with_legacy(
    primary_dir: &Path,
    legacy_dir: Option<&Path>,
) -> Result<String, String> {
    let primary_path = primary_dir.join(FALLBACK_INSTANCE_ID_FILE);
    if !primary_path.exists() {
        if let Some(leg_dir) = legacy_dir.filter(|d| *d != primary_dir) {
            if let Some(legacy_id) = read_non_empty_regular_text(&leg_dir.join(FALLBACK_INSTANCE_ID_FILE)) {
                ensure_dir_protected(primary_dir);
                write_file_atomic(&primary_path, legacy_id.as_bytes()).map_err(|e| e.message)?;
                info!("Device binding: Migrated legacy fallback device ID to local directory.");
                return Ok(legacy_id);
            }
        }
    }
    resolve_or_create_fallback_instance_id_in_dir(primary_dir)
}

fn read_non_empty_regular_text(path: &Path) -> Option<String> {
    let bytes = read_regular_file_bounded(path, 256).ok()?;
    let s = String::from_utf8(bytes).ok()?;
    let trimmed = s.trim().to_string();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

#[cfg(any(target_os = "android", test))]
fn persist_sealed_device_id(
    dir: &Path,
    device_id: &str,
    provider: &dyn DeviceIdSealProvider,
) -> Result<(), String> {
    ensure_dir_protected(dir);
    let (iv_b64, ciphertext_b64) = provider.seal(device_id)?;
    let record = SealedDeviceIdRecord {
        version: SEALED_DEVICE_ID_VERSION,
        iv_b64,
        ciphertext_b64,
    };
    let bytes = serde_json::to_vec(&record)
        .map_err(|e| format!("Failed to serialize sealed device ID: {e}"))?;
    let sealed_path = dir.join(SEALED_DEVICE_ID_FILE);
    write_file_atomic(&sealed_path, &bytes).map_err(|e| e.message)
}

/// Resolves or creates a hardware-sealed device ID inside `dir` using `provider`.
///
/// Guarantees:
/// - Symlink-safe bounded reads (`MAX_SEALED_DEVICE_ID_BYTES`).
/// - Atomic `0o600` + `fsync` writes.
/// - `TransientFailure` never overwrites `device_instance.sealed` or removes legacy fallback.
/// - `CloneOrMissing` (or empty/corrupt sealed file) rotates to a brand-new UUIDv4.
/// - `TEMP-COMPAT(v0.13.1)`: migrates an existing `instance_id_fallback` once and deletes it
///   only *after* `device_instance.sealed` is durably persisted.
#[cfg(any(target_os = "android", test))]
pub(crate) fn resolve_or_create_sealed_device_id_with_provider(
    dir: &Path,
    provider: &dyn DeviceIdSealProvider,
) -> Result<String, String> {
    let sealed_path = dir.join(SEALED_DEVICE_ID_FILE);
    let sealed_meta = match fs::symlink_metadata(&sealed_path) {
        Ok(m) => Some(m),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(format!("Failed to stat sealed device ID: {e}")),
    };

    if let Some(meta) = sealed_meta {
        if !meta.file_type().is_file() {
            return Err(format!(
                "Refusing non-regular sealed device ID path '{}'",
                sealed_path.display()
            ));
        }

        if meta.len() > MAX_SEALED_DEVICE_ID_BYTES as u64 {
            warn!(
                "Device binding: {} exceeds {} bytes; rotating device ID.",
                SEALED_DEVICE_ID_FILE, MAX_SEALED_DEVICE_ID_BYTES
            );
            let new_id = uuid::Uuid::new_v4().to_string();
            persist_sealed_device_id(dir, &new_id, provider)?;
            return Ok(new_id);
        }

        let bytes = read_regular_file_bounded(&sealed_path, MAX_SEALED_DEVICE_ID_BYTES)
            .map_err(|e| e.message)?;

        let parsed: Option<SealedDeviceIdRecord> = if bytes.iter().all(|b| b.is_ascii_whitespace()) {
            None
        } else {
            serde_json::from_slice::<SealedDeviceIdRecord>(&bytes)
                .ok()
                .filter(|r| {
                    r.version == SEALED_DEVICE_ID_VERSION
                        && !r.iv_b64.trim().is_empty()
                        && !r.ciphertext_b64.trim().is_empty()
                })
        };

        match parsed {
            Some(record) => match provider.unseal(&record.iv_b64, &record.ciphertext_b64) {
                DeviceIdUnsealOutcome::Resolved(plain) => {
                    let trimmed = plain.trim().to_string();
                    if !trimmed.is_empty() {
                        info!("Device binding: Verified hardware-sealed device ID.");
                        return Ok(trimmed);
                    }
                    warn!("Device binding: Decrypted empty device ID; rotating device ID.");
                }
                DeviceIdUnsealOutcome::CloneOrMissing => {
                    warn!(
                        "Device binding: Keystore entry missing or tag mismatch; rotating device ID."
                    );
                }
                DeviceIdUnsealOutcome::TransientFailure(err) => {
                    return Err(format!("Device keystore temporarily unavailable: {err}"));
                }
            },
            None => {
                warn!(
                    "Device binding: {} empty or corrupted; rotating device ID.",
                    SEALED_DEVICE_ID_FILE
                );
            }
        }

        let new_id = uuid::Uuid::new_v4().to_string();
        persist_sealed_device_id(dir, &new_id, provider)?;
        return Ok(new_id);
    }

    // TEMP-COMPAT(v0.13.1): remove before v1.0
    // Seamlessly seal an existing plaintext `instance_id_fallback` without locking out active test devices.
    let legacy_path = dir.join(FALLBACK_INSTANCE_ID_FILE);
    if let Some(legacy_id) = read_non_empty_regular_text(&legacy_path) {
        persist_sealed_device_id(dir, &legacy_id, provider)?;
        if let Err(e) = fs::remove_file(&legacy_path) {
            warn!(
                "Device binding: Sealed legacy ID but failed to remove {}: {}",
                FALLBACK_INSTANCE_ID_FILE, e
            );
        }
        info!("Device binding: Upgraded legacy fallback device ID to hardware-sealed storage.");
        return Ok(legacy_id);
    }

    let new_id = uuid::Uuid::new_v4().to_string();
    persist_sealed_device_id(dir, &new_id, provider)?;
    info!("Device binding: Created new hardware-sealed device ID.");
    Ok(new_id)
}

#[cfg(any(not(target_os = "android"), test))]
pub(crate) fn resolve_or_create_fallback_instance_id_in_dir(
    app_config_dir: &Path,
) -> Result<String, String> {
    let fallback_path = app_config_dir.join(FALLBACK_INSTANCE_ID_FILE);

    match fs::symlink_metadata(&fallback_path) {
        Ok(meta) => {
            if !meta.file_type().is_file() {
                return Err(format!(
                    "Refusing non-regular fallback device ID path '{}'",
                    fallback_path.display()
                ));
            }
            if meta.len() <= 256 {
                let bytes = read_regular_file_bounded(&fallback_path, 256).map_err(|e| e.message)?;
                if let Ok(text) = String::from_utf8(bytes) {
                    let trimmed = text.trim().to_string();
                    if !trimmed.is_empty() {
                        info!("Device binding: Using fallback file-based ID.");
                        return Ok(trimmed);
                    }
                }
            }
            let new_id = uuid::Uuid::new_v4().to_string();
            write_file_atomic(&fallback_path, new_id.as_bytes()).map_err(|err| err.message)?;
            warn!("Device binding: Replaced invalid or empty fallback instance ID.");
            return Ok(new_id);
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.to_string()),
    }

    ensure_dir_protected(app_config_dir);
    let new_id = uuid::Uuid::new_v4().to_string();

    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }

    match opts.open(&fallback_path) {
        Ok(mut file) => {
            if let Err(e) = file
                .write_all(new_id.as_bytes())
                .and_then(|()| file.sync_all())
            {
                let _ = fs::remove_file(&fallback_path);
                return Err(e.to_string());
            }
            warn!("Device binding: Generated new fallback instance ID for sandboxed environment.");
            Ok(new_id)
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            let meta = fs::symlink_metadata(&fallback_path).map_err(|err| err.to_string())?;
            if !meta.file_type().is_file() {
                return Err(format!(
                    "Refusing non-regular fallback device ID path '{}'",
                    fallback_path.display()
                ));
            }
            if meta.len() <= 256 {
                let bytes = read_regular_file_bounded(&fallback_path, 256).map_err(|e| e.message)?;
                if let Ok(text) = String::from_utf8(bytes) {
                    let trimmed = text.trim().to_string();
                    if !trimmed.is_empty() {
                        info!("Device binding: Using fallback file-based ID.");
                        return Ok(trimmed);
                    }
                }
            }
            write_file_atomic(&fallback_path, new_id.as_bytes()).map_err(|err| err.message)?;
            warn!("Device binding: Replaced empty fallback instance ID.");
            Ok(new_id)
        }
        Err(e) => Err(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    struct TempDirGuard(PathBuf);
    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    struct MockSealProvider {
        unseal_result: Mutex<DeviceIdUnsealOutcome>,
        seal_error: Mutex<Option<String>>,
        seal_calls: AtomicUsize,
        unseal_calls: AtomicUsize,
    }

    impl MockSealProvider {
        fn new(unseal: DeviceIdUnsealOutcome) -> Self {
            Self {
                unseal_result: Mutex::new(unseal),
                seal_error: Mutex::new(None),
                seal_calls: AtomicUsize::new(0),
                unseal_calls: AtomicUsize::new(0),
            }
        }
    }

    impl DeviceIdSealProvider for MockSealProvider {
        fn unseal(&self, iv_b64: &str, ciphertext_b64: &str) -> DeviceIdUnsealOutcome {
            self.unseal_calls.fetch_add(1, Ordering::SeqCst);
            let current = self.unseal_result.lock().unwrap().clone();
            match current {
                DeviceIdUnsealOutcome::Resolved(ref expected)
                    if expected == "__ECHO__"
                        && iv_b64 == "iv-mock"
                        && ciphertext_b64.starts_with("ct:") =>
                {
                    DeviceIdUnsealOutcome::Resolved(ciphertext_b64[3..].to_string())
                }
                other => other,
            }
        }

        fn seal(&self, plaintext: &str) -> Result<(String, String), String> {
            self.seal_calls.fetch_add(1, Ordering::SeqCst);
            if let Some(ref err) = *self.seal_error.lock().unwrap() {
                return Err(err.clone());
            }
            Ok(("iv-mock".to_string(), format!("ct:{plaintext}")))
        }
    }

    #[test]
    fn apple_backup_exclude_plist_is_valid_binary_plist() {
        assert!(APPLE_BACKUP_EXCLUDE_PLIST.starts_with(b"bplist00"));
        assert!(APPLE_BACKUP_EXCLUDE_PLIST
            .windows(b"com.apple.backupd".len())
            .any(|w| w == b"com.apple.backupd"));
        assert_eq!(
            APPLE_BACKUP_EXCLUDE_ATTR,
            "com.apple.metadata:com_apple_backup_excludeItem"
        );
    }

    #[test]
    fn fallback_instance_id_stable_and_replaces_empty() {
        let guard = TempDirGuard(crate::test_support::temp_test_dir("dev_id_fallback"));
        let cfg_dir = guard.0.join("cfg");

        let id1 = resolve_or_create_fallback_instance_id_in_dir(&cfg_dir).unwrap();
        let id2 = resolve_or_create_fallback_instance_id_in_dir(&cfg_dir).unwrap();
        assert_eq!(id1, id2);
        assert!(uuid::Uuid::parse_str(&id1).is_ok());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(cfg_dir.join(FALLBACK_INSTANCE_ID_FILE))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }

        fs::write(cfg_dir.join(FALLBACK_INSTANCE_ID_FILE), b"   \n\t ").unwrap();
        let replacement = resolve_or_create_fallback_instance_id_in_dir(&cfg_dir).unwrap();
        assert!(uuid::Uuid::parse_str(&replacement).is_ok());
        assert_ne!(replacement, id1);
        assert_eq!(
            fs::read_to_string(cfg_dir.join(FALLBACK_INSTANCE_ID_FILE)).unwrap(),
            replacement
        );
    }

    #[test]
    fn fallback_legacy_dir_migrates_without_changing_id() {
        let guard = TempDirGuard(crate::test_support::temp_test_dir("dev_id_win_legacy"));
        let primary = guard.0.join("local");
        let legacy = guard.0.join("roaming");
        fs::create_dir_all(&legacy).unwrap();
        let legacy_id = "11111111-2222-4333-8444-555555555555";
        fs::write(legacy.join(FALLBACK_INSTANCE_ID_FILE), legacy_id).unwrap();

        let resolved = resolve_or_create_fallback_with_legacy(&primary, Some(&legacy)).unwrap();
        assert_eq!(resolved, legacy_id);
        assert_eq!(
            fs::read_to_string(primary.join(FALLBACK_INSTANCE_ID_FILE)).unwrap(),
            legacy_id
        );
    }

    #[test]
    fn sealed_device_id_roundtrips_and_rotates_on_clone_or_missing() {
        let guard = TempDirGuard(crate::test_support::temp_test_dir("dev_id_sealed_clone"));
        let dir = guard.0.join("cfg");
        let provider = MockSealProvider::new(DeviceIdUnsealOutcome::Resolved("__ECHO__".into()));

        // Fresh install creates sealed UUIDv4
        let id1 = resolve_or_create_sealed_device_id_with_provider(&dir, &provider).unwrap();
        assert!(uuid::Uuid::parse_str(&id1).is_ok());
        assert_eq!(provider.seal_calls.load(Ordering::SeqCst), 1);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(dir.join(SEALED_DEVICE_ID_FILE))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }

        // Normal restart decrypts same UUIDv4 without re-sealing
        let id2 = resolve_or_create_sealed_device_id_with_provider(&dir, &provider).unwrap();
        assert_eq!(id2, id1);
        assert_eq!(provider.seal_calls.load(Ordering::SeqCst), 1);
        assert_eq!(provider.unseal_calls.load(Ordering::SeqCst), 1);

        // Simulated clone (missing keystore key / AEADBadTagException) rotates to a new UUIDv4
        *provider.unseal_result.lock().unwrap() = DeviceIdUnsealOutcome::CloneOrMissing;
        let id3 = resolve_or_create_sealed_device_id_with_provider(&dir, &provider).unwrap();
        assert!(uuid::Uuid::parse_str(&id3).is_ok());
        assert_ne!(id3, id1);
        assert_eq!(provider.seal_calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn sealed_device_id_transient_error_does_not_overwrite_or_rotate() {
        let guard = TempDirGuard(crate::test_support::temp_test_dir("dev_id_transient"));
        let dir = guard.0.join("cfg");
        let provider = MockSealProvider::new(DeviceIdUnsealOutcome::Resolved("__ECHO__".into()));

        let id1 = resolve_or_create_sealed_device_id_with_provider(&dir, &provider).unwrap();
        let raw_before = fs::read(dir.join(SEALED_DEVICE_ID_FILE)).unwrap();

        *provider.unseal_result.lock().unwrap() =
            DeviceIdUnsealOutcome::TransientFailure("Binder timeout".to_string());
        let err = resolve_or_create_sealed_device_id_with_provider(&dir, &provider)
            .expect_err("transient failure must return Err");
        assert!(
            err.contains("Binder timeout"),
            "unexpected error message: {err}"
        );
        assert_eq!(fs::read(dir.join(SEALED_DEVICE_ID_FILE)).unwrap(), raw_before);
        assert_eq!(provider.seal_calls.load(Ordering::SeqCst), 1);

        // Recovery returns exact original ID
        *provider.unseal_result.lock().unwrap() = DeviceIdUnsealOutcome::Resolved("__ECHO__".into());
        let id_after = resolve_or_create_sealed_device_id_with_provider(&dir, &provider).unwrap();
        assert_eq!(id_after, id1);
    }

    #[test]
    fn sealed_device_id_corrupt_or_empty_file_rotates() {
        let guard = TempDirGuard(crate::test_support::temp_test_dir("dev_id_corrupt"));
        let dir = guard.0.join("cfg");
        fs::create_dir_all(&dir).unwrap();
        let provider = MockSealProvider::new(DeviceIdUnsealOutcome::Resolved("__ECHO__".into()));

        fs::write(dir.join(SEALED_DEVICE_ID_FILE), b"   ").unwrap();
        let id_empty = resolve_or_create_sealed_device_id_with_provider(&dir, &provider).unwrap();
        assert!(uuid::Uuid::parse_str(&id_empty).is_ok());

        fs::write(dir.join(SEALED_DEVICE_ID_FILE), b"{not-json").unwrap();
        let id_corrupt = resolve_or_create_sealed_device_id_with_provider(&dir, &provider).unwrap();
        assert!(uuid::Uuid::parse_str(&id_corrupt).is_ok());
        assert_ne!(id_corrupt, id_empty);
    }

    #[test]
    fn sealed_device_id_upgrades_legacy_fallback_only_after_seal_succeeds() {
        let guard = TempDirGuard(crate::test_support::temp_test_dir("dev_id_upgrade"));
        let dir = guard.0.join("cfg");
        fs::create_dir_all(&dir).unwrap();
        let legacy_id = "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee";
        let legacy_path = dir.join(FALLBACK_INSTANCE_ID_FILE);
        fs::write(&legacy_path, legacy_id).unwrap();

        let provider = MockSealProvider::new(DeviceIdUnsealOutcome::Resolved("__ECHO__".into()));
        *provider.seal_error.lock().unwrap() = Some("Keystore busy".to_string());

        // Failed seal must preserve legacy fallback file
        let err = resolve_or_create_sealed_device_id_with_provider(&dir, &provider)
            .expect_err("seal failure must abort upgrade");
        assert!(err.contains("Keystore busy"));
        assert!(legacy_path.exists());
        assert!(!dir.join(SEALED_DEVICE_ID_FILE).exists());

        // Succeeding seal migrates exact legacy ID and removes plaintext file
        *provider.seal_error.lock().unwrap() = None;
        let upgraded = resolve_or_create_sealed_device_id_with_provider(&dir, &provider).unwrap();
        assert_eq!(upgraded, legacy_id);
        assert!(!legacy_path.exists());
        assert!(dir.join(SEALED_DEVICE_ID_FILE).exists());
    }

    #[test]
    fn resolve_device_id_cached_serializes_concurrent_init_and_never_caches_errors() {
        let cache = Arc::new(Mutex::new(None));
        let calls = Arc::new(AtomicUsize::new(0));

        // Error is never cached
        let err = resolve_device_id_cached(&cache, || Err("temp fail".to_string()))
            .expect_err("error must propagate");
        assert_eq!(err, "temp fail");
        assert!(cache.lock().unwrap().is_none());

        // 8 concurrent callers resolve exactly once and receive identical ID
        let mut handles = Vec::new();
        for _ in 0..8 {
            let cache_c = Arc::clone(&cache);
            let calls_c = Arc::clone(&calls);
            handles.push(std::thread::spawn(move || {
                resolve_device_id_cached(&cache_c, || {
                    calls_c.fetch_add(1, Ordering::SeqCst);
                    Ok(uuid::Uuid::new_v4().to_string())
                })
                .unwrap()
            }));
        }
        let ids: Vec<String> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(ids.iter().all(|id| id == &ids[0]));
    }

    #[test]
    fn sealed_device_id_rejects_symlink_and_rotates_oversized_regular_file() {
        let guard = TempDirGuard(crate::test_support::temp_test_dir("dev_id_symlink_oversize"));
        let dir = guard.0.join("cfg");
        fs::create_dir_all(&dir).unwrap();
        let outside = guard.0.join("outside.txt");
        fs::write(&outside, b"secret-do-not-touch").unwrap();
        let sealed_path = dir.join(SEALED_DEVICE_ID_FILE);
        let provider = MockSealProvider::new(DeviceIdUnsealOutcome::Resolved("__ECHO__".into()));

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            symlink(&outside, &sealed_path).unwrap();
            let err = resolve_or_create_sealed_device_id_with_provider(&dir, &provider)
                .expect_err("symlink sealed device ID must be rejected");
            assert!(
                err.contains("non-regular"),
                "expected non-regular error, got: {err}"
            );
            assert_eq!(fs::read(&outside).unwrap(), b"secret-do-not-touch");
            assert_eq!(provider.seal_calls.load(Ordering::SeqCst), 0);
            fs::remove_file(&sealed_path).unwrap();
        }

        let oversized = vec![b'a'; MAX_SEALED_DEVICE_ID_BYTES + 128];
        fs::write(&sealed_path, oversized).unwrap();
        let rotated = resolve_or_create_sealed_device_id_with_provider(&dir, &provider).unwrap();
        assert!(uuid::Uuid::parse_str(&rotated).is_ok());
        assert_eq!(provider.seal_calls.load(Ordering::SeqCst), 1);
    }

    #[cfg(unix)]
    #[test]
    fn fallback_instance_id_rejects_symlink() {
        use std::os::unix::fs::symlink;
        let guard = TempDirGuard(crate::test_support::temp_test_dir("dev_id_fb_symlink"));
        let dir = guard.0.join("cfg");
        fs::create_dir_all(&dir).unwrap();
        let outside = guard.0.join("outside.txt");
        fs::write(&outside, b"untouched").unwrap();
        let fallback_path = dir.join(FALLBACK_INSTANCE_ID_FILE);
        symlink(&outside, &fallback_path).unwrap();

        let err = resolve_or_create_fallback_instance_id_in_dir(&dir)
            .expect_err("symlink fallback device ID must be rejected");
        assert!(
            err.contains("non-regular"),
            "expected non-regular error, got: {err}"
        );
        assert_eq!(fs::read(&outside).unwrap(), b"untouched");
    }

    #[test]
    fn clone_rotation_automatically_blocks_pin_keystore_with_device_mismatch() {
        let guard = TempDirGuard(crate::test_support::temp_test_dir("dev_id_pin_mismatch"));
        let dir = guard.0.join("cfg");
        let provider = MockSealProvider::new(DeviceIdUnsealOutcome::Resolved("__ECHO__".into()));

        let id1 = resolve_or_create_sealed_device_id_with_provider(&dir, &provider).unwrap();
        crate::pin_keystore::create_and_store_pepper(
            &dir,
            &id1,
            "alice_prof",
            "123456",
            human_money_core::SecondaryScope::DailyPay,
        )
        .expect("pepper creation must succeed");
        crate::pin_keystore::begin_pin_attempt(&dir, &id1, "alice_prof", "123456")
            .expect("baseline PIN attempt with original device ID must succeed");

        *provider.unseal_result.lock().unwrap() = DeviceIdUnsealOutcome::CloneOrMissing;
        let id2 = resolve_or_create_sealed_device_id_with_provider(&dir, &provider).unwrap();
        assert_ne!(id2, id1);

        let err = crate::pin_keystore::begin_pin_attempt(&dir, &id2, "alice_prof", "123456");
        assert!(
            matches!(err, Err(crate::pin_keystore::PinAttemptError::DeviceMismatch(_))),
            "expected DeviceMismatch after clone rotation, got: {err:?}"
        );
    }
}
