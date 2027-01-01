// src-tauri/src/state/mod.rs
mod contacts_repo;
mod profile_cache;
mod session_auth;
mod storage;
mod store_registry;
#[cfg(test)]
mod tests;
mod wot_repo;

use crate::session::ActiveProfileCaches;
use human_money_core::app_service::{AppFacadeError, AppService};
use std::sync::Mutex;

use session_auth::OneShotPinGrant;

pub use crate::models::SyncRevocationFields;
pub use crate::services::sync_endpoints::sync_endpoint_key;
pub use contacts_repo::{
    apply_card_profile_to_contact, apply_revocation_notice,
    apply_revocation_notice_to_address_book, clear_revocation, is_revocation_effective,
    merge_contact_syncs,
};
pub(crate) use contacts_repo::{
    apply_contact_sync_health_batch, attach_group_names, find_card_in_store, find_contact_in_book,
    format_contact_display_name, format_contact_display_name_in_book, format_public_profile_name,
    ingest_card_envelope_in_memory, lookup_contact_name, resolve_display_name,
};
#[cfg(test)]
pub(crate) use contacts_repo::{
    apply_contact_update_from_card, clear_contact_picture_on_card_tombstone,
};
pub(crate) use profile_cache::{
    active_own_sync_descriptor, active_own_sync_sunset_at, ProfileBatchCommit,
};
pub(crate) use session_auth::prune_expired_outgoing_bundles;
pub use session_auth::{PendingProfileLock, ProfileSessionLock, RequiredAccess};
pub(crate) use storage::{apply_app_notices_update, merge_btree_map_3way, merge_sync_state_3way};
pub use storage::{
    get_outgoing_bundle_bytes, load_known_head_receipts_for_anchor, load_outgoing_bundles,
    prepare_outgoing_history_and_bundle_companions, prepare_receive_history_companion,
    record_known_head_receipts, BackupMirrorState, CachedPeerPostSalt, CompanionBlobBatch,
    KnownLockHeadsState, OutboxMessageClass, OutgoingCompanionBatch, PostOutboxEntry,
    SealMirrorState, StoredBackupSyncState, StoredClubSlotHint, StoredPendingNonContactPayment,
    StoredPendingTolerancePayment, StoredPostPollCache, StoredPostState, StoredPrecommitL2Evidence,
    StoredSealSyncState, StoredSyncAdmin, StoredSyncRelocationState, StoredSyncState,
};
pub use store_registry::*;
pub use wot_repo::{canonicalize_did, DidWotSigner};

#[cfg(test)]
use wot_repo::truncate_did;

pub(in crate::state) fn app_state_err(message: String) -> AppFacadeError {
    AppFacadeError::App(human_money_core::error::AppError::StateConflict { message })
}

pub const MAX_APP_NOTICES: usize = 50;
pub const BUNDLE_RETENTION_DAYS: i64 = 90;
pub const ONE_SHOT_PIN_GRANT_PREFIX: &str = "hmc_grant_";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SyncWakeRequest {
    #[serde(default)]
    pub seal: bool,
    #[serde(default)]
    pub seal_net_immediate: bool,
    #[serde(default)]
    pub local_backup: bool,
    #[serde(default)]
    pub sync_backup: bool,
    #[serde(default)]
    pub sync_backup_force: bool,
    #[serde(default)]
    pub deferred_backup: bool,
    #[serde(default)]
    pub post: bool,
    #[serde(default)]
    pub market: bool,
    #[serde(default)]
    pub market_force_upload: bool,
    #[serde(default)]
    pub sync_members: bool,
    #[serde(default)]
    pub lock_refresh: bool,
}

impl SyncWakeRequest {
    pub fn merge(&mut self, other: Self) {
        self.seal |= other.seal;
        self.seal_net_immediate |= other.seal_net_immediate;
        self.local_backup |= other.local_backup;
        self.sync_backup |= other.sync_backup;
        self.sync_backup_force |= other.sync_backup_force;
        self.deferred_backup |= other.deferred_backup;
        self.post |= other.post;
        self.market |= other.market;
        self.market_force_upload |= other.market_force_upload;
        self.sync_members |= other.sync_members;
        self.lock_refresh |= other.lock_refresh;
    }

    pub fn is_empty(&self) -> bool {
        !(self.seal
            || self.seal_net_immediate
            || self.local_backup
            || self.sync_backup
            || self.sync_backup_force
            || self.deferred_backup
            || self.post
            || self.market
            || self.market_force_upload
            || self.sync_members
            || self.lock_refresh)
    }
}

