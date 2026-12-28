use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use human_money_core::SecondaryScope;
use human_money_core::services::crypto;
use rand::RngCore;
use rand::rngs::OsRng;
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

const PIN_KEYSTORE_FILE: &str = "pin_keystore.json";
const PIN_KEYSTORE_LOCK_FILE: &str = "pin_keystore.lock";
pub const MAX_PIN_ATTEMPTS: u8 = 5;
pub const PASSWORD_CHECK_INTERVAL_SECS: [u64; 3] = [86_400, 7 * 86_400, 30 * 86_400];
pub const PASSWORD_CHECK_SNOOZE_SECS: u64 = 86_400;
const PASSWORD_CHECK_MAX_INTERVAL_SECS: u64 = 30 * 86_400;

pub fn current_unix_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

static PIN_KEYSTORE_PROCESS_MUTEX: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn with_keystore_lock<T, E: From<String>>(
    keystore_dir: &Path,
    f: impl FnOnce() -> Result<T, E>,
) -> Result<T, E> {
    let _proc_guard = PIN_KEYSTORE_PROCESS_MUTEX
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    crate::services::fs_helpers::create_dir_all_restricted(keystore_dir)
        .map_err(|e| E::from(format!("Failed to create PIN keystore directory: {}", e)))?;
    let lock_path = keystore_dir.join(PIN_KEYSTORE_LOCK_FILE);
    let lock_file =
        crate::services::fs_helpers::open_regular_lock_file(&lock_path, "PIN keystore lock")
            .map_err(E::from)?;
    crate::services::fs_helpers::acquire_advisory_file_lock(&lock_file)
        .map_err(|e| E::from(format!("Failed to lock PIN keystore: {}", e)))?;
    let res = f();
    drop(lock_file);
    res
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PinAttemptError {
    InvalidFormat(String),
    NotEnabled(String),
    MaxAttemptsReached,
    DeviceMismatch(String),
    Storage(String),
}

impl From<String> for PinAttemptError {
    fn from(msg: String) -> Self {
        Self::Storage(msg)
    }
}

impl std::fmt::Display for PinAttemptError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidFormat(msg)
            | Self::NotEnabled(msg)
            | Self::DeviceMismatch(msg)
            | Self::Storage(msg) => f.write_str(msg),
            Self::MaxAttemptsReached => f.write_str("Maximum PIN attempts already exhausted."),
        }
    }
}

impl std::error::Error for PinAttemptError {}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "method", rename_all = "camelCase")]
pub enum PinKeystoreEntry {
    Pin {
        #[serde(rename = "encryptedPepperB64")]
        encrypted_pepper_b64: String,
        #[serde(rename = "failedAttempts")]
        failed_attempts: u8,
        scope: SecondaryScope,
        #[serde(default, rename = "passwordCheckStage")]
        password_check_stage: u8,
        #[serde(default, rename = "nextPasswordCheckAt")]
        next_password_check_at: Option<u64>,
    },
    Biometric {
        #[serde(rename = "keyAlias")]
        key_alias: String,
        #[serde(rename = "ivB64")]
        iv_b64: String,
        #[serde(rename = "ciphertextB64")]
        ciphertext_b64: String,
        #[serde(rename = "failedAttempts")]
        failed_attempts: u8,
        scope: SecondaryScope,
        #[serde(default, rename = "passwordCheckStage")]
        password_check_stage: u8,
        #[serde(default, rename = "nextPasswordCheckAt")]
        next_password_check_at: Option<u64>,
    },
}

impl PinKeystoreEntry {
    pub fn failed_attempts(&self) -> u8 {
        match self {
            Self::Pin {
                failed_attempts, ..
            }
            | Self::Biometric {
                failed_attempts, ..
            } => *failed_attempts,
        }
    }

    pub fn set_failed_attempts(&mut self, value: u8) {
        match self {
            Self::Pin {
                failed_attempts, ..
            }
            | Self::Biometric {
                failed_attempts, ..
            } => *failed_attempts = value,
        }
    }

    pub fn scope(&self) -> SecondaryScope {
        match self {
            Self::Pin { scope, .. } | Self::Biometric { scope, .. } => *scope,
        }
    }

