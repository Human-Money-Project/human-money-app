import {
    AppConfigDto,
    AppState,
    Contact,
    FrontendAutoBackupStatusDto,
    PublicProfile,
    RecoveryProtectionStatusDto,
    VoucherSummary,
} from '../types';
import { normalizeGeoList } from './geoUtils';
import { profileService } from '../services/profileService';
import { settingsService } from '../services/settingsService';
import { recoveryService } from '../services/recoveryService';
import { backupService } from '../services/backupService';
import { contactService } from '../services/contactService';
import { voucherService } from '../services/voucherService';
import { marketService } from '../services/marketService';
import { authService } from '../services/authService';
import { notifySetupChecklistUpdated } from './syncEvents';

export type SetupChecklistStepId =
    | 'backup'
    | 'recovery'
    | 'profileCard'
    | 'contact'
    | 'sync'
    | 'quickPin';

export type SetupChecklistPhase = 'start' | 'security';

export type SetupChecklistTier = 'core' | 'extra';

export type SetupChecklistAction =
    | { kind: 'navigate'; target: AppState }
    | { kind: 'open_profile_editor' }
    | { kind: 'open_quick_contact' }
    | { kind: 'connect_starter_sync' };

export const OFFLINE_START_CHOSEN_PREFIX = 'humoco_start_offline_chosen_';

export function getOfflineStartStorageKey(scope?: string | null): string {
    return scope ? `${OFFLINE_START_CHOSEN_PREFIX}${scope}` : 'humoco_start_offline_chosen';
}

export function isOfflineStartChosen(scope?: string | null): boolean {
    try {
        return localStorage.getItem(getOfflineStartStorageKey(scope)) === 'true';
    } catch {
        return false;
    }
}

export function setOfflineStartChosen(scope: string | null | undefined, chosen: boolean): void {
    try {
        const key = getOfflineStartStorageKey(scope);
        if (chosen) {
            localStorage.setItem(key, 'true');
        } else {
            localStorage.removeItem(key);
        }
        notifySetupChecklistUpdated();
    } catch {
        // ignore best-effort storage
    }
}

export interface SetupChecklistInput {
    profile?: PublicProfile | null;
    hasBackup: boolean;
    hasIdentityRecovery: boolean;
    hasQuickPin: boolean;
    contactsCount: number;
    hasRatedContact: boolean;
    hasVoucher: boolean;
    syncConnectedCount: number;
    offlineModeChosen?: boolean;
    isStarterSyncOnly?: boolean;
    starterBackupTtlDays?: number | null;
}

export interface SetupChecklistStep {
    id: SetupChecklistStepId;
    phase: SetupChecklistPhase;
    tier: SetupChecklistTier;
    titleKey: string;
    descKey: string;
    hintKey?: string;
    hintParams?: Record<string, string | number>;
    done: boolean;
    action: SetupChecklistAction;
}

export interface SetupChecklistEvaluation {
    steps: SetupChecklistStep[];
    startSteps: SetupChecklistStep[];
    securitySteps: SetupChecklistStep[];
    coreSteps: SetupChecklistStep[];
    extraSteps: SetupChecklistStep[];
    completedCount: number;
    totalCount: number;
    startCompletedCount: number;
    startTotalCount: number;
    coreCompletedCount: number;
    coreTotalCount: number;
    startDone: boolean;
    securityCoreDone: boolean;
    coreDone: boolean;
    allDone: boolean;
    nextStartStep: SetupChecklistStep | null;
    nextSecurityStep: SetupChecklistStep | null;
    dashboardPreviewSteps: SetupChecklistStep[];
}

/**
 * Level 0 ("Echter Mensch (noch offen)") stays strictly local and does not build
 * the trust network, so only contacts rated >= 1 ("Grundvertrauen" or higher)
 * count toward completing the trust-network start step.
 */
export function hasRatedContacts(contacts: ReadonlyArray<Pick<Contact, 'trustLevel'>>): boolean {
    return contacts.some(
        (c) => c.trustLevel !== null && c.trustLevel !== undefined && c.trustLevel >= 1,
    );
}

/**
 * Shared single source of truth for backup completion across Dashboard and SetupChecklistModal.
 */
export function deriveHasBackup(
    config?: AppConfigDto | null,
    protectionStatus?: RecoveryProtectionStatusDto | null,
    backupStatus?: FrontendAutoBackupStatusDto | null,
): boolean {
    if (backupStatus) {
        if (backupStatus.backupMode === 'none' || backupStatus.status === 'notConfigured') {
            return false;
        }
        if (
            backupStatus.backupMode === 'manualOnly' &&
            (backupStatus.status === 'outdated' || backupStatus.hasUnsavedChanges)
        ) {
            return false;
        }
        return true;
    }
    return Boolean(
        config?.lifecycle.lastBackupAt ||
            config?.securityPolicy.backupSyncFolder ||
            protectionStatus?.hasVoucherBackup,
    );
}

