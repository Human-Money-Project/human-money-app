// src/utils/syncEvents.ts

import {
    FrontendAppNoticesResponse,
    FrontendMarketSyncResult,
    FrontendMyMarketProfile,
    FrontendPostSyncResult,
    FrontendSyncConnectStatus,
    FrontendSyncOverviewStatus,
} from '../types';
import type { AppState } from '../types/api';
import { APP_EVENTS, emitAppEvent } from './appEvents';

export const SYNC_STATUS_UPDATED_EVENT = 'humoco:sync-status-updated';
export const SYNC_CONNECT_STATUS_EVENT = 'humoco:sync-connect-status';
export const MY_PROFILE_UPDATED_EVENT = 'humoco:my-profile-updated';
export const OPEN_PROFILE_EDITOR_EVENT = 'humoco:open-profile-editor';
export const OPEN_SETUP_CHECKLIST_EVENT = 'humoco:open-setup-checklist';
export const SETUP_CHECKLIST_UPDATED_EVENT = 'humoco:setup-checklist-updated';
export const OPEN_QUICK_CONTACT_EVENT = 'humoco:open-quick-contact';
export const APP_NOTICES_UPDATED_EVENT = 'humoco:app-notices-updated';
export const TRANSIENT_SYNC_TOAST_EVENT = 'humoco:transient-sync-toast';

export interface TransientSyncToastDetail {
    message: string;
    subtitle?: string;
    variant?: 'info' | 'success' | 'error';
    target?: AppState;
}

export function isSyncConnectActive(status: FrontendSyncConnectStatus | null | undefined): boolean {
    if (!status) return false;
    return (
        status.phase === 'probing' ||
        status.phase === 'solving_pow' ||
        status.phase === 'registering' ||
        status.phase === 'high_load_fallback'
    );
}

export function notifySyncConnectStatus(detail: FrontendSyncConnectStatus): void {
    if (typeof window !== 'undefined') {
        window.dispatchEvent(new CustomEvent(SYNC_CONNECT_STATUS_EVENT, { detail }));
    }
}

export function notifySyncStatusUpdated(detail?: FrontendSyncOverviewStatus): void {
    if (typeof window !== 'undefined') {
        window.dispatchEvent(new CustomEvent(SYNC_STATUS_UPDATED_EVENT, { detail }));
    }
}

export function notifySetupChecklistUpdated(): void {
    if (typeof window !== 'undefined') {
        window.dispatchEvent(new CustomEvent(SETUP_CHECKLIST_UPDATED_EVENT));
    }
}

export function notifyMyProfileUpdated(detail?: FrontendMyMarketProfile): void {
    if (typeof window !== 'undefined') {
        window.dispatchEvent(new CustomEvent(MY_PROFILE_UPDATED_EVENT, { detail }));
    }
}

export function openOwnProfileEditor(options?: { expandSharing?: boolean }): void {
    if (typeof window !== 'undefined') {
        window.dispatchEvent(new CustomEvent(OPEN_PROFILE_EDITOR_EVENT, { detail: options }));
    }
}

export function openSetupChecklist(): void {
    if (typeof window !== 'undefined') {
        window.dispatchEvent(new CustomEvent(OPEN_SETUP_CHECKLIST_EVENT));
    }
}

export function openQuickContactModal(mode: 'share' | 'receive' = 'share'): void {
    if (typeof window !== 'undefined') {
        window.dispatchEvent(new CustomEvent(OPEN_QUICK_CONTACT_EVENT, { detail: { mode } }));
    }
}

export function notifyAppNoticesUpdated(detail?: FrontendAppNoticesResponse): void {
    if (typeof window !== 'undefined') {
        window.dispatchEvent(new CustomEvent(APP_NOTICES_UPDATED_EVENT, { detail }));
    }
}

export function showTransientSyncToast(detail: TransientSyncToastDetail): void {
    if (typeof window !== 'undefined') {
        window.dispatchEvent(new CustomEvent(TRANSIENT_SYNC_TOAST_EVENT, { detail }));
    }
}