    pub fn method_str(&self) -> &'static str {
        match self {
            Self::Pin { .. } => "pin",
            Self::Biometric { .. } => "biometric",
        }
    }

    pub fn biometric_alias(&self) -> Option<&str> {
        match self {
            Self::Biometric { key_alias, .. } => Some(key_alias.as_str()),
            Self::Pin { .. } => None,
        }
    }

    pub fn password_check_stage(&self) -> u8 {
        match self {
            Self::Pin {
                password_check_stage,
                ..
            }
            | Self::Biometric {
                password_check_stage,
                ..
            } => (*password_check_stage).min((PASSWORD_CHECK_INTERVAL_SECS.len() - 1) as u8),
        }
    }

    pub fn next_password_check_at(&self) -> Option<u64> {
        match self {
            Self::Pin {
                next_password_check_at,
                ..
            }
            | Self::Biometric {
                next_password_check_at,
                ..
            } => *next_password_check_at,
        }
    }

    fn set_password_check_schedule(&mut self, stage: u8, next_at: Option<u64>) {
        let clamped_stage = stage.min((PASSWORD_CHECK_INTERVAL_SECS.len() - 1) as u8);
        match self {
            Self::Pin {
                password_check_stage,
                next_password_check_at,
                ..
            }
            | Self::Biometric {
                password_check_stage,
                next_password_check_at,
                ..
            } => {
                *password_check_stage = clamped_stage;
                *next_password_check_at = next_at;
            }
        }
    }

    pub fn is_password_check_due(&self, now_secs: u64) -> bool {
        let Some(next) = self.next_password_check_at() else {
            return false;
        };
        if next > now_secs.saturating_add(PASSWORD_CHECK_MAX_INTERVAL_SECS) {
            return false;
        }
        now_secs >= next
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct PinKeystoreFile {
    entries: HashMap<String, PinKeystoreEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfilePinStatusDto {
    pub enabled: bool,
    pub method: String,
    pub biometric_available: bool,
    pub scope: Option<String>,
    pub failed_attempts: u8,
    pub max_attempts: u8,
    pub remaining_attempts: u8,
    pub password_check_due: bool,
}

impl ProfilePinStatusDto {
    pub fn disabled(biometric_available: bool) -> Self {
        Self {
            enabled: false,
            method: "none".to_string(),
            biometric_available,
            scope: None,
            failed_attempts: 0,
            max_attempts: MAX_PIN_ATTEMPTS,
            remaining_attempts: MAX_PIN_ATTEMPTS,
            password_check_due: false,
        }
    }
}

/// Deterministic per-profile Android Keystore alias (`humoco_bio_v1_<32-hex>`).
pub fn biometric_key_alias(folder_name: &str) -> String {
    let hash = blake3::hash(folder_name.as_bytes()).to_hex().to_string();
    format!("humoco_bio_v1_{}", &hash[..32])
}

pub fn scope_to_str(scope: SecondaryScope) -> &'static str {
    match scope {
        SecondaryScope::DailyPay => "dailyPay",
        SecondaryScope::ReceiveOnly => "receiveOnly",
    }
}

pub fn parse_scope(raw: &str) -> Result<SecondaryScope, String> {
    match raw {
        "dailyPay" => Ok(SecondaryScope::DailyPay),
        other => Err(format!("Unsupported PIN scope: {}", other)),
    }
}

/// Validates that the user-supplied PIN consists strictly of 6 to 8 ASCII digits.
pub fn validate_pin_format(pin: &str) -> Result<(), String> {
    if pin.len() < 6 || pin.len() > 8 || !pin.chars().all(|c| c.is_ascii_digit()) {
        return Err("PIN must consist of 6 to 8 digits.".to_string());
    }
    Ok(())
}

/// Derives a device-local high-entropy secondary secret from the 32-byte `device_pepper`,
/// profile `folder_name`, and `pin`.
pub fn derive_pin_secret(pepper: &[u8; 32], folder_name: &str, pin: &str) -> Zeroizing<String> {
    let mut hasher = blake3::Hasher::new_keyed(pepper);
    hasher.update(b"HUMOCO_PIN_SECRET_V1|");
    hasher.update(folder_name.as_bytes());
    hasher.update(b"|");
    hasher.update(pin.as_bytes());
    Zeroizing::new(hasher.finalize().to_hex().to_string())
}

fn derive_keystore_wrap_key(device_binding_id: &str) -> Zeroizing<[u8; 32]> {
    Zeroizing::new(blake3::derive_key(
        "HUMOCO_PIN_KEYSTORE_WRAP_V1",
        device_binding_id.as_bytes(),
    ))
}

fn keystore_path(keystore_dir: &Path) -> PathBuf {
    keystore_dir.join(PIN_KEYSTORE_FILE)
}

fn load_keystore_file(keystore_dir: &Path) -> Result<PinKeystoreFile, String> {
    let path = keystore_path(keystore_dir);
    let bytes = match fs::read(&path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(PinKeystoreFile::default()),
        Err(e) => return Err(format!("Failed to read PIN keystore: {}", e)),
    };
    // TEMP-COMPAT(v0.13.1): remove before v1.0
    // v0.13.1 `pin_keystore.json` entries had no `"method"` tag (all entries were PIN).
    let mut raw: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|e| format!("Invalid PIN keystore JSON: {}", e))?;
    if let Some(entries) = raw.get_mut("entries").and_then(|v| v.as_object_mut()) {
        for entry in entries.values_mut() {
            if let Some(obj) = entry.as_object_mut() {
                if !obj.contains_key("method") {
                    obj.insert(
                        "method".to_string(),
                        serde_json::Value::String("pin".to_string()),
                    );
                }
            }
        }
    }
    serde_json::from_value(raw).map_err(|e| format!("Invalid PIN keystore JSON: {}", e))
}

fn save_keystore_file(keystore_dir: &Path, store: &PinKeystoreFile) -> Result<(), String> {
    use std::io::Write;
    crate::services::fs_helpers::create_dir_all_restricted(keystore_dir)
        .map_err(|e| format!("Failed to create PIN keystore directory: {}", e))?;
    crate::services::fs_helpers::exclude_path_from_os_backup(keystore_dir);
    let path = keystore_path(keystore_dir);
    let tmp = keystore_dir.join(format!(
        "{}.tmp.{}",
        PIN_KEYSTORE_FILE,
        uuid::Uuid::new_v4()
    ));
    let bytes = serde_json::to_vec_pretty(store)
        .map_err(|e| format!("Failed to serialize PIN keystore: {}", e))?;
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let write_res = (|| -> std::io::Result<()> {
        let mut file = opts.open(&tmp)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(e) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(format!("Failed to write temp PIN keystore: {}", e));
    }
    if let Err(e) = fs::rename(&tmp, &path) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("Failed to commit PIN keystore: {}", e));
    }
    #[cfg(unix)]
    {
        let dir = fs::File::open(keystore_dir)
            .map_err(|e| format!("Failed to open PIN keystore directory: {}", e))?;
        dir.sync_all()
            .map_err(|e| format!("Failed to sync PIN keystore directory: {}", e))?;
    }
    Ok(())
}