/**
 * Shared single source of truth for voucher setup completion across Dashboard and SetupChecklistModal.
 */
export function deriveHasVoucher(
    summaries: ReadonlyArray<Pick<VoucherSummary, 'status'>>,
    balances: ReadonlyArray<unknown>,
): boolean {
    const activeOrIncompleteCount = summaries.filter(
        (v) => v.status === 'active' || v.status === 'incomplete',
    ).length;
    return activeOrIncompleteCount > 0 || balances.length > 0;
}

/**
 * Evaluates the unified 6-step, 2-phase guided onboarding checklist
 * (Phase 1: Start — 3 steps; Phase 2: Security & Backup — 3 steps)
 * from real profile, sync, contact, voucher, and backup state.
 */
export function evaluateSetupChecklist(input: SetupChecklistInput): SetupChecklistEvaluation {
    const profile = input.profile;
    const hasProfileCardInfo = Boolean(
        profile?.firstName?.trim() ||
            profile?.lastName?.trim() ||
            profile?.organization?.trim(),
    );
    const hasLocation = normalizeGeoList(profile?.geo).length > 0;
    const hasSyncConnected = input.syncConnectedCount > 0;
    const syncDone = hasSyncConnected || Boolean(input.offlineModeChosen);
    const profileAndLocationDone = hasProfileCardInfo && hasLocation;
    const hasContactAndRating = input.contactsCount > 0 && input.hasRatedContact;

    const offlineChosenHint =
        !hasSyncConnected && input.offlineModeChosen
            ? 'dashboard.setupChecklist.offlineChosenHint'
            : undefined;
    const profileNeedsLocationHint =
        hasProfileCardInfo && !hasLocation
            ? 'dashboard.setupChecklist.profileNeedsLocationHint'
            : undefined;
    const contactNeedsRatingHint =
        input.contactsCount > 0 && !input.hasRatedContact
            ? 'dashboard.setupChecklist.contactNeedsRatingHint'
            : undefined;
    const starterSyncBackupHint = input.isStarterSyncOnly
        ? 'dashboard.setupChecklist.starterSyncBackupHint'
        : undefined;

    const startSteps: SetupChecklistStep[] = [
        {
            id: 'sync',
            phase: 'start',
            tier: 'core',
            titleKey: 'dashboard.setupChecklist.stepSyncTitle',
            descKey: 'dashboard.setupChecklist.stepSyncDesc',
            hintKey: offlineChosenHint,
            done: syncDone,
            action: hasSyncConnected
                ? { kind: 'navigate', target: { view: 'settings', initialSection: 'sync' } }
                : { kind: 'connect_starter_sync' },
        },
        {
            id: 'profileCard',
            phase: 'start',
            tier: 'core',
            titleKey: 'dashboard.setupChecklist.stepProfileCardTitle',
            descKey: 'dashboard.setupChecklist.stepProfileCardDesc',
            hintKey: profileNeedsLocationHint,
            done: profileAndLocationDone,
            action: { kind: 'open_profile_editor' },
        },
        {
            id: 'contact',
            phase: 'start',
            tier: 'core',
            titleKey: 'dashboard.setupChecklist.stepContactTitle',
            descKey: 'dashboard.setupChecklist.stepContactDesc',
            hintKey: contactNeedsRatingHint,
            done: hasContactAndRating,
            action:
                input.contactsCount === 0
                    ? { kind: 'open_quick_contact' }
                    : { kind: 'navigate', target: { view: 'address_book' } },
        },
    ];

    const securitySteps: SetupChecklistStep[] = [
        {
            id: 'recovery',
            phase: 'security',
            tier: 'core',
            titleKey: 'dashboard.setupChecklist.stepRecoveryTitle',
            descKey: 'dashboard.setupChecklist.stepRecoveryDesc',
            done: Boolean(input.hasIdentityRecovery),
            action: { kind: 'navigate', target: { view: 'settings', initialSection: 'security' } },
        },
        {
            id: 'backup',
            phase: 'security',
            tier: 'core',
            titleKey: 'dashboard.setupChecklist.stepBackupTitle',
            descKey: 'dashboard.setupChecklist.stepBackupDesc',
            hintKey: starterSyncBackupHint,
            hintParams: starterSyncBackupHint
                ? { days: input.starterBackupTtlDays ?? 90 }
                : undefined,
            done: Boolean(input.hasBackup),
            action: { kind: 'navigate', target: { view: 'settings', initialSection: 'backup' } },
        },
        {
            id: 'quickPin',
            phase: 'security',
            tier: 'extra',
            titleKey: 'dashboard.setupChecklist.stepQuickPinTitle',
            descKey: 'dashboard.setupChecklist.stepQuickPinDesc',
            done: Boolean(input.hasQuickPin),
            action: { kind: 'navigate', target: { view: 'settings', initialSection: 'access' } },
        },
    ];

    const steps: SetupChecklistStep[] = [...startSteps, ...securitySteps];
    const coreSteps = steps.filter((s) => s.tier === 'core');
    const extraSteps = steps.filter((s) => s.tier === 'extra');
    const startCompletedCount = startSteps.filter((s) => s.done).length;
    const coreCompletedCount = coreSteps.filter((s) => s.done).length;
    const completedCount = steps.filter((s) => s.done).length;
    const startTotalCount = startSteps.length;
    const coreTotalCount = coreSteps.length;
    const totalCount = steps.length;
    const startDone = startCompletedCount === startTotalCount;
    const securityCoreDone = securitySteps
        .filter((s) => s.tier === 'core')
        .every((s) => s.done);
    const coreDone = coreCompletedCount === coreTotalCount;
    const allDone = completedCount === totalCount;
    const nextStartStep = startSteps.find((s) => !s.done) ?? null;
    const nextSecurityStep = securitySteps.find((s) => !s.done) ?? null;

    const dashboardPreviewSteps = [
        ...coreSteps.filter((s) => !s.done),
        ...extraSteps.filter((s) => !s.done),
    ].slice(0, 3);

    return {
        steps,
        startSteps,
        securitySteps,
        coreSteps,
        extraSteps,
        completedCount,
        totalCount,
        startCompletedCount,
        startTotalCount,
        coreCompletedCount,
        coreTotalCount,
        startDone,
        securityCoreDone,
        coreDone,
        allDone,
        nextStartStep,
        nextSecurityStep,
        dashboardPreviewSteps,
    };
}