export interface SyncResultsSummary {
    importedCards: number;
    newAds: number;
    importedPayments: number;
    importedReceipts: number;
    importedSignatures: number;
    newSignRequests: number;
    newWotHandshakes: number;
    newPaymentRequests: number;
    mktImportedWotLists: number;
    postImportedWotLists: number;
    totalImportedWotLists: number;
    appliedTombstones: number;
    newMessageThreads: number;
    newThreadMessages: number;
    newNonContactPayments: number;
    newTolerancePayments: number;
    newUnsupportedMessages: number;
    messageOrRequestCount: number;
    dashboardCount: number;
    incomingPostCount: number;
    hasUpdates: boolean;
    hasMarketActivity: boolean;
    skippedWifiOnly: boolean;
    errors: string[];
    hasQuotaExceeded: boolean;
}

export function summarizeSyncResults(
    mkt: FrontendMarketSyncResult | null | undefined,
    post: FrontendPostSyncResult | null | undefined,
): SyncResultsSummary {
    const importedCards = mkt?.importedCards ?? 0;
    const newAds = mkt?.newAds ?? 0;
    const mktImportedWotLists = mkt?.importedWotLists ?? 0;
    const appliedTombstones = mkt?.appliedTombstones ?? 0;

    const importedPayments = post?.importedPayments ?? 0;
    const importedReceipts = post?.importedReceipts ?? 0;
    const importedSignatures = post?.importedSignatures ?? 0;
    const newSignRequests = post?.newSignRequests ?? 0;
    const newWotHandshakes = post?.newWotHandshakes ?? 0;
    const newPaymentRequests = post?.newPaymentRequests ?? 0;
    const postImportedWotLists = post?.importedWotLists ?? 0;
    const newMessageThreads = post?.newMessageThreads ?? 0;
    const newThreadMessages = post?.newThreadMessages ?? 0;
    const newNonContactPayments = post?.newNonContactPayments ?? 0;
    const newTolerancePayments = post?.newTolerancePayments ?? 0;
    const newUnsupportedMessages = post?.newUnsupportedMessages ?? 0;

    const totalImportedWotLists = mktImportedWotLists + postImportedWotLists;
    const messageOrRequestCount =
        newPaymentRequests + newMessageThreads + newThreadMessages;
    const dashboardCount =
        newSignRequests +
        newTolerancePayments +
        newNonContactPayments +
        newWotHandshakes;
    const incomingPostCount =
        importedPayments +
        importedReceipts +
        importedSignatures +
        postImportedWotLists +
        messageOrRequestCount +
        dashboardCount +
        newUnsupportedMessages;
    const hasUpdates =
        newAds > 0 ||
        mktImportedWotLists > 0 ||
        incomingPostCount > 0;
    const hasMarketActivity =
        importedCards > 0 ||
        newAds > 0 ||
        mktImportedWotLists > 0 ||
        appliedTombstones > 0 ||
        (mkt?.polledSyncs ?? 0) > 0 ||
        (mkt?.uploadedTo ?? 0) > 0;
    const skippedWifiOnly = Boolean(
        post?.skippedWifiOnly || mkt?.status === 'skippedWifiOnly',
    );
    const errors = [...(mkt?.errors ?? []), ...(post?.errors ?? [])];
    const hasQuotaExceeded = errors.some((e) =>
        /\b507\b|quota exceeded|insufficient storage/i.test(e),
    );

    return {
        importedCards,
        newAds,
        importedPayments,
        importedReceipts,
        importedSignatures,
        newSignRequests,
        newWotHandshakes,
        newPaymentRequests,
        mktImportedWotLists,
        postImportedWotLists,
        totalImportedWotLists,
        appliedTombstones,
        newMessageThreads,
        newThreadMessages,
        newNonContactPayments,
        newTolerancePayments,
        newUnsupportedMessages,
        messageOrRequestCount,
        dashboardCount,
        incomingPostCount,
        hasUpdates,
        hasMarketActivity,
        skippedWifiOnly,
        errors,
        hasQuotaExceeded,
    };
}