/// Generates a fresh 32-byte random `device_pepper`, persists it encrypted in `pin_keystore.json`,
/// and returns the derived high-entropy secret for `AppService::enable_secondary_auth`.
pub fn create_and_store_pepper(
    keystore_dir: &Path,
    device_binding_id: &str,
    folder_name: &str,
    pin: &str,
    scope: SecondaryScope,
) -> Result<Zeroizing<String>, String> {
    validate_pin_format(pin)?;
    if device_binding_id.trim().is_empty() {
        return Err("Missing device binding identifier for PIN keystore.".to_string());
    }

    let mut pepper = Zeroizing::new([0u8; 32]);
    OsRng.fill_bytes(&mut *pepper);

    let wrap_key = derive_keystore_wrap_key(device_binding_id);
    let encrypted = crypto::encrypt_data(&wrap_key, pepper.as_ref())
        .map_err(|e| format!("Failed to encrypt device pepper: {}", e))?;

    let now = current_unix_secs();
    with_keystore_lock::<_, String>(keystore_dir, || {
        let mut store = load_keystore_file(keystore_dir)?;
        store.entries.insert(
            folder_name.to_string(),
            PinKeystoreEntry::Pin {
                encrypted_pepper_b64: B64.encode(encrypted),
                failed_attempts: 0,
                scope,
                password_check_stage: 0,
                next_password_check_at: Some(now.saturating_add(PASSWORD_CHECK_INTERVAL_SECS[0])),
            },
        );
        save_keystore_file(keystore_dir, &store)?;
        Ok(())
    })?;

    Ok(derive_pin_secret(&pepper, folder_name, pin))
}

pub fn get_entry(
    keystore_dir: &Path,
    folder_name: &str,
) -> Result<Option<PinKeystoreEntry>, String> {
    with_keystore_lock::<_, String>(keystore_dir, || {
        let store = load_keystore_file(keystore_dir)?;
        Ok(store.entries.get(folder_name).cloned())
    })
}

pub fn store_biometric_entry(
    keystore_dir: &Path,
    folder_name: &str,
    key_alias: String,
    iv_b64: String,
    ciphertext_b64: String,
    scope: SecondaryScope,
) -> Result<(), String> {
    let now = current_unix_secs();
    with_keystore_lock::<_, String>(keystore_dir, || {
        let mut store = load_keystore_file(keystore_dir)?;
        store.entries.insert(
            folder_name.to_string(),
            PinKeystoreEntry::Biometric {
                key_alias,
                iv_b64,
                ciphertext_b64,
                failed_attempts: 0,
                scope,
                password_check_stage: 0,
                next_password_check_at: Some(now.saturating_add(PASSWORD_CHECK_INTERVAL_SECS[0])),
            },
        );
        save_keystore_file(keystore_dir, &store)
    })
}

/// Persists reported biometric strikes from Android into `pin_keystore.json` without
/// ever lowering the stored counter or exceeding `MAX_PIN_ATTEMPTS`.
pub fn sync_biometric_failed_attempts(
    keystore_dir: &Path,
    folder_name: &str,
    reported_attempts: u8,
) -> Result<u8, String> {
    with_keystore_lock::<_, String>(keystore_dir, || {
        let mut store = load_keystore_file(keystore_dir)?;
        let Some(entry) = store.entries.get_mut(folder_name) else {
            return Ok(0);
        };
        let next = entry
            .failed_attempts()
            .max(reported_attempts)
            .min(MAX_PIN_ATTEMPTS);
        if next != entry.failed_attempts() {
            entry.set_failed_attempts(next);
            save_keystore_file(keystore_dir, &store)?;
        }
        Ok(next)
    })
}

/// Canonical single wipe helper for ALL daily-access credentials of a profile
/// (PIN pepper, biometric keystore blob, Android hardware Keystore alias, and one-shot grant).
pub fn wipe_daily_auth_for_profile(
    backend: &dyn crate::biometric::BiometricBackend,
    keystore_dir: &Path,
    folder_name: &str,
    state: Option<&crate::state::AppState>,
) {
    let alias = get_entry(keystore_dir, folder_name)
        .ok()
        .flatten()
        .and_then(|e| e.biometric_alias().map(str::to_string))
        .unwrap_or_else(|| biometric_key_alias(folder_name));
    let _ = remove_entry(keystore_dir, folder_name);
    backend.wipe_key(&alias);
    if let Some(st) = state {
        st.clear_one_shot_pin_grant();
    }
}

pub fn remove_entry(keystore_dir: &Path, folder_name: &str) -> Result<(), String> {
    with_keystore_lock::<_, String>(keystore_dir, || {
        let mut store = load_keystore_file(keystore_dir)?;
        if store.entries.remove(folder_name).is_some() {
            save_keystore_file(keystore_dir, &store)?;
        }
        Ok(())
    })
}

pub fn restore_entry(
    keystore_dir: &Path,
    folder_name: &str,
    previous: Option<PinKeystoreEntry>,
) -> Result<(), String> {
    with_keystore_lock::<_, String>(keystore_dir, || {
        let mut store = load_keystore_file(keystore_dir)?;
        match previous {
            Some(entry) => {
                store.entries.insert(folder_name.to_string(), entry);
            }
            None => {
                store.entries.remove(folder_name);
            }
        }
        save_keystore_file(keystore_dir, &store)
    })
}

