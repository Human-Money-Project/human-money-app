#[cfg(not(target_os = "android"))]
use base64::engine::general_purpose::STANDARD as B64;
#[cfg(target_os = "android")]
use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BiometricPromptText {
    pub title: String,
    pub subtitle: String,
    pub negative_text: String,
}

impl Default for BiometricPromptText {
    fn default() -> Self {
        Self {
            title: "Human Money".to_string(),
            subtitle: "Verify your identity to unlock".to_string(),
            negative_text: "Cancel".to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BiometricEnrollOutput {
    pub iv_b64: String,
    pub ciphertext_b64: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BiometricError {
    Unavailable,
    Cancelled { failed_attempts: u8 },
    Invalidated,
    Lockout,
    Failed(String),
}

impl BiometricError {
    pub fn from_plugin_message(msg: &str) -> Self {
        if msg.contains("BIOMETRIC_INVALIDATED") {
            Self::Invalidated
        } else if msg.contains("BIOMETRIC_LOCKOUT") {
            Self::Lockout
        } else if let Some(idx) = msg.find("BIOMETRIC_CANCELLED") {
            let tail = &msg[idx + "BIOMETRIC_CANCELLED".len()..];
            let failed_attempts = tail
                .strip_prefix(':')
                .map(|rest| {
                    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
                    digits.parse::<u8>().unwrap_or(0)
                })
                .unwrap_or(0);
            Self::Cancelled { failed_attempts }
        } else if msg.contains("BIOMETRIC_UNAVAILABLE") {
            Self::Unavailable
        } else {
            Self::Failed(msg.to_string())
        }
    }
}

impl std::fmt::Display for BiometricError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unavailable => f.write_str("Biometric authentication is unavailable."),
            Self::Cancelled { .. } => f.write_str("Biometric authentication was cancelled."),
            Self::Invalidated => {
                f.write_str("Biometric key invalidated due to system biometric changes.")
            }
            Self::Lockout => {
                f.write_str("Biometric authentication locked out after too many failed attempts.")
            }
            Self::Failed(msg) => f.write_str(msg),
        }
    }
}

impl std::error::Error for BiometricError {}

pub trait BiometricBackend: Send + Sync {
    fn is_available(&self) -> bool;
    fn enroll_secret(
        &self,
        alias: &str,
        secret_bytes: &[u8],
        prompt: &BiometricPromptText,
    ) -> Result<BiometricEnrollOutput, BiometricError>;
    #[allow(clippy::too_many_arguments)]
    fn unwrap_secret(
        &self,
        alias: &str,
        iv_b64: &str,
        ciphertext_b64: &str,
        prompt: &BiometricPromptText,
        prior_attempts: u8,
        max_attempts: u8,
    ) -> Result<Zeroizing<Vec<u8>>, BiometricError>;
    fn reset_attempts(&self, alias: &str);
    fn wipe_key(&self, alias: &str);
}

pub fn secret_bytes_to_hex(secret_bytes: &[u8]) -> Zeroizing<String> {
    Zeroizing::new(hex::encode(secret_bytes))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
struct IsAvailablePayload {}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
struct IsAvailableResponse {
    available: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
struct EnrollPayload<'a> {
    alias: &'a str,
    secret_b64: &'a str,
    title: &'a str,
    subtitle: &'a str,
    negative_text: &'a str,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
struct EnrollResponse {
    iv_b64: String,
    ciphertext_b64: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
struct UnwrapPayload<'a> {
    alias: &'a str,
    iv_b64: &'a str,
    ciphertext_b64: &'a str,
    title: &'a str,
    subtitle: &'a str,
    negative_text: &'a str,
    prior_attempts: u8,
    max_attempts: u8,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
struct UnwrapResponse {
    secret_b64: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
struct WipePayload<'a> {
    alias: &'a str,
}

#[cfg(target_os = "android")]
pub struct AndroidBiometricHandle<R: tauri::Runtime>(pub tauri::plugin::PluginHandle<R>);

#[cfg(target_os = "android")]
pub fn init_plugin<R: tauri::Runtime>() -> tauri::plugin::TauriPlugin<R> {
    use tauri::Manager;
    tauri::plugin::Builder::new("humoco-biometric")
        .setup(|app, api| {
            let handle = api.register_android_plugin("human.money.app", "BiometricPlugin")?;
            app.manage(AndroidBiometricHandle(handle));
            Ok(())
        })
        .build()
}

pub struct SystemBiometricBackend<'a> {
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    app: Option<&'a tauri::AppHandle>,
}

impl<'a> SystemBiometricBackend<'a> {
    pub fn new(app: Option<&'a tauri::AppHandle>) -> Self {
        Self { app }
    }
}

impl BiometricBackend for SystemBiometricBackend<'_> {
    fn is_available(&self) -> bool {
        #[cfg(target_os = "android")]
        {
            use tauri::Manager;
            let Some(app) = self.app else {
                return false;
            };
            let Some(handle) = app.try_state::<AndroidBiometricHandle<tauri::Wry>>() else {
                return false;
            };
            handle
                .0
                .run_mobile_plugin::<IsAvailableResponse>("isAvailable", IsAvailablePayload {})
                .map(|r| r.available)
                .unwrap_or(false)
        }
        #[cfg(not(target_os = "android"))]
        {
            let _ = B64;
            false
        }
    }

    fn enroll_secret(
        &self,
        alias: &str,
        secret_bytes: &[u8],
        prompt: &BiometricPromptText,
    ) -> Result<BiometricEnrollOutput, BiometricError> {
        #[cfg(target_os = "android")]
        {
            use tauri::Manager;
            let app = self.app.ok_or(BiometricError::Unavailable)?;
            let handle = app
                .try_state::<AndroidBiometricHandle<tauri::Wry>>()
                .ok_or(BiometricError::Unavailable)?;
            let secret_b64 = Zeroizing::new(B64.encode(secret_bytes));
            let res: EnrollResponse = handle
                .0
                .run_mobile_plugin(
                    "enrollSecret",
                    EnrollPayload {
                        alias,
                        secret_b64: &secret_b64,
                        title: &prompt.title,
                        subtitle: &prompt.subtitle,
                        negative_text: &prompt.negative_text,
                    },
                )
                .map_err(|e| BiometricError::from_plugin_message(&e.to_string()))?;
            Ok(BiometricEnrollOutput {
                iv_b64: res.iv_b64,
                ciphertext_b64: res.ciphertext_b64,
            })
        }
        #[cfg(not(target_os = "android"))]
        {
            let _ = (alias, secret_bytes, prompt);
            Err(BiometricError::Unavailable)
        }
    }

    fn unwrap_secret(
        &self,
        alias: &str,
        iv_b64: &str,
        ciphertext_b64: &str,
        prompt: &BiometricPromptText,
        prior_attempts: u8,
        max_attempts: u8,
    ) -> Result<Zeroizing<Vec<u8>>, BiometricError> {
        #[cfg(target_os = "android")]
        {
            use tauri::Manager;
            let app = self.app.ok_or(BiometricError::Unavailable)?;
            let handle = app
                .try_state::<AndroidBiometricHandle<tauri::Wry>>()
                .ok_or(BiometricError::Unavailable)?;
            let res: UnwrapResponse = handle
                .0
                .run_mobile_plugin(
                    "unwrapSecret",
                    UnwrapPayload {
                        alias,
                        iv_b64,
                        ciphertext_b64,
                        title: &prompt.title,
                        subtitle: &prompt.subtitle,
                        negative_text: &prompt.negative_text,
                        prior_attempts,
                        max_attempts,
                    },
                )
                .map_err(|e| BiometricError::from_plugin_message(&e.to_string()))?;
            let decoded = B64
                .decode(res.secret_b64.as_bytes())
                .map_err(|e| BiometricError::Failed(format!("Invalid biometric secret: {e}")))?;
            Ok(Zeroizing::new(decoded))
        }
        #[cfg(not(target_os = "android"))]
        {
            let _ = (
                alias,
                iv_b64,
                ciphertext_b64,
                prompt,
                prior_attempts,
                max_attempts,
            );
            Err(BiometricError::Unavailable)
        }
    }

    fn reset_attempts(&self, alias: &str) {
        #[cfg(target_os = "android")]
        {
            use tauri::Manager;
            if let Some(app) = self.app {
                if let Some(handle) = app.try_state::<AndroidBiometricHandle<tauri::Wry>>() {
                    let _ = handle.0.run_mobile_plugin::<serde_json::Value>(
                        "resetAttempts",
                        WipePayload { alias },
                    );
                }
            }
        }
        #[cfg(not(target_os = "android"))]
        {
            let _ = alias;
        }
    }

    fn wipe_key(&self, alias: &str) {
        #[cfg(target_os = "android")]
        {
            use tauri::Manager;
            if let Some(app) = self.app {
                if let Some(handle) = app.try_state::<AndroidBiometricHandle<tauri::Wry>>() {
                    let _ = handle
                        .0
                        .run_mobile_plugin::<serde_json::Value>("wipeKey", WipePayload { alias });
                }
            }
        }
        #[cfg(not(target_os = "android"))]
        {
            let _ = alias;
        }
    }
}

pub fn wipe_key(app: Option<&tauri::AppHandle>, alias: &str) {
    SystemBiometricBackend::new(app).wipe_key(alias);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn from_plugin_message_parses_cancelled_strike_count_and_fallbacks() {
        assert_eq!(
            BiometricError::from_plugin_message("BIOMETRIC_CANCELLED:3"),
            BiometricError::Cancelled { failed_attempts: 3 }
        );
        assert_eq!(
            BiometricError::from_plugin_message("BIOMETRIC_CANCELLED:0"),
            BiometricError::Cancelled { failed_attempts: 0 }
        );
        assert_eq!(
            BiometricError::from_plugin_message("plugin error: BIOMETRIC_CANCELLED:4 trailing"),
            BiometricError::Cancelled { failed_attempts: 4 }
        );
        assert_eq!(
            BiometricError::from_plugin_message("BIOMETRIC_CANCELLED"),
            BiometricError::Cancelled { failed_attempts: 0 }
        );
        assert_eq!(
            BiometricError::from_plugin_message("BIOMETRIC_LOCKOUT"),
            BiometricError::Lockout
        );
        assert_eq!(
            BiometricError::from_plugin_message("BIOMETRIC_INVALIDATED"),
            BiometricError::Invalidated
        );
        assert_eq!(
            BiometricError::from_plugin_message("BIOMETRIC_UNAVAILABLE"),
            BiometricError::Unavailable
        );
        assert_eq!(
            BiometricError::from_plugin_message("UNEXPECTED"),
            BiometricError::Failed("UNEXPECTED".to_string())
        );
        assert_eq!(
            BiometricPromptText::default().subtitle,
            "Verify your identity to unlock"
        );
    }
}