export function dispatchPostSyncEvents(res: FrontendPostSyncResult | null | undefined): {
    hasBackupChanges: boolean;
    hasCriticalBackupChanges: boolean;
} {
    if (!res) {
        return { hasBackupChanges: false, hasCriticalBackupChanges: false };
    }
    const hasCriticalBackupChanges =
        res.importedPayments > 0 ||
        res.importedReceipts > 0 ||
        res.importedSignatures > 0 ||
        (res.newTolerancePayments ?? 0) > 0;
    const hasContactSyncUpdates = (res.updatedContactSyncs ?? 0) > 0;
    const hasBackupChanges =
        hasCriticalBackupChanges ||
        res.uploadedTo > 0 ||
        res.newSignRequests > 0 ||
        res.newWotHandshakes > 0 ||
        (res.newPaymentRequests ?? 0) > 0 ||
        (res.importedWotLists ?? 0) > 0 ||
        res.newMessageThreads > 0 ||
        res.newThreadMessages > 0 ||
        hasContactSyncUpdates ||
        (res.newUnsupportedMessages ?? 0) > 0;
    const hasInboxChanges =
        hasCriticalBackupChanges ||
        res.uploadedTo > 0 ||
        res.newSignRequests > 0 ||
        res.newWotHandshakes > 0 ||
        (res.newPaymentRequests ?? 0) > 0 ||
        (res.importedWotLists ?? 0) > 0 ||
        res.newMessageThreads > 0 ||
        res.newThreadMessages > 0 ||
        (res.newUnsupportedMessages ?? 0) > 0 ||
        (res.newNonContactPayments ?? 0) > 0 ||
        res.prunedBoxes > 0;

    if (hasInboxChanges) {
        emitAppEvent(APP_EVENTS.POST_INBOX_UPDATED);
        emitAppEvent(APP_EVENTS.SYNC_COMPLETED, { source: 'post' });
    }
    if (hasContactSyncUpdates) {
        emitAppEvent(APP_EVENTS.CONTACTS_UPDATED);
    }
    if (res.newWotHandshakes > 0 || (res.importedWotLists ?? 0) > 0) {
        emitAppEvent(APP_EVENTS.WOT_UPDATED);
    }
    if (hasInboxChanges || res.polledSyncs > 0) {
        notifyAppNoticesUpdated();
    }
    return { hasBackupChanges, hasCriticalBackupChanges };
}

export function dispatchMarketSyncEvents(res: FrontendMarketSyncResult | null | undefined): void {
    if (!res) {
        notifyAppNoticesUpdated();
        return;
    }
    const hasRevokedOwnSyncs = (res.revokedOwnSyncs?.length ?? 0) > 0;
    if (hasRevokedOwnSyncs) {
        notifySyncStatusUpdated();
    }
    const tombstones = res.appliedTombstones ?? 0;
    if (res.importedCards > 0 || tombstones > 0 || (res.newAds ?? 0) > 0) {
        emitAppEvent(APP_EVENTS.MARKET_CARD_UPDATED);
    }
    if (res.importedCards > 0 || tombstones > 0) {
        emitAppEvent(APP_EVENTS.CONTACTS_UPDATED);
    }
    if (res.importedWotLists > 0) {
        emitAppEvent(APP_EVENTS.WOT_UPDATED);
    }
    if (
        res.uploadedTo > 0 ||
        res.polledSyncs > 0 ||
        res.importedCards > 0 ||
        tombstones > 0 ||
        res.importedWotLists > 0 ||
        hasRevokedOwnSyncs
    ) {
        emitAppEvent(APP_EVENTS.SYNC_COMPLETED, { source: 'market' });
    }
    if (
        res.polledSyncs > 0 ||
        res.importedCards > 0 ||
        (res.newAds ?? 0) > 0 ||
        tombstones > 0 ||
        res.importedWotLists > 0 ||
        hasRevokedOwnSyncs
    ) {
        notifyAppNoticesUpdated();
    }
}