/// Increments `failed_attempts` BEFORE attempting PIN unlock (crash-safe strike counter) and
/// decrypts the `device_pepper` to derive the candidate secondary secret.
pub fn begin_pin_attempt(
    keystore_dir: &Path,
    device_binding_id: &str,
    folder_name: &str,
    pin: &str,
) -> Result<(Zeroizing<String>, u8), PinAttemptError> {
    validate_pin_format(pin).map_err(PinAttemptError::InvalidFormat)?;
    let (current_attempt, enc_b64) =
        with_keystore_lock::<_, PinAttemptError>(keystore_dir, || {
            let mut store = load_keystore_file(keystore_dir).map_err(PinAttemptError::Storage)?;
            let entry = store.entries.get_mut(folder_name).ok_or_else(|| {
                PinAttemptError::NotEnabled(
                    "PIN is not enabled for this profile on this device.".to_string(),
                )
            })?;
            let PinKeystoreEntry::Pin {
                encrypted_pepper_b64,
                failed_attempts,
                ..
            } = entry
            else {
                return Err(PinAttemptError::NotEnabled(
                    "PIN is not enabled for this profile on this device.".to_string(),
                ));
            };

            if *failed_attempts >= MAX_PIN_ATTEMPTS {
                return Err(PinAttemptError::MaxAttemptsReached);
            }

            *failed_attempts = failed_attempts.saturating_add(1);
            let current_attempt = *failed_attempts;
            let enc_b64 = encrypted_pepper_b64.clone();
            save_keystore_file(keystore_dir, &store).map_err(PinAttemptError::Storage)?;
            Ok((current_attempt, enc_b64))
        })?;

    let encrypted = B64
        .decode(&enc_b64)
        .map_err(|e| PinAttemptError::Storage(format!("Corrupt PIN keystore entry: {}", e)))?;
    let wrap_key = derive_keystore_wrap_key(device_binding_id);
    let plain = Zeroizing::new(crypto::decrypt_data(&wrap_key, &encrypted).map_err(|_| {
        PinAttemptError::DeviceMismatch(
            "Failed to unwrap device pepper (device identity changed).".to_string(),
        )
    })?);
    if plain.len() != 32 {
        return Err(PinAttemptError::Storage(
            "Invalid unwrapped pepper length.".to_string(),
        ));
    }
    let mut pepper = Zeroizing::new([0u8; 32]);
    pepper.as_mut().copy_from_slice(plain.as_slice());

    Ok((
        derive_pin_secret(&pepper, folder_name, pin),
        current_attempt,
    ))
}

pub fn reset_failed_attempts(keystore_dir: &Path, folder_name: &str) -> Result<(), String> {
    with_keystore_lock::<_, String>(keystore_dir, || {
        let mut store = load_keystore_file(keystore_dir)?;
        if let Some(entry) = store.entries.get_mut(folder_name) {
            entry.set_failed_attempts(0);
            save_keystore_file(keystore_dir, &store)?;
        }
        Ok(())
    })
}

/// Single post-login hook for daily auth (PIN / Biometric): resets strike count and,
/// if the password check reminder was due, snoozes it by 24h without advancing stage.
pub fn record_daily_login_success_at(
    keystore_dir: &Path,
    folder_name: &str,
    now_secs: u64,
) -> Result<(), String> {
    with_keystore_lock::<_, String>(keystore_dir, || {
        let mut store = load_keystore_file(keystore_dir)?;
        let Some(entry) = store.entries.get_mut(folder_name) else {
            return Ok(());
        };
        let mut changed = false;
        if entry.failed_attempts() != 0 {
            entry.set_failed_attempts(0);
            changed = true;
        }
        let stage = entry.password_check_stage();
        match entry.next_password_check_at() {
            None => {
                let initialized =
                    now_secs.saturating_add(PASSWORD_CHECK_INTERVAL_SECS[stage as usize]);
                entry.set_password_check_schedule(stage, Some(initialized));
                changed = true;
            }
            Some(next) if next > now_secs.saturating_add(PASSWORD_CHECK_MAX_INTERVAL_SECS) => {
                let capped = now_secs.saturating_add(PASSWORD_CHECK_INTERVAL_SECS[stage as usize]);
                entry.set_password_check_schedule(stage, Some(capped));
                changed = true;
            }
            Some(next) if now_secs >= next => {
                entry.set_password_check_schedule(
                    stage,
                    Some(now_secs.saturating_add(PASSWORD_CHECK_SNOOZE_SECS)),
                );
                changed = true;
            }
            Some(_) => {}
        }
        if changed {
            save_keystore_file(keystore_dir, &store)?;
        }
        Ok(())
    })
}

pub fn record_daily_login_success(keystore_dir: &Path, folder_name: &str) -> Result<(), String> {
    record_daily_login_success_at(keystore_dir, folder_name, current_unix_secs())
}

