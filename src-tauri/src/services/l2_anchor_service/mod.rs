//! App-layer Sync-Lock anchor selection, probing, overview, and static reconciliation.
//!
//! Paradigm (Phase 1 / v1.0): cooperative single-server (`N = 1`) protection for groups and
//! regions. A Sync-Lock server never holds funds and cannot forge transactions; equivocation is
//! deterred and exposed via `EquivocationProof` plus Layer-1 SST V5 double-spend extraction.
//! Multi-server availability and high-value BFT consensus belong strictly in HMNN v2 (Phase 2).

mod anchor;
mod overview;
mod sources;
mod static_reconcile;

#[cfg(test)]
mod tests;

pub(crate) use anchor::{
    assemble_bound_single_anchor_manifest, assemble_single_anchor_for_voucher,
    fetch_and_register_bound_ticket_for_voucher, fetch_ticket_for_server, prewarm_l2_checkout_impl,
    BoundSingleAnchorSetup,
};
pub(crate) use overview::{
    get_lock_protection_overview_impl, refresh_lock_servers_for_coordinator,
    refresh_lock_servers_impl, set_lock_server_trust_impl,
};
pub(crate) use sources::{
    get_seal_sync_status_impl, has_complete_unbound_series_tickets, matches_sync_endpoint,
    resolve_ticket_auth_for_server as sources_resolve_ticket_auth_for_server,
};
pub(crate) use static_reconcile::{
    check_voucher_l2_status_impl, clear_fork_lock_for_service,
    count_pending_anchored_reconciliation_vouchers, has_fork_or_stale_alert_and_offline_vouchers,
    has_pending_anchored_reconciliation_vouchers, is_reconcilable_voucher_status,
    probe_incoming_bundle_outgoing_slots, reconcile_restored_wallet_if_pending,
    reconcile_vouchers_via_static_locks,
};