#[derive(Debug, Clone)]
pub struct SyncCoordinatorControl {
    pub is_online: bool,
    pub is_wifi: bool,
    pub is_visible: bool,
    pub visibility_changed_to_visible: bool,
    pub pending_wake: SyncWakeRequest,
    pub origin_cooldowns: std::collections::HashMap<String, std::time::Instant>,
    pub write_unauthorized_origins: std::collections::HashMap<String, std::time::Instant>,
    pub post_507_cooldowns: std::collections::HashMap<String, (std::time::Instant, &'static str)>,
    pub post_space_low_until: std::collections::HashMap<String, std::time::Instant>,
}

impl Default for SyncCoordinatorControl {
    fn default() -> Self {
        Self {
            is_online: true,
            is_wifi: true,
            is_visible: true,
            visibility_changed_to_visible: false,
            pending_wake: SyncWakeRequest::default(),
            origin_cooldowns: std::collections::HashMap::new(),
            write_unauthorized_origins: std::collections::HashMap::new(),
            post_507_cooldowns: std::collections::HashMap::new(),
            post_space_low_until: std::collections::HashMap::new(),
        }
    }
}

/// Central application state shared across Tauri commands and background workers.
///
/// # Lock Ordering Invariant
/// Whenever multiple mutexes on `AppState` must be acquired simultaneously,
/// acquire them strictly in the following total order to prevent deadlocks:
/// `recovery_op_lock -> backup_op_lock -> seal_op_lock -> post_op_lock -> market_op_lock -> service -> profile_caches`.
/// `active_profile_lock`, `sync_control`, and `one_shot_pin_grant` are leaf mutexes never held while acquiring `service` or across `.await`.
///
/// Never hold any `std::sync::MutexGuard` across an `.await` point.
pub struct AppState {
    pub service: Mutex<AppService>,
    pub profile_caches: Mutex<Option<ActiveProfileCaches>>,
    pub session_generation: std::sync::atomic::AtomicU64,
    pub(in crate::state) session_gen_tx: tokio::sync::watch::Sender<u64>,
    pub recovery_op_lock: tokio::sync::Mutex<()>,
    pub backup_op_lock: tokio::sync::Mutex<()>,
    pub seal_op_lock: tokio::sync::Mutex<()>,
    pub post_op_lock: tokio::sync::Mutex<()>,
    pub market_op_lock: tokio::sync::Mutex<()>,
    pub startup_launch_items: Mutex<Vec<String>>,
    pub sync_control: Mutex<SyncCoordinatorControl>,
    pub sync_coordinator_wake: std::sync::Arc<tokio::sync::Notify>,
    pub intent_reconciliation_wake: std::sync::Arc<tokio::sync::Notify>,
    pub intent_reconciliation_in_flight: std::sync::Arc<Mutex<std::collections::HashSet<String>>>,
    pub sync_connect_state: Mutex<ActiveSyncConnectState>,
    pub last_pending_auth_recheck: Mutex<Option<std::time::Instant>>,
    pub local_peer_host: Mutex<Option<crate::services::local_peer::ActiveLocalPeerHostHandle>>,
    pub(in crate::state) session_lock_dir: Option<std::path::PathBuf>,
    pub(in crate::state) active_profile_lock: Mutex<Option<ProfileSessionLock>>,
    pub(in crate::state) one_shot_pin_grant: Mutex<Option<OneShotPinGrant>>,
}

#[derive(Default)]
pub struct ActiveSyncConnectState {
    pub job_id: u64,
    pub cancel_flag: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    pub status: crate::models::FrontendSyncConnectStatus,
}

impl AppState {
    pub fn new(service: AppService) -> Self {
        let (initial_gen, initial_caches) =
            match service.with_wallet(|w| w.get_user_id().to_string()) {
                Ok(owner_did) if service.is_wallet_unlocked() => {
                    (1u64, Some(ActiveProfileCaches::new(1, owner_did)))
                }
                _ => (0u64, None),
            };
        let (session_gen_tx, _) = tokio::sync::watch::channel(initial_gen);
        Self {
            service: Mutex::new(service),
            profile_caches: Mutex::new(initial_caches),
            session_generation: std::sync::atomic::AtomicU64::new(initial_gen),
            session_gen_tx,
            recovery_op_lock: tokio::sync::Mutex::new(()),
            backup_op_lock: tokio::sync::Mutex::new(()),
            seal_op_lock: tokio::sync::Mutex::new(()),
            post_op_lock: tokio::sync::Mutex::new(()),
            market_op_lock: tokio::sync::Mutex::new(()),
            startup_launch_items: Mutex::new(Vec::new()),
            sync_control: Mutex::new(SyncCoordinatorControl::default()),
            sync_coordinator_wake: std::sync::Arc::new(tokio::sync::Notify::new()),
            intent_reconciliation_wake: std::sync::Arc::new(tokio::sync::Notify::new()),
            intent_reconciliation_in_flight: std::sync::Arc::new(Mutex::new(
                std::collections::HashSet::new(),
            )),
            sync_connect_state: Mutex::new(ActiveSyncConnectState::default()),
            last_pending_auth_recheck: Mutex::new(None),
            local_peer_host: Mutex::new(None),
            session_lock_dir: None,
            active_profile_lock: Mutex::new(None),
            one_shot_pin_grant: Mutex::new(None),
        }
    }