/**
 * Lazy loader used when opening the full SetupChecklistModal.
 * Uses profileService.getProfile() (Unlocked-only, zero secret lock / no QR generation)
 * and degrades gracefully per individual service call.
 */
export async function loadSetupChecklistInput(
    folderName?: string | null,
): Promise<SetupChecklistInput> {
    const [
        profile,
        config,
        protectionStatus,
        backupStatus,
        contacts,
        summaries,
        balances,
        syncOverview,
        pinStatus,
    ] = await Promise.all([
        typeof profileService?.getProfile === 'function'
            ? Promise.resolve(profileService.getProfile()).catch(() => null)
            : Promise.resolve(null),
        typeof settingsService?.getConfig === 'function'
            ? Promise.resolve(settingsService.getConfig()).catch(() => null)
            : Promise.resolve(null),
        typeof recoveryService?.getRecoveryProtectionStatus === 'function'
            ? Promise.resolve(recoveryService.getRecoveryProtectionStatus()).catch(() => null)
            : Promise.resolve(null),
        typeof backupService?.getBackupStatus === 'function'
            ? Promise.resolve(backupService.getBackupStatus()).catch(() => null)
            : Promise.resolve(null),
        typeof contactService?.getContacts === 'function'
            ? Promise.resolve(contactService.getContacts()).catch(() => [])
            : Promise.resolve([]),
        typeof voucherService?.getSummaries === 'function'
            ? Promise.resolve(voucherService.getSummaries()).catch(() => [])
            : Promise.resolve([]),
        typeof voucherService?.getTotalBalanceByCurrency === 'function'
            ? Promise.resolve(voucherService.getTotalBalanceByCurrency()).catch(() => [])
            : Promise.resolve([]),
        typeof marketService?.getSyncOverviewStatus === 'function'
            ? Promise.resolve(marketService.getSyncOverviewStatus()).catch(() => null)
            : Promise.resolve(null),
        folderName && typeof authService?.getProfilePinStatus === 'function'
            ? Promise.resolve(authService.getProfilePinStatus(folderName)).catch(() => null)
            : Promise.resolve(null),
    ]);

    const safeContacts = Array.isArray(contacts) ? contacts : [];
    const safeSummaries = Array.isArray(summaries) ? summaries : [];
    const safeBalances = Array.isArray(balances) ? balances : [];

    const hasBackup = deriveHasBackup(config, protectionStatus, backupStatus);
    const hasVoucher = deriveHasVoucher(safeSummaries, safeBalances);

    return {
        profile: profile ?? null,
        hasBackup,
        hasIdentityRecovery: Boolean(protectionStatus?.hasIdentityRecovery),
        hasQuickPin: Boolean(pinStatus?.enabled),
        contactsCount: safeContacts.length,
        hasRatedContact: hasRatedContacts(safeContacts),
        hasVoucher,
        syncConnectedCount: syncOverview?.connectedCount || 0,
        offlineModeChosen: isOfflineStartChosen(folderName),
        isStarterSyncOnly: Boolean(syncOverview?.isStarterOnly),
        starterBackupTtlDays: syncOverview?.starterBackupTtlDays ?? null,
    };
}