/// Single post-hook for genuine master/profile password verification: resets strike count,
/// advances the reminder stage ONLY when the reminder was actually due (otherwise keeps stage
/// and refreshes the timer), and returns the biometric key alias if enrolled so the caller
/// can also clear Android's persistent strike counter.
pub fn record_master_password_verified_at(
    keystore_dir: &Path,
    folder_name: &str,
    now_secs: u64,
) -> Result<Option<String>, String> {
    with_keystore_lock::<_, String>(keystore_dir, || {
        let mut store = load_keystore_file(keystore_dir)?;
        let Some(entry) = store.entries.get_mut(folder_name) else {
            return Ok(None);
        };
        entry.set_failed_attempts(0);
        let current_stage = entry.password_check_stage();
        let next_stage = if entry.is_password_check_due(now_secs) {
            current_stage
                .saturating_add(1)
                .min((PASSWORD_CHECK_INTERVAL_SECS.len() - 1) as u8)
        } else {
            current_stage
        };
        let next_at = now_secs.saturating_add(PASSWORD_CHECK_INTERVAL_SECS[next_stage as usize]);
        entry.set_password_check_schedule(next_stage, Some(next_at));
        let alias = entry.biometric_alias().map(str::to_string);
        save_keystore_file(keystore_dir, &store)?;
        Ok(alias)
    })
}

pub fn record_master_password_verified(
    keystore_dir: &Path,
    folder_name: &str,
) -> Result<Option<String>, String> {
    record_master_password_verified_at(keystore_dir, folder_name, current_unix_secs())
}

