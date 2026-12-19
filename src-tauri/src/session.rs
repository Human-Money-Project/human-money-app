use crate::models::{
    FrontendAddressBook, StoredAppNotices, StoredOutgoingBundles, StoredOwnMarketProfile,
    TransactionRecord,
};
use crate::settings::{InternalLifecycleState, SecurityPolicy, UiPreferences};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub(crate) fn current_wall_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// Dual-clock inactivity tracker combining monotonic elapsed time and wall-clock time.
///
/// Checking both prevents phone/laptop suspend from pausing the timer (`wall_ms`) while
/// also defending against backward system clock jumps (`mono`).
#[derive(Clone, Copy, Debug)]
pub struct SessionActivity {
    pub last_activity_mono: Instant,
    pub last_activity_wall_ms: u64,
}

impl SessionActivity {
    pub fn now() -> Self {
        Self {
            last_activity_mono: Instant::now(),
            last_activity_wall_ms: current_wall_ms(),
        }
    }

    pub fn is_expired_at(&self, timeout_secs: u64, now_mono: Instant, now_wall_ms: u64) -> bool {
        if timeout_secs == 0 {
            return false;
        }
        let timeout_dur = Duration::from_secs(timeout_secs);
        let timeout_ms = timeout_secs.saturating_mul(1000);
        let mono_expired =
            now_mono.saturating_duration_since(self.last_activity_mono) >= timeout_dur;
        let wall_expired = now_wall_ms.saturating_sub(self.last_activity_wall_ms) >= timeout_ms;
        mono_expired || wall_expired
    }
}

/// Generation-pinned identity token captured at the start of an async operation.
///
/// Any post-`.await` mutation must re-verify this token via `AppState::with_session`
/// so logout, profile switch, or same-profile re-login cleanly discards stale results.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionToken {
    pub generation: u64,
    pub owner_did: String,
}

/// Authorized session bundle pairing a generation-pinned [`SessionToken`] with an optional
/// zeroizing credential resolved at the Tauri IPC boundary (including consumed one-shot PIN grants).
#[derive(Clone)]
pub struct AuthorizedSession {
    pub token: SessionToken,
    password: Option<zeroize::Zeroizing<String>>,
}

impl std::fmt::Debug for AuthorizedSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AuthorizedSession")
            .field("token", &self.token)
            .field("has_password", &self.password.is_some())
            .finish()
    }
}

impl AuthorizedSession {
    pub fn new(token: SessionToken, password: Option<zeroize::Zeroizing<String>>) -> Self {
        Self { token, password }
    }

    pub fn pw(&self) -> Option<&str> {
        self.password.as_deref().map(String::as_str)
    }

    pub fn generation(&self) -> u64 {
        self.token.generation
    }

    pub fn owner_did(&self) -> &str {
        &self.token.owner_did
    }
}

/// Consolidated profile-scoped caches bound to a specific session generation and owner DID.
///
/// Bundling all profile caches under one mutex guarantees atomic clearing on logout/switch and
/// eliminates multi-cache lock-ordering hazards.
#[derive(Clone, Default)]
pub struct ActiveProfileCaches {
    pub generation: u64,
    pub owner_did: String,
    pub history: Option<Vec<TransactionRecord>>,
    pub outgoing_bundles: Option<StoredOutgoingBundles>,
    pub events: Option<Vec<human_money_core::models::wallet_event::WalletEvent>>,
    pub contacts: Option<FrontendAddressBook>,
    pub ui_preferences: Option<UiPreferences>,
    pub security_policy: Option<SecurityPolicy>,
    pub internal_lifecycle: Option<InternalLifecycleState>,
    pub own_market_profile: Option<StoredOwnMarketProfile>,
    pub wot: Option<humoco_wot::TrustRegister>,
    pub recovery_owner: Option<Option<crate::models::recovery::RecoveryOwnerState>>,
    pub guardian_vault: Option<humoco_market::GuardianVaultStore>,
    pub app_notices: Option<StoredAppNotices>,
    pub server_offenders: Option<humoco_wot::ServerOffenderList>,
    pub own_sync_descriptor: Option<Option<humoco_market::DropDescriptor>>,
    pub own_sync_sunset_at: Option<Option<u64>>,
    /// Normalized write_url of own sync endpoint if last probe failed (session-scoped).
    pub own_sync_unreachable_url: Option<String>,
    /// Canonical write_url keys of public sync endpoints whose last probe/sync failed (session-scoped).
    pub unreachable_public_sync_urls: std::collections::HashSet<String>,
    /// `(canonical write_url, channel)` pairs of sync endpoints currently reporting HTTP 507 quota exceeded.
    pub quota_exceeded_sync_urls: std::collections::HashSet<(String, String)>,
    pub post_state: Option<crate::state::StoredPostState>,
    pub post_poll_cache: Option<crate::state::StoredPostPollCache>,
    pub pending_non_contact_payments: Option<Vec<crate::state::StoredPendingNonContactPayment>>,
    pub card_store: Option<humoco_market::CardStore>,
    pub sync_state: Option<crate::state::StoredSyncState>,
    /// True when the latest backup sync probe checked >= 1 active sync target and all
    /// explicitly reported `authorized == false` for `"backup"` with no transport/probe errors.
    pub sync_backup_all_targets_unauthorized: bool,
    /// Latest typed error code from an off-site sync backup attempt (cleared on success).
    pub last_sync_backup_error: Option<String>,
    /// Keyed by `(blob_id, normalized_read_url)` storing unix expiration timestamp (`expires_at_secs`).
    pub media_negative_cache: std::collections::HashMap<(String, String), u64>,
    /// Dual-clock timestamp of the last recorded user activity in this session.
    pub activity: Option<SessionActivity>,
}

impl ActiveProfileCaches {
    pub fn new(generation: u64, owner_did: String) -> Self {
        Self {
            generation,
            owner_did,
            activity: Some(SessionActivity::now()),
            ..Default::default()
        }
    }
}
