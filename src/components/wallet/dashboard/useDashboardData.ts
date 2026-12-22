// src/components/wallet/dashboard/useDashboardData.ts
import { useState, useEffect, useRef, useCallback } from 'react';
import { useTranslation } from 'react-i18next';
import { voucherService } from '../../../services/voucherService';
import { transferService } from '../../../services/transferService';
import { profileService } from '../../../services/profileService';
import { authService } from '../../../services/authService';
import { contactService } from '../../../services/contactService';
import { settingsService } from '../../../services/settingsService';
import { marketService } from '../../../services/marketService';
import { recoveryService } from '../../../services/recoveryService';
import { backupService } from '../../../services/backupService';
import { postService } from '../../../services/postService';
import { APP_EVENTS } from '../../../utils/appEvents';
import {
    MY_PROFILE_UPDATED_EVENT,
    SYNC_STATUS_UPDATED_EVENT,
    notifySyncStatusUpdated,
} from '../../../utils/syncEvents';
import { deriveHasVoucher, hasRatedContacts } from '../../../utils/setupChecklist';
import {
    buildRecentDashboardActivities,
    computeExpiryWarningSnoozedUntilUnix,
    DEFAULT_EXPIRY_WARNING_SNOOZE_DAYS,
    isExpiryWarningSnoozed,
    isVoucherExpiringSoon,
    VOUCHER_EXPIRING_SOON_DAYS,
    type DashboardActivityItem,
} from '../../../utils/walletEvents';
import { useNavigation } from '../../../context/NavigationContext';
import { useSession } from '../../../context/SessionContext';
import { formatDelayedRejectFeedback } from '../../transfer/receive/receiveImportService';
import { protectCommandOptions } from '../../../services/commandPolicy';
import { logger } from '../../../utils/log';
import { isBackendError, stringifyError, translateError } from '../../../utils/errorHelper';
import type {
    AggregatedBalance,
    AppConfigDto,
    PublicProfile,
    VoucherSummary,
    FrontendPendingSignRequest,
    FrontendAutoBackupStatusDto,
    FrontendPendingNonContactPayment,
    FrontendPendingTolerancePayment,
    FrontendPendingWotHandshake,
    FrontendUnsupportedPostItem,
    RecoveryProtectionStatusDto,
} from '../../../types';