/// Atomically rolls back one failed daily-auth attempt under the keystore file lock when verification
/// failed for a non-authentication reason (e.g. fork lock or I/O error), never resetting to `0`.
pub fn revert_last_attempt(keystore_dir: &Path, folder_name: &str) -> Result<(), String> {
    with_keystore_lock::<_, String>(keystore_dir, || {
        let mut store = load_keystore_file(keystore_dir)?;
        if let Some(entry) = store.entries.get_mut(folder_name) {
            let next = entry.failed_attempts().saturating_sub(1);
            entry.set_failed_attempts(next);
            save_keystore_file(keystore_dir, &store)?;
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDirGuard(PathBuf);
    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn temp_keystore_dir(label: &str) -> TempDirGuard {
        let dir = std::env::temp_dir().join(format!(
            "humoco_pin_keystore_test_{}_{}",
            label,
            uuid::Uuid::new_v4()
        ));
        fs::create_dir_all(&dir).unwrap();
        TempDirGuard(dir)
    }

    #[test]
    fn test_validate_pin_format_and_scope() {
        for invalid_pin in ["1234", "12345", "123456789", "1234567890", "12ab56"] {
            assert_eq!(
                validate_pin_format(invalid_pin).unwrap_err(),
                "PIN must consist of 6 to 8 digits.",
                "expected exact PIN validation error for '{invalid_pin}'"
            );
        }
        for valid_pin in ["123456", "1234567", "12345678"] {
            assert_eq!(validate_pin_format(valid_pin), Ok(()));
        }

        assert_eq!(scope_to_str(SecondaryScope::DailyPay), "dailyPay");
        assert_eq!(scope_to_str(SecondaryScope::ReceiveOnly), "receiveOnly");
        assert_eq!(parse_scope("dailyPay").unwrap(), SecondaryScope::DailyPay);
        for bad_scope in ["receiveOnly", "daily_pay", "receive_only", "full"] {
            assert_eq!(
                parse_scope(bad_scope).unwrap_err(),
                format!("Unsupported PIN scope: {bad_scope}")
            );
        }
    }

    #[test]
    fn test_pepper_creation_strike_progression_reset_and_remove() {
        let dir = temp_keystore_dir("lifecycle");
        let dev = "device-binding-1";
        let folder = "profile_a";
        let pin = "246810";

        let secret =
            create_and_store_pepper(&dir.0, dev, folder, pin, SecondaryScope::DailyPay).unwrap();
        assert_eq!(secret.len(), 64);

        let entry = get_entry(&dir.0, folder)
            .unwrap()
            .expect("entry must exist");
        assert_eq!(entry.failed_attempts(), 0);
        assert_eq!(entry.scope(), SecondaryScope::DailyPay);
        assert_eq!(entry.method_str(), "pin");

        // Strike 1
        let (derived, attempt) = begin_pin_attempt(&dir.0, dev, folder, pin).unwrap();
        assert_eq!(attempt, 1);
        assert_eq!(derived.as_str(), secret.as_str());

        // Strike 2: device mismatch fails unwrapping with PinAttemptError::DeviceMismatch
        let mismatch = begin_pin_attempt(&dir.0, "other-device", folder, pin);
        assert!(matches!(mismatch, Err(PinAttemptError::DeviceMismatch(_))));

        // Remaining strikes up to MAX_PIN_ATTEMPTS = 5
        for expected_attempt in 3..=MAX_PIN_ATTEMPTS {
            let (derived, attempt) = begin_pin_attempt(&dir.0, dev, folder, pin).unwrap();
            assert_eq!(attempt, expected_attempt);
            assert_eq!(derived.as_str(), secret.as_str());
        }

        // Once MAX_PIN_ATTEMPTS is reached, any further attempt refuses before unwrapping pepper
        let exhausted = begin_pin_attempt(&dir.0, dev, folder, pin);
        assert_eq!(exhausted.unwrap_err(), PinAttemptError::MaxAttemptsReached);

        // Lockdown / success recovery resets failed_attempts without wiping entry
        reset_failed_attempts(&dir.0, folder).unwrap();
        let after_reset = get_entry(&dir.0, folder).unwrap().unwrap();
        assert_eq!(after_reset.failed_attempts(), 0);

        // Remove entry cleans keystore slot
        remove_entry(&dir.0, folder).unwrap();
        assert!(get_entry(&dir.0, folder).unwrap().is_none());
    }

    #[test]
    fn test_corrupt_pin_keystore_refuses_overwrite() {
        let dir = temp_keystore_dir("corrupt");
        let path = keystore_path(&dir.0);
        let corrupt = b"{not-valid-json";
        fs::write(&path, corrupt).unwrap();

        let err = create_and_store_pepper(
            &dir.0,
            "dev-1",
            "profile_b",
            "246810",
            SecondaryScope::DailyPay,
        )
        .unwrap_err();
        assert!(err.contains("Invalid PIN keystore JSON"));
        assert_eq!(fs::read(&path).unwrap(), corrupt);
    }

    #[test]
    fn test_pin_keystore_restore_entry_error_variants_and_display() {
        let dir = temp_keystore_dir("variants");
        let dev = "dev-binding-xyz";
        let folder = "profile_variants";

        let blank_dev_err =
            create_and_store_pepper(&dir.0, "   ", folder, "123456", SecondaryScope::DailyPay)
                .unwrap_err();
        assert_eq!(
            blank_dev_err,
            "Missing device binding identifier for PIN keystore."
        );

        let p1 = [0x11u8; 32];
        let p2 = [0x22u8; 32];
        let s1 = derive_pin_secret(&p1, "prof_a", "123456");
        assert_eq!(
            s1.as_str(),
            derive_pin_secret(&p1, "prof_a", "123456").as_str()
        );
        assert_ne!(
            s1.as_str(),
            derive_pin_secret(&p2, "prof_a", "123456").as_str()
        );
        assert_ne!(
            s1.as_str(),
            derive_pin_secret(&p1, "prof_b", "123456").as_str()
        );
        assert_ne!(
            s1.as_str(),
            derive_pin_secret(&p1, "prof_a", "654321").as_str()
        );

        assert_eq!(
            begin_pin_attempt(&dir.0, dev, folder, "12345").unwrap_err(),
            PinAttemptError::InvalidFormat("PIN must consist of 6 to 8 digits.".to_string())
        );
        assert_eq!(
            begin_pin_attempt(&dir.0, dev, folder, "123456").unwrap_err(),
            PinAttemptError::NotEnabled(
                "PIN is not enabled for this profile on this device.".to_string()
            )
        );
        assert_eq!(
            PinAttemptError::MaxAttemptsReached.to_string(),
            "Maximum PIN attempts already exhausted."
        );
        assert_eq!(
            PinAttemptError::from("custom storage msg".to_string()).to_string(),
            "custom storage msg"
        );

        create_and_store_pepper(&dir.0, dev, folder, "246810", SecondaryScope::DailyPay).unwrap();
        let saved = get_entry(&dir.0, folder).unwrap().unwrap();
        remove_entry(&dir.0, folder).unwrap();
        assert!(get_entry(&dir.0, folder).unwrap().is_none());

        restore_entry(&dir.0, folder, Some(saved.clone())).unwrap();
        let restored = get_entry(&dir.0, folder).unwrap().unwrap();
        assert_eq!(restored.method_str(), saved.method_str());
        assert_eq!(restored.failed_attempts(), saved.failed_attempts());
        assert_eq!(restored.scope(), saved.scope());

        restore_entry(
            &dir.0,
            folder,
            Some(PinKeystoreEntry::Pin {
                encrypted_pepper_b64: "!!!not-base64!!!".to_string(),
                failed_attempts: 0,
                scope: SecondaryScope::DailyPay,
                password_check_stage: 0,
                next_password_check_at: None,
            }),
        )
        .unwrap();
        match begin_pin_attempt(&dir.0, dev, folder, "246810").unwrap_err() {
            PinAttemptError::Storage(msg) => {
                assert!(msg.starts_with("Corrupt PIN keystore entry:"), "got: {msg}");
            }
            other => panic!("expected Corrupt PIN keystore entry, got: {other:?}"),
        }

        let short_wrapped =
            crypto::encrypt_data(&derive_keystore_wrap_key(dev), b"short-pepper").unwrap();
        restore_entry(
            &dir.0,
            folder,
            Some(PinKeystoreEntry::Pin {
                encrypted_pepper_b64: B64.encode(short_wrapped),
                failed_attempts: 0,
                scope: SecondaryScope::DailyPay,
                password_check_stage: 0,
                next_password_check_at: None,
            }),
        )
        .unwrap();
        assert_eq!(
            begin_pin_attempt(&dir.0, dev, folder, "246810").unwrap_err(),
            PinAttemptError::Storage("Invalid unwrapped pepper length.".to_string())
        );

        restore_entry(&dir.0, folder, None).unwrap();
        assert!(get_entry(&dir.0, folder).unwrap().is_none());
    }

    #[test]
    fn test_with_keystore_lock_rejects_non_regular_lock_path() {
        // Positive baseline: clean directory succeeds.
        let ok_dir = temp_keystore_dir("ok_lock");
        assert_eq!(
            with_keystore_lock::<_, String>(&ok_dir.0, || Ok(42)).unwrap(),
            42
        );

        // Directory at lock path must fail closed.
        let dir = temp_keystore_dir("non_reg_lock");
        fs::create_dir_all(dir.0.join(PIN_KEYSTORE_LOCK_FILE)).unwrap();
        let err = with_keystore_lock::<(), String>(&dir.0, || Ok(()))
            .expect_err("directory lock path must be rejected");
        assert!(
            err.starts_with("Refusing non-regular PIN keystore lock file at "),
            "unexpected error: {err}"
        );

        // Symlink at lock path must fail closed.
        #[cfg(unix)]
        {
            let sym_dir = temp_keystore_dir("sym_lock");
            let target = sym_dir.0.join("real_target.lock");
            fs::write(&target, b"").unwrap();
            std::os::unix::fs::symlink(&target, sym_dir.0.join(PIN_KEYSTORE_LOCK_FILE)).unwrap();
            let sym_err = with_keystore_lock::<(), String>(&sym_dir.0, || Ok(()))
                .expect_err("symlink lock path must be rejected");
            assert!(
                sym_err.starts_with("Refusing non-regular PIN keystore lock file at "),
                "unexpected symlink error: {sym_err}"
            );
        }
    }

    #[test]
    fn f23_revert_last_attempt_decrements_atomically_and_saturates_at_zero() {
        let dir = temp_keystore_dir("f23_revert");
        let dev = "dev-f23";
        let folder = "prof-f23";
        create_and_store_pepper(&dir.0, dev, folder, "246810", SecondaryScope::DailyPay).unwrap();

        for expected in 1..=3 {
            let (_s, attempt) = begin_pin_attempt(&dir.0, dev, folder, "000000").unwrap();
            assert_eq!(attempt, expected);
        }
        assert_eq!(
            get_entry(&dir.0, folder)
                .unwrap()
                .unwrap()
                .failed_attempts(),
            3
        );

        revert_last_attempt(&dir.0, folder).unwrap();
        assert_eq!(
            get_entry(&dir.0, folder)
                .unwrap()
                .unwrap()
                .failed_attempts(),
            2,
            "F23: revert_last_attempt must decrement by exactly 1, never reset to 0"
        );
        revert_last_attempt(&dir.0, folder).unwrap();
        revert_last_attempt(&dir.0, folder).unwrap();
        revert_last_attempt(&dir.0, folder).unwrap();
        assert_eq!(
            get_entry(&dir.0, folder)
                .unwrap()
                .unwrap()
                .failed_attempts(),
            0,
            "F23: revert_last_attempt must saturate cleanly at 0"
        );
    }

    #[test]
    fn password_check_schedule_progresses_only_when_due_and_snoozes_without_advancing() {
        let dir = temp_keystore_dir("pw_check");
        let folder = "prof-pw-check";
        let t0: u64 = 1_760_000_000;

        // Legacy JSON without new fields deserializes cleanly via #[serde(default)]
        let legacy_json = serde_json::json!({
            "entries": {
                folder: {
                    "method": "biometric",
                    "keyAlias": "humoco_bio_v1_test",
                    "ivB64": "aXY=",
                    "ciphertextB64": "Y3Q=",
                    "failedAttempts": 2,
                    "scope": "dailyPay"
                }
            }
        });
        fs::write(keystore_path(&dir.0), legacy_json.to_string()).unwrap();
        let legacy_entry = get_entry(&dir.0, folder).unwrap().unwrap();
        assert_eq!(legacy_entry.password_check_stage(), 0);
        assert_eq!(legacy_entry.next_password_check_at(), None);
        assert!(!legacy_entry.is_password_check_due(t0));
        assert_eq!(legacy_entry.failed_attempts(), 2);

        // First daily login on a legacy entry bootstraps next_password_check_at (stage 0 -> +1d)
        record_daily_login_success_at(&dir.0, folder, t0).unwrap();
        let bootstrapped = get_entry(&dir.0, folder).unwrap().unwrap();
        assert_eq!(bootstrapped.failed_attempts(), 0);
        assert_eq!(bootstrapped.password_check_stage(), 0);
        assert_eq!(
            bootstrapped.next_password_check_at(),
            Some(t0 + PASSWORD_CHECK_INTERVAL_SECS[0])
        );

        // Set explicit schedule at t0 + 1 day (stage 0)
        store_biometric_entry(
            &dir.0,
            folder,
            "humoco_bio_v1_test".to_string(),
            "aXY=".to_string(),
            "Y3Q=".to_string(),
            SecondaryScope::DailyPay,
        )
        .unwrap();
        let mut entry = get_entry(&dir.0, folder).unwrap().unwrap();
        entry.set_password_check_schedule(0, Some(t0 + PASSWORD_CHECK_INTERVAL_SECS[0]));
        restore_entry(&dir.0, folder, Some(entry)).unwrap();

        // Early voluntary master password verification before due date must NOT skip stage 0 -> 1
        let alias = record_master_password_verified_at(&dir.0, folder, t0 + 300).unwrap();
        assert_eq!(alias.as_deref(), Some("humoco_bio_v1_test"));
        let after_early = get_entry(&dir.0, folder).unwrap().unwrap();
        assert_eq!(after_early.password_check_stage(), 0);
        assert_eq!(
            after_early.next_password_check_at(),
            Some(t0 + 300 + PASSWORD_CHECK_INTERVAL_SECS[0])
        );

        // Once due, daily login snoozes by 24h without advancing stage
        let due_t1 = t0 + 300 + PASSWORD_CHECK_INTERVAL_SECS[0];
        assert!(after_early.is_password_check_due(due_t1));
        record_daily_login_success_at(&dir.0, folder, due_t1).unwrap();
        let after_snooze = get_entry(&dir.0, folder).unwrap().unwrap();
        assert_eq!(after_snooze.password_check_stage(), 0);
        assert_eq!(
            after_snooze.next_password_check_at(),
            Some(due_t1 + PASSWORD_CHECK_SNOOZE_SECS)
        );
        assert!(!after_snooze.is_password_check_due(due_t1 + PASSWORD_CHECK_SNOOZE_SECS - 1));

        // Master password verification once due advances stage 0 -> 1 (7d) -> 2 (30d) -> 2 (30d)
        let due_t2 = due_t1 + PASSWORD_CHECK_SNOOZE_SECS;
        record_master_password_verified_at(&dir.0, folder, due_t2).unwrap();
        let stage1 = get_entry(&dir.0, folder).unwrap().unwrap();
        assert_eq!(stage1.password_check_stage(), 1);
        assert_eq!(
            stage1.next_password_check_at(),
            Some(due_t2 + PASSWORD_CHECK_INTERVAL_SECS[1])
        );

        let due_t3 = due_t2 + PASSWORD_CHECK_INTERVAL_SECS[1];
        record_master_password_verified_at(&dir.0, folder, due_t3).unwrap();
        let stage2 = get_entry(&dir.0, folder).unwrap().unwrap();
        assert_eq!(stage2.password_check_stage(), 2);
        assert_eq!(
            stage2.next_password_check_at(),
            Some(due_t3 + PASSWORD_CHECK_INTERVAL_SECS[2])
        );

        let due_t4 = due_t3 + PASSWORD_CHECK_INTERVAL_SECS[2];
        record_master_password_verified_at(&dir.0, folder, due_t4).unwrap();
        let stage2_cap = get_entry(&dir.0, folder).unwrap().unwrap();
        assert_eq!(stage2_cap.password_check_stage(), 2);
        assert_eq!(
            stage2_cap.next_password_check_at(),
            Some(due_t4 + PASSWORD_CHECK_INTERVAL_SECS[2])
        );

        // Future-clock clamp: timestamp far beyond 30d does NOT trigger due, and daily login caps it
        let mut far_future = stage2_cap.clone();
        far_future.set_password_check_schedule(1, Some(due_t4 + 365 * 86_400));
        restore_entry(&dir.0, folder, Some(far_future)).unwrap();
        let loaded_far = get_entry(&dir.0, folder).unwrap().unwrap();
        assert!(!loaded_far.is_password_check_due(due_t4));
        record_daily_login_success_at(&dir.0, folder, due_t4).unwrap();
        let capped = get_entry(&dir.0, folder).unwrap().unwrap();
        assert_eq!(
            capped.next_password_check_at(),
            Some(due_t4 + PASSWORD_CHECK_INTERVAL_SECS[1])
        );
    }

    #[test]
    fn sync_biometric_failed_attempts_is_monotonic_and_clamped_at_max() {
        let dir = temp_keystore_dir("bio_strikes");
        let folder = "prof-bio-strikes";
        store_biometric_entry(
            &dir.0,
            folder,
            "humoco_bio_v1_strikes".to_string(),
            "aXY=".to_string(),
            "Y3Q=".to_string(),
            SecondaryScope::DailyPay,
        )
        .unwrap();

        assert_eq!(sync_biometric_failed_attempts(&dir.0, folder, 2).unwrap(), 2);
        // Never lowers an already persisted higher count
        assert_eq!(sync_biometric_failed_attempts(&dir.0, folder, 1).unwrap(), 2);
        assert_eq!(sync_biometric_failed_attempts(&dir.0, folder, 4).unwrap(), 4);
        // Clamps above MAX_PIN_ATTEMPTS
        assert_eq!(
            sync_biometric_failed_attempts(&dir.0, folder, 9).unwrap(),
            MAX_PIN_ATTEMPTS
        );
    }

    #[test]
    fn temp_compat_v0_13_1_pin_keystore_entry_without_method_loads_and_verifies() {
        let dir = temp_keystore_dir("compat_v0131");
        let folder = "prof-v0131";
        let device_id = "dev-v0131";
        let pin = "246810";

        // Positive baseline: create current entry, then strip `"method"` and schedule fields
        // to reproduce the exact v0.13.1 on-disk layout.
        let expected_secret =
            create_and_store_pepper(&dir.0, device_id, folder, pin, SecondaryScope::DailyPay)
                .unwrap();
        let mut raw: serde_json::Value =
            serde_json::from_slice(&fs::read(keystore_path(&dir.0)).unwrap()).unwrap();
        let obj = raw["entries"][folder].as_object_mut().unwrap();
        assert_eq!(
            obj.remove("method"),
            Some(serde_json::Value::String("pin".to_string()))
        );
        obj.remove("passwordCheckStage");
        obj.remove("nextPasswordCheckAt");
        obj.insert("failedAttempts".to_string(), serde_json::json!(1));
        fs::write(keystore_path(&dir.0), raw.to_string()).unwrap();

        let entry = get_entry(&dir.0, folder)
            .expect("v0.13.1 pin_keystore.json must load cleanly")
            .expect("entry must be present");
        assert_eq!(entry.method_str(), "pin");
        assert_eq!(entry.scope(), SecondaryScope::DailyPay);
        assert_eq!(entry.failed_attempts(), 1);
        assert_eq!(entry.password_check_stage(), 0);
        assert_eq!(entry.next_password_check_at(), None);

        // Verify PIN unwrap still derives the identical secondary secret and upgrades on write.
        let (derived_secret, attempt) =
            begin_pin_attempt(&dir.0, device_id, folder, pin).expect("PIN attempt must succeed");
        assert_eq!(attempt, 2);
        assert_eq!(derived_secret.as_str(), expected_secret.as_str());
    }
}
