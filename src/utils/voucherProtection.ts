// src/utils/voucherProtection.ts
import type { LockProtectionOverviewDto, LockServerItemDto, VoucherSummary } from '../types';

/**
 * Central switch for Phase-2 notary cell issuance in voucher creation UI.
 * When false, the creation picker displays a disabled "coming soon" preview row.
 */
export const NOTARY_CELL_ISSUANCE_ENABLED = false;

export type VoucherProtectionKind =
    | 'online_postbox'
    | 'notary_cell'
    | 'offline_only'
    | 'protection_expired';

export interface ResolveVoucherProtectionInput {
    isTestVoucher?: boolean;
    hasLayer2Anchor?: boolean;
    l2BackendKind?: 'none' | 'sync_lock' | 'hmnn' | string;
    pastL2Retention?: boolean;
}

/**
 * Resolves the user-facing protection kind for a voucher.
 * Returns `null` when protection status is unknown.
 */
export function resolveVoucherProtectionKind(
    input: ResolveVoucherProtectionInput,
): VoucherProtectionKind | null {
    const kind = input.l2BackendKind;
    if (kind === 'hmnn') {
        return input.pastL2Retention ? 'protection_expired' : 'notary_cell';
    }
    if (kind === 'sync_lock') {
        return input.pastL2Retention ? 'protection_expired' : 'online_postbox';
    }
    if (kind === 'none') {
        return 'offline_only';
    }

    if (input.hasLayer2Anchor === true) {
        return input.pastL2Retention ? 'protection_expired' : 'online_postbox';
    }
    if (input.hasLayer2Anchor === false) {
        return 'offline_only';
    }
    return null;
}

export type CreationProtectionPreview =
    | { kind: 'online_postbox'; mode: 'live' | 'cached'; host: string | null }
    | { kind: 'offline_only'; reason: 'no_service' | 'manual_choice' };

function extractHost(writeUrl: string): string {
    try {
        return new URL(writeUrl).host || writeUrl;
    } catch {
        return writeUrl;
    }
}

/**
 * Checks whether a lock server can be selected for voucher creation (live `ok` or previously
 * fully verified `cached_offline`).
 */
export function isSelectableLockServer(server: LockServerItemDto): boolean {
    return (
        server.trusted &&
        (server.status === 'ok' || server.status === 'cached_offline') &&
        Boolean(server.lockPub?.trim())
    );
}

/**
 * Shared protection preview used by both the voucher creation form and its confirmation modal.
 */
export function resolveCreationProtectionPreview(input: {
    allowOfflineOnly: boolean;
    lockOverview?: LockProtectionOverviewDto | null;
    selectedLockPub?: string | null;
}): CreationProtectionPreview {
    const lockOverview = input.lockOverview ?? null;
    const hasLiveOnline = (lockOverview?.readyTrustedCount ?? 0) > 0;
    const hasOfflineCached = Boolean(lockOverview?.hasOfflineCachedAnchor);
    const selectableTrustedServers: LockServerItemDto[] = (lockOverview?.servers ?? []).filter(
        isSelectableLockServer,
    );

    if (!hasLiveOnline && !hasOfflineCached && selectableTrustedServers.length === 0) {
        return { kind: 'offline_only', reason: 'no_service' };
    }

    if (input.allowOfflineOnly) {
        return { kind: 'offline_only', reason: 'manual_choice' };
    }

    const activeTargetPub =
        input.selectedLockPub?.trim() ||
        lockOverview?.expectedLockPub?.trim() ||
        selectableTrustedServers[0]?.lockPub?.trim() ||
        null;
    const selectedServer = activeTargetPub
        ? (selectableTrustedServers.find(
              (s) => s.lockPub.toLowerCase() === activeTargetPub.toLowerCase(),
          ) ?? null)
        : null;

    if (selectedServer) {
        return {
            kind: 'online_postbox',
            mode: selectedServer.status === 'cached_offline' ? 'cached' : 'live',
            host: extractHost(selectedServer.writeUrl),
        };
    }
    if (hasLiveOnline) {
        return { kind: 'online_postbox', mode: 'live', host: null };
    }
    return { kind: 'online_postbox', mode: 'cached', host: null };
}

export type SelectedOfflineStatus = 'none' | 'all_offline' | 'mixed_with_offline';

/**
 * Classifies whether the currently selected vouchers include offline-only vouchers.
 */
export function classifySelectedOfflineStatus(
    selectedMap: Map<string, string>,
    availableVouchers: VoucherSummary[],
): SelectedOfflineStatus {
    if (selectedMap.size === 0) {
        return 'none';
    }

    const selected = availableVouchers.filter((v) => selectedMap.has(v.localInstanceId));
    if (selected.length === 0) {
        return 'none';
    }

    let offlineCount = 0;
    for (const v of selected) {
        const kind = resolveVoucherProtectionKind({
            isTestVoucher: v.isTestVoucher,
            hasLayer2Anchor: v.hasLayer2Anchor,
            l2BackendKind: v.l2BackendKind,
        });
        if (kind === 'offline_only') {
            offlineCount += 1;
        }
    }

    if (offlineCount === 0) {
        return 'none';
    }
    return offlineCount === selected.length ? 'all_offline' : 'mixed_with_offline';
}