export function useDashboardData() {
    const { t } = useTranslation();
    const tRef = useRef(t);
    tRef.current = t;

    const { navigate } = useNavigation();
    const {
        profileName,
        folderName,
        integrityReport,
        hasCachedSession,
        protectAction,
    } = useSession();

    const [userId, setUserId] = useState('');
    const [balances, setBalances] = useState<AggregatedBalance[]>([]);
    const [activeVouchers, setActiveVouchers] = useState<VoucherSummary[]>([]);
    const [recentActivities, setRecentActivities] = useState<DashboardActivityItem[]>([]);
    const [feedbackMsg, setFeedbackMsg] = useState('');
    const [activeVouchersCount, setActiveVouchersCount] = useState(0);
    const [incompleteCount, setIncompleteCount] = useState(0);
    const [firstIncompleteVoucherId, setFirstIncompleteVoucherId] = useState<string | null>(null);
    const [quarantinedCount, setQuarantinedCount] = useState(0);

    const [pendingSignRequests, setPendingSignRequests] = useState<FrontendPendingSignRequest[]>([]);
    const [pendingWotHandshakes, setPendingWotHandshakes] = useState<FrontendPendingWotHandshake[]>([]);
    const [pendingTolerancePayments, setPendingTolerancePayments] = useState<FrontendPendingTolerancePayment[]>([]);
    const [pendingNonContactPayments, setPendingNonContactPayments] = useState<FrontendPendingNonContactPayment[]>([]);
    const [unsupportedMessages, setUnsupportedMessages] = useState<FrontendUnsupportedPostItem[]>([]);
    const [isOpeningSignRequest, setIsOpeningSignRequest] = useState<string | null>(null);
    const [expiringSoonCount, setExpiringSoonCount] = useState(0);
    const [expiringSoonSnoozedUntil, setExpiringSoonSnoozedUntil] = useState<number | null>(null);
    const [isLoading, setIsLoading] = useState(true);
    const [voucherCountsByStandard, setVoucherCountsByStandard] = useState<Record<string, number>>({});
    const [hasProtectionRisk, setHasProtectionRisk] = useState(false);
    const [hasAnyVouchers, setHasAnyVouchers] = useState(false);
    const [backupStatus, setBackupStatus] = useState<FrontendAutoBackupStatusDto | null>(null);
    const [isBackupOutdated, setIsBackupOutdated] = useState(false);
    const [rehearsalSnoozed, setRehearsalSnoozed] = useState(false);
    const [isReconcilingSyncAlert, setIsReconcilingSyncAlert] = useState(false);
    const [appConfig, setAppConfig] = useState<AppConfigDto | null>(null);
    const [protectionStatus, setProtectionStatus] = useState<RecoveryProtectionStatusDto | null>(null);
    const [contactsCount, setContactsCount] = useState(0);
    const [hasRatedContact, setHasRatedContact] = useState(false);
    const [userProfile, setUserProfile] = useState<PublicProfile | null>(null);
    const [hasQuickPin, setHasQuickPin] = useState(false);
    const [hasVoucher, setHasVoucher] = useState(false);
    const [syncConnectedCount, setSyncConnectedCount] = useState(0);
    const [syncOverview, setSyncOverview] = useState<import('../../../types/market').FrontendSyncOverviewStatus | null>(null);
    const [balanceViewMode, setBalanceViewMode] = useState<'spendable' | 'net'>('spendable');
    const mountedRef = useRef(true);
    const fetchSeqRef = useRef(0);
    const syncOverviewSeqRef = useRef(0);

    const fetchData = useCallback(async () => {
        const seq = ++fetchSeqRef.current;
        const syncSeq = ++syncOverviewSeqRef.current;
        try {
            const [
                id,
                balanceList,
                voucherSummaries,
                contacts,
                txHistory,
                eventHistory,
                userSettings,
                syncOverview,
                recoveryProtection,
                fetchedBackupStatus,
                endorsementOverview,
                userProfileDto,
                pinStatus,
            ] = await Promise.all([
                profileService.getUserId(),
                voucherService.getTotalBalanceByCurrency(),
                voucherService.getSummaries().catch(() => []),
                contactService.getContacts().catch(() => []),
                typeof transferService?.getHistory === 'function'
                    ? Promise.resolve(transferService.getHistory()).catch(() => [])
                    : Promise.resolve([]),
                transferService.getEventHistory(0, 25).catch(() => []),
                settingsService.getConfig().catch(() => null),
                marketService.getSyncOverviewStatus().catch(() => null),
                recoveryService.getRecoveryProtectionStatus().catch(() => null),
                typeof backupService?.getBackupStatus === 'function'
                    ? Promise.resolve(backupService.getBackupStatus()).catch(() => null)
                    : Promise.resolve(null),
                typeof voucherService?.getEndorsementOverview === 'function'
                    ? Promise.resolve(voucherService.getEndorsementOverview()).catch(() => null)
                    : Promise.resolve(null),
                typeof profileService?.getProfile === 'function'
                    ? Promise.resolve(profileService.getProfile()).catch(() => null)
                    : Promise.resolve(null),
                folderName && typeof authService?.getProfilePinStatus === 'function'
                    ? Promise.resolve(authService.getProfilePinStatus(folderName)).catch(() => null)
                    : Promise.resolve(null),
            ]);
            if (!mountedRef.current || seq !== fetchSeqRef.current) return;

            const safeContacts = contacts || [];
            const safeTxHistory = Array.isArray(txHistory) ? txHistory : [];
            const safeEventHistory = Array.isArray(eventHistory) ? eventHistory : [];
            setUserId(id);
            setUserProfile(userProfileDto ?? null);
            setHasQuickPin(Boolean(pinStatus?.enabled));
            setBalances(balanceList || []);
            setRecentActivities(buildRecentDashboardActivities(safeTxHistory, safeEventHistory, 5));
            setContactsCount(safeContacts.length);
            setHasRatedContact(hasRatedContacts(safeContacts));
            setProtectionStatus(recoveryProtection);
            if (syncSeq === syncOverviewSeqRef.current) {
                setSyncConnectedCount(syncOverview?.connectedCount || 0);
                setSyncOverview(syncOverview ?? null);
            }

            const allSummaries = voucherSummaries || [];
            const activeVoucherList = allSummaries
                .filter((v: VoucherSummary) => v.status === 'active')
                .sort((a: VoucherSummary, b: VoucherSummary) => {
                    const aTime = a.validUntil
                        ? new Date(a.validUntil).getTime()
                        : Number.MAX_SAFE_INTEGER;
                    const bTime = b.validUntil
                        ? new Date(b.validUntil).getTime()
                        : Number.MAX_SAFE_INTEGER;
                    return aTime - bTime;
                });
            setActiveVouchers(activeVoucherList);

            const countsByStandard: Record<string, number> = {};
            activeVoucherList.forEach((v: VoucherSummary) => {
                if (v.voucherStandardUuid) {
                    const key = `${v.voucherStandardUuid}:${v.displayCurrency}:${v.isTestVoucher ? 'test' : 'real'}`;
                    countsByStandard[key] = (countsByStandard[key] || 0) + 1;
                }
            });
            setVoucherCountsByStandard(countsByStandard);
            setActiveVouchersCount(activeVoucherList.length);
            setHasVoucher(deriveHasVoucher(allSummaries, balanceList || []));
            const incompleteList = allSummaries.filter(
                (v: VoucherSummary) => v.status === 'incomplete',
            );
            setIncompleteCount(incompleteList.length);
            setFirstIncompleteVoucherId(
                incompleteList.length === 1 ? incompleteList[0].localInstanceId : null,
            );
            setQuarantinedCount(
                allSummaries.filter((v: VoucherSummary) => v.status === 'quarantined').length,
            );

            const nowMs = Date.now();
            const configuredExpiryDays =
                userSettings?.uiPreferences.expiryWarningDays ?? VOUCHER_EXPIRING_SOON_DAYS;
            setExpiringSoonCount(
                configuredExpiryDays <= 0
                    ? 0
                    : allSummaries.filter(
                          (v: VoucherSummary) =>
                              v.status === 'active' &&
                              isVoucherExpiringSoon(v.validUntil, nowMs, configuredExpiryDays),
                      ).length,
            );

            setAppConfig(userSettings);
            setExpiringSoonSnoozedUntil(
                userSettings?.uiPreferences.expiryWarningSnoozedUntilUnix ?? null,
            );
            const initialMode =
                (userSettings?.uiPreferences.balanceViewMode as 'spendable' | 'net') ||
                'spendable';
            setBalanceViewMode(initialMode);

            const hasRealActiveVouchers = allSummaries.some(
                (v: VoucherSummary) => v.status === 'active' && !v.isTestVoucher,
            );
            const hasActiveEndorsements = Boolean(
                endorsementOverview?.groups?.some(
                    (g) => (g.givenActiveCount ?? 0) > 0 || (g.receivedActiveCount ?? 0) > 0,
                ),
            );
            const anyVouchers = allSummaries.length > 0 || (balanceList || []).length > 0;
            setHasAnyVouchers(anyVouchers);
            setHasProtectionRisk(
                anyVouchers ||
                    safeTxHistory.length > 0 ||
                    safeEventHistory.length > 0 ||
                    safeContacts.length > 0 ||
                    hasActiveEndorsements,
            );
            setBackupStatus(fetchedBackupStatus ?? null);
            const backupNeedsAttention = fetchedBackupStatus
                ? fetchedBackupStatus.status === 'outdated' ||
                  fetchedBackupStatus.status === 'error' ||
                  fetchedBackupStatus.status === 'warning' ||
                  fetchedBackupStatus.status === 'disconnected' ||
                  fetchedBackupStatus.status === 'folderDisconnected' ||
                  fetchedBackupStatus.status === 'notConfigured' ||
                  ((fetchedBackupStatus.backupMode === 'manualOnly' ||
                      fetchedBackupStatus.backupMode === 'localFolder') &&
                      (fetchedBackupStatus.status === 'pending' ||
                          Boolean(fetchedBackupStatus.hasUnsavedChanges) ||
                          fetchedBackupStatus.backupDirty))
                : !userSettings?.lifecycle.lastBackupAt &&
                  !userSettings?.securityPolicy.backupSyncFolder;
            setIsBackupOutdated(hasRealActiveVouchers && backupNeedsAttention);
        } catch (e) {
            if (!mountedRef.current || seq !== fetchSeqRef.current) return;
            void logger.error('Failed to fetch dashboard data', e);
            setFeedbackMsg(translateError(e, tRef.current));
        } finally {
            if (mountedRef.current && seq === fetchSeqRef.current) setIsLoading(false);
        }
    }, [folderName]);

    useEffect(() => {
        mountedRef.current = true;
        void logger.debug('Dashboard component displayed');
        void fetchData();

        const loadPostInbox = () => {
            postService
                .getPostInboxSummary()
                .then((summary) => {
                    if (!mountedRef.current) return;
                    setPendingSignRequests(summary.pendingSignRequests || []);
                    setPendingWotHandshakes(summary.pendingWotHandshakes || []);
                    setPendingTolerancePayments(summary.pendingTolerancePayments || []);
                    setPendingNonContactPayments(summary.pendingNonContactPayments || []);
                    setUnsupportedMessages(summary.unsupportedMessages || []);
                })
                .catch(() => {});
        };

        const handlePostInboxUpdated = () => {
            loadPostInbox();
            void fetchData();
        };
        const handleExternalDataUpdated = () => {
            void fetchData();
        };
        const handleSyncStatusUpdated = () => {
            const syncSeq = ++syncOverviewSeqRef.current;
            marketService
                .getSyncOverviewStatus()
                .then((overview) => {
                    if (!mountedRef.current || syncSeq !== syncOverviewSeqRef.current) return;
                    setSyncConnectedCount(overview?.connectedCount || 0);
                    setSyncOverview(overview ?? null);
                })
                .catch(() => {});
        };

        loadPostInbox();
        postService.syncPostChannels(undefined, undefined, { respectCooldown: true }).catch(() => {});
        window.addEventListener(APP_EVENTS.POST_INBOX_UPDATED, handlePostInboxUpdated);
        window.addEventListener(MY_PROFILE_UPDATED_EVENT, handleExternalDataUpdated);
        window.addEventListener(SYNC_STATUS_UPDATED_EVENT, handleSyncStatusUpdated);
        window.addEventListener(APP_EVENTS.BACKUP_UPDATED, handleExternalDataUpdated);
        return () => {
            mountedRef.current = false;
            window.removeEventListener(APP_EVENTS.POST_INBOX_UPDATED, handlePostInboxUpdated);
            window.removeEventListener(MY_PROFILE_UPDATED_EVENT, handleExternalDataUpdated);
            window.removeEventListener(SYNC_STATUS_UPDATED_EVENT, handleSyncStatusUpdated);
            window.removeEventListener(APP_EVENTS.BACKUP_UPDATED, handleExternalDataUpdated);
        };
    }, [fetchData]);

    const handleOpenSignRequest = useCallback(
        async (req: FrontendPendingSignRequest) => {
            setIsOpeningSignRequest(req.msgId);
            try {
                const voucherData = await voucherService.openSigningRequest(req.containerBytes);
                if (voucherData) {
                    navigate({
                        view: 'sign_request',
                        voucherData,
                        requestMsgId: req.msgId,
                        senderDid: req.senderDid,
                        anchorManifestJson: voucherData.anchorManifestJson ?? undefined,
                        anchorDelegationsJson: voucherData.anchorDelegationsJson ?? undefined,
                    });
                }
            } catch (e) {
                logger.error(`Failed to open signing request: ${stringifyError(e)}`);
                setFeedbackMsg(translateError(e, t));
            } finally {
                setIsOpeningSignRequest(null);
            }
        },
        [navigate, t],
    );

    const handleDismissSignRequest = useCallback(
        async (msgId: string) => {
            try {
                await protectAction(async (pwd) => {
                    await postService.dismissPendingPostItem('sign_request', msgId, pwd || undefined);
                });
                setPendingSignRequests((prev) => prev.filter((r) => r.msgId !== msgId));
            } catch (e) {
                logger.error(`Failed to dismiss sign request: ${stringifyError(e)}`);
                setFeedbackMsg(translateError(e, t));
            }
        },
        [protectAction, t],
    );

    const handleDismissUnsupportedPost = useCallback(
        async (msgId: string) => {
            try {
                await protectAction(async (pwd) => {
                    await postService.dismissPendingPostItem('unsupported', msgId, pwd || undefined);
                });
                setUnsupportedMessages((prev) => prev.filter((m) => m.msgId !== msgId));
            } catch (e) {
                logger.error(`Failed to dismiss unsupported PoST item: ${stringifyError(e)}`);
                setFeedbackMsg(translateError(e, t));
            }
        },
        [protectAction, t],
    );

    const handleConfirmTolerancePayment = useCallback(
        async (msgId: string): Promise<boolean> => {
            try {
                const payload = await protectAction(async (pwd) => {
                    return await postService.confirmPendingPostPayment(msgId, pwd || undefined);
                }, protectCommandOptions('confirm_pending_post_payment'));
                if (!payload || !mountedRef.current) return false;
                setPendingTolerancePayments((prev) => prev.filter((p) => p.msgId !== msgId));
                await fetchData();
                return true;
            } catch (e) {
                if (!mountedRef.current) return false;
                if (
                    isBackendError(e) &&
                    (e.code === 'error.transfer.bundleAlreadySpentOnL2' ||
                        e.code === 'error.transfer.bundleTooOld' ||
                        e.code === 'error.transfer.bundleAlreadyProcessed')
                ) {
                    setPendingTolerancePayments((prev) => prev.filter((p) => p.msgId !== msgId));
                    void fetchData();
                }
                logger.error(`Failed to confirm pending tolerance payment: ${stringifyError(e)}`);
                setFeedbackMsg(translateError(e, t));
                return false;
            }
        },
        [fetchData, protectAction, t],
    );

    const handleDismissTolerancePayment = useCallback(
        async (msgId: string) => {
            try {
                await protectAction(async (pwd) => {
                    await postService.dismissPendingPostItem('tolerance_payment', msgId, pwd || undefined);
                });
                setPendingTolerancePayments((prev) => prev.filter((p) => p.msgId !== msgId));
            } catch (e) {
                logger.error(`Failed to dismiss pending tolerance payment: ${stringifyError(e)}`);
                setFeedbackMsg(translateError(e, t));
            }
        },
        [protectAction, t],
    );

    const handleAcceptNonContactPayment = useCallback(
        async (msgId: string, senderDid: string, saveAsContact: boolean): Promise<boolean> => {
            try {
                const payload = await protectAction(async (pwd) => {
                    return await postService.acceptPendingNonContactPayment(
                        msgId,
                        senderDid,
                        saveAsContact,
                        pwd || undefined,
                    );
                }, protectCommandOptions('accept_pending_non_contact_payment'));
                if (!payload || !mountedRef.current) return false;
                setPendingNonContactPayments((prev) =>
                    prev.filter((p) => !(p.msgId === msgId && p.senderDid === senderDid)),
                );
                await fetchData();
                return true;
            } catch (e) {
                if (!mountedRef.current) return false;
                if (
                    isBackendError(e) &&
                    (e.code === 'error.transfer.bundleAlreadySpentOnL2' ||
                        e.code === 'error.transfer.bundleTooOld' ||
                        e.code === 'error.transfer.bundleAlreadyProcessed' ||
                        e.code === 'error.transfer.toleranceReviewRequired')
                ) {
                    setPendingNonContactPayments((prev) =>
                        prev.filter((p) => !(p.msgId === msgId && p.senderDid === senderDid)),
                    );
                    void fetchData();
                }
                logger.error(`Failed to accept non-contact payment: ${stringifyError(e)}`);
                setFeedbackMsg(translateError(e, t));
                return false;
            }
        },
        [fetchData, protectAction, t],
    );

    const handleDismissNonContactPayment = useCallback(
        async (msgId: string, senderDid: string, muteSender: boolean): Promise<boolean> => {
            try {
                await protectAction(async (pwd) => {
                    await postService.dismissPendingNonContactPayment(
                        msgId,
                        senderDid,
                        muteSender,
                        pwd || undefined,
                    );
                }, protectCommandOptions('dismiss_pending_non_contact_payment'));
                if (!mountedRef.current) return false;
                setPendingNonContactPayments((prev) =>
                    prev.filter((p) => !(p.msgId === msgId && p.senderDid === senderDid)),
                );
                return true;
            } catch (e) {
                if (!mountedRef.current) return false;
                logger.error(`Failed to dismiss non-contact payment: ${stringifyError(e)}`);
                setFeedbackMsg(translateError(e, t));
                return false;
            }
        },
        [protectAction, t],
    );

    const handleReturnNonContactPayment = useCallback(
        async (msgId: string, senderDid: string): Promise<boolean> => {
            try {
                const res = await protectAction(async (pwd) => {
                    return await postService.returnPendingNonContactPayment(
                        msgId,
                        senderDid,
                        pwd || undefined,
                    );
                }, protectCommandOptions('return_pending_non_contact_payment'));
                if (!res || !mountedRef.current) return false;
                setPendingNonContactPayments((prev) =>
                    prev.filter((p) => !(p.msgId === msgId && p.senderDid === senderDid)),
                );
                setFeedbackMsg(formatDelayedRejectFeedback(res, t));
                await fetchData();
                return true;
            } catch (e) {
                if (!mountedRef.current) return false;
                logger.error(`Failed to return non-contact payment: ${stringifyError(e)}`);
                setFeedbackMsg(translateError(e, t));
                return false;
            }
        },
        [fetchData, protectAction, t],
    );

    const handleRejectDelayedTolerancePayment = useCallback(
        async (msgId: string): Promise<boolean> => {
            try {
                const res = await protectAction(async (pwd) => {
                    return await transferService.rejectAndReturnDelayedBundle({
                        pendingMsgId: msgId,
                        depositToPost: true,
                        password: pwd || undefined,
                    });
                }, protectCommandOptions('reject_and_return_delayed_bundle'));
                if (!res || !mountedRef.current) return false;
                setPendingTolerancePayments((prev) => prev.filter((p) => p.msgId !== msgId));
                setFeedbackMsg(formatDelayedRejectFeedback(res, t));
                await fetchData();
                return true;
            } catch (e) {
                if (!mountedRef.current) return false;
                logger.error(`Failed to reject & return delayed payment: ${stringifyError(e)}`);
                setFeedbackMsg(translateError(e, t));
                return false;
            }
        },
        [fetchData, protectAction, t],
    );

    const isDismissingExpiringSoonRef = useRef(false);
    const expiryWarningDays =
        appConfig?.uiPreferences.expiryWarningDays ?? VOUCHER_EXPIRING_SOON_DAYS;
    const expiryWarningSnoozeDays =
        appConfig?.uiPreferences.expiryWarningSnoozeDays ?? DEFAULT_EXPIRY_WARNING_SNOOZE_DAYS;
    const expiringSoonDismissed = isExpiryWarningSnoozed(
        expiringSoonSnoozedUntil,
        expiryWarningSnoozeDays,
    );

    const handleDismissExpiringSoon = useCallback(async () => {
        if (isDismissingExpiringSoonRef.current) return;
        isDismissingExpiringSoonRef.current = true;
        try {
            const snoozedUntil = computeExpiryWarningSnoozedUntilUnix(expiryWarningSnoozeDays);
            const updatedUi = await protectAction(
                async (pwd) => {
                    return await settingsService.patchUiPreferences(
                        { expiryWarningSnoozedUntilUnix: snoozedUntil },
                        pwd || undefined,
                    );
                },
                protectCommandOptions('patch_ui_preferences'),
            );
            if (updatedUi) {
                setExpiringSoonSnoozedUntil(
                    updatedUi.expiryWarningSnoozedUntilUnix ?? snoozedUntil,
                );
                setAppConfig((prev) => (prev ? { ...prev, uiPreferences: updatedUi } : prev));
            }
        } catch (e) {
            logger.warn(`Failed to dismiss expiry warning banner: ${stringifyError(e)}`);
        } finally {
            isDismissingExpiringSoonRef.current = false;
        }
    }, [expiryWarningSnoozeDays, protectAction]);

    const handleViewModeChange = useCallback(
        async (mode: 'spendable' | 'net') => {
            setBalanceViewMode(mode);
            if (!hasCachedSession) return;
            try {
                const updatedUi = await settingsService.patchUiPreferences({ balanceViewMode: mode });
                if (updatedUi && appConfig) {
                    setAppConfig({ ...appConfig, uiPreferences: updatedUi });
                }
            } catch (e) {
                logger.warn(`Failed to persist balanceViewMode preference: ${stringifyError(e)}`);
            }
        },
        [appConfig, hasCachedSession],
    );

    const handleReconcileSyncAlert = useCallback(async () => {
        setIsReconcilingSyncAlert(true);
        try {
            await protectAction(async (password) => {
                const res = await backupService.reconcileRestoredWalletL2(password || undefined);
                notifySyncStatusUpdated();
                const refreshedConfig = await settingsService.getConfig().catch(() => null);
                if (refreshedConfig) {
                    setAppConfig(refreshedConfig);
                } else if (!res.pendingRestoreL2Reconciliation) {
                    setAppConfig((prev) =>
                        prev
                            ? {
                                  ...prev,
                                  lifecycle: {
                                      ...prev.lifecycle,
                                      pendingRestoreL2Reconciliation: false,
                                      walletSyncAlert:
                                          prev.lifecycle.walletSyncAlert?.kind ===
                                          'stale_local_backup'
                                              ? null
                                              : prev.lifecycle.walletSyncAlert,
                                  },
                              }
                            : prev,
                    );
                }
                if (res.pendingRestoreL2Reconciliation) {
                    setFeedbackMsg(
                        t(
                            'transfer.pendingL2ReconciliationStillBlocked',
                            'Der Online-Sicherheitsabgleich ist noch nicht abgeschlossen. Bitte prüfe die Hinweise oben und stelle sicher, dass ein aktives Online-Postfach erreichbar ist.',
                        ),
                    );
                }
            }, protectCommandOptions('reconcile_restored_wallet_l2'));
        } catch (err) {
            setFeedbackMsg(translateError(err, t));
        } finally {
            setIsReconcilingSyncAlert(false);
        }
    }, [protectAction, t]);

    const handleDismissSyncAlert = useCallback(async () => {
        try {
            await protectAction(async (password) => {
                await backupService.dismissWalletSyncAlert(password || undefined);
                setAppConfig((prev) =>
                    prev
                        ? {
                              ...prev,
                              lifecycle: {
                                  ...prev.lifecycle,
                                  walletSyncAlert: null,
                              },
                          }
                        : prev,
                );
            });
        } catch (err) {
            setFeedbackMsg(translateError(err, t));
        }
    }, [protectAction, t]);

    const handleProtectedNavigate = useCallback(
        (target: Parameters<typeof navigate>[0]) => {
            navigate(target);
        },
        [navigate],
    );

    return {
        profileName,
        profileScope: folderName || profileName,
        integrityReport,
        userId,
        balances,
        activeVouchers,
        recentActivities,
        feedbackMsg,
        activeVouchersCount,
        incompleteCount,
        firstIncompleteVoucherId,
        quarantinedCount,
        pendingSignRequests,
        pendingWotHandshakes,
        pendingTolerancePayments,
        pendingNonContactPayments,
        unsupportedMessages,
        isOpeningSignRequest,
        expiringSoonCount,
        expiryWarningDays,
        expiringSoonDismissed,
        handleDismissExpiringSoon,
        isLoading,
        voucherCountsByStandard,
        hasProtectionRisk,
        hasAnyVouchers,
        backupStatus,
        isBackupOutdated,
        rehearsalSnoozed,
        setRehearsalSnoozed,
        appConfig,
        walletSyncAlert: appConfig?.lifecycle.walletSyncAlert ?? null,
        isReconcilingSyncAlert,
        handleReconcileSyncAlert,
        handleDismissSyncAlert,
        protectionStatus,
        setProtectionStatus,
        contactsCount,
        hasRatedContact,
        userProfile,
        hasQuickPin,
        hasVoucher,
        syncConnectedCount,
        syncOverview,
        balanceViewMode,
        handleViewModeChange,
        handleOpenSignRequest,
        handleDismissSignRequest,
        handleConfirmTolerancePayment,
        handleRejectDelayedTolerancePayment,
        handleDismissTolerancePayment,
        handleAcceptNonContactPayment,
        handleDismissNonContactPayment,
        handleReturnNonContactPayment,
        handleDismissUnsupportedPost,
        handleProtectedNavigate,
        navigate,
    };
}