    /// Cancels any previous in-flight starter/list/public connect job and starts a new tracked job.
    pub fn begin_sync_connect_job(
        &self,
        initial: crate::models::FrontendSyncConnectStatus,
    ) -> (u64, std::sync::Arc<std::sync::atomic::AtomicBool>) {
        let token = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut guard = self
            .sync_connect_state
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(prev) = guard.cancel_flag.replace(std::sync::Arc::clone(&token)) {
            prev.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        guard.job_id = guard.job_id.saturating_add(1);
        let job_id = guard.job_id;
        let mut status = initial;
        status.job_id = job_id;
        guard.status = status;
        (job_id, token)
    }

    /// Updates status only if `job_id` is still the latest active job.
    pub fn update_sync_connect_status(
        &self,
        job_id: u64,
        status: crate::models::FrontendSyncConnectStatus,
    ) -> bool {
        let mut guard = self
            .sync_connect_state
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if guard.job_id != job_id {
            return false;
        }
        let mut next = status;
        next.job_id = job_id;
        guard.status = next;
        true
    }

    /// Marks `job_id` terminal and clears its cancel flag if it is still the latest job.
    pub fn finish_sync_connect_job(
        &self,
        job_id: u64,
        token: &std::sync::Arc<std::sync::atomic::AtomicBool>,
        final_status: crate::models::FrontendSyncConnectStatus,
    ) -> bool {
        let mut guard = self
            .sync_connect_state
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if guard.job_id != job_id {
            return false;
        }
        if guard
            .cancel_flag
            .as_ref()
            .is_some_and(|active| std::sync::Arc::ptr_eq(active, token))
        {
            guard.cancel_flag = None;
        }
        let mut next = final_status;
        next.job_id = job_id;
        guard.status = next;
        true
    }

    /// Signals cancellation for the currently active sync connect job, if any,
    /// and returns the resulting cancelled status snapshot.
    pub fn cancel_active_sync_connect(&self) -> Option<crate::models::FrontendSyncConnectStatus> {
        let mut guard = self
            .sync_connect_state
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(active) = guard.cancel_flag.take() {
            active.store(true, std::sync::atomic::Ordering::SeqCst);
            guard.job_id = guard.job_id.wrapping_add(1);
            guard.status.phase = "cancelled".to_string();
            guard.status.error_code = Some("error.sync.cancelled".to_string());
            guard.status.error_message = Some("Sync connection cancelled".to_string());
            return Some(guard.status.clone());
        }
        None
    }

    /// Aborts any active sync connect job and resets status to idle on logout.
    pub fn reset_sync_connect_on_logout(&self) {
        let mut guard = self
            .sync_connect_state
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(active) = guard.cancel_flag.take() {
            active.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        guard.job_id = guard.job_id.saturating_add(1);
        guard.status = crate::models::FrontendSyncConnectStatus::default();
        drop(guard);
        *self
            .last_pending_auth_recheck
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
    }

    /// Returns a snapshot of the current/last sync connect job status.
    pub fn get_sync_connect_status(&self) -> crate::models::FrontendSyncConnectStatus {
        self.sync_connect_state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .status
            .clone()
    }

    /// Enforces a minimum cooldown between automatic foreground `pending_auth` re-checks.
    pub fn try_acquire_pending_auth_recheck_slot(&self, cooldown: std::time::Duration) -> bool {
        let now = std::time::Instant::now();
        let mut guard = self
            .last_pending_auth_recheck
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if guard.is_some_and(|prev| now.saturating_duration_since(prev) < cooldown) {
            return false;
        }
        *guard = Some(now);
        true
    }

    /// Stops and clears any active local LAN peer host session immediately.
    pub fn stop_local_peer_host(&self) {
        let mut guard = self
            .local_peer_host
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(handle) = guard.take() {
            handle.stop();
        }
    }
}
