// src/components/transfer/useTransactionHistory.ts
import { useState, useEffect, useMemo, useRef } from 'react';
import { useTranslation } from 'react-i18next';
import { transferService } from '../../services/transferService';
import { postService } from '../../services/postService';
import { settingsService } from '../../services/settingsService';
import { marketService } from '../../services/marketService';
import { APP_EVENTS } from '../../utils/appEvents';
import { useNavigation } from '../../context/NavigationContext';
import { useOptionalSession } from '../../context/SessionContext';
import { useContactResolver } from '../../hooks/useContactResolver';
import { useStandardUnits } from '../../hooks/useStandardUnits';
import { canNativeShareFile, saveBytesToFile, shareOrSaveBytes } from '../../utils/fileIo';
import { buildStatementCsv } from '../../utils/csvExport';
import { formatSummary } from '../../utils/format';
import { buildTransferFilename, findContactByDid } from '../../utils/userIdHelper';
import { hasTransferSyncCapability } from '../../utils/syncCapability';
import { isTransferWalletEvent, summarizeTransactionHistory } from '../../utils/walletEvents';
import { logger } from '../../utils/log';
import { translateError, stringifyError } from '../../utils/errorHelper';
import type { DirectionFilter, PeriodFilter } from './HistoryFilterBar';
import type {
    AppConfigDto,
    FrontendPendingOutgoingPayment,
    TransactionRecord,
    WalletEvent,
} from '../../types';

export function subtractCalendarMonths(reference: Date, months: number): Date {
    const monthStart = new Date(reference.getFullYear(), reference.getMonth() - months, 1, 0, 0, 0, 0);
    const lastDayOfTargetMonth = new Date(
        monthStart.getFullYear(),
        monthStart.getMonth() + 1,
        0,
    ).getDate();
    const clampedDay = Math.min(reference.getDate(), lastDayOfTargetMonth);
    return new Date(monthStart.getFullYear(), monthStart.getMonth(), clampedDay, 0, 0, 0, 0);
}

export function parseLocalDateBoundary(value: string, boundary: 'start' | 'end'): Date | null {
    const match = /^(\d{4})-(\d{2})-(\d{2})$/.exec(value.trim());
    if (!match) return null;
    const year = Number(match[1]);
    const month = Number(match[2]);
    const day = Number(match[3]);
    if (month < 1 || month > 12 || day < 1 || day > 31) return null;
    const date =
        boundary === 'start'
            ? new Date(year, month - 1, day, 0, 0, 0, 0)
            : new Date(year, month - 1, day, 23, 59, 59, 999);
    if (
        date.getFullYear() !== year ||
        date.getMonth() !== month - 1 ||
        date.getDate() !== day
    ) {
        return null;
    }
    return date;
}

export type TransactionHistoryTab = 'payments' | 'events';

export const EVENT_PAGE_SIZE = 100;

function parseEventTimestampMs(iso: string): number {
    const ms = new Date(iso).getTime();
    return Number.isNaN(ms) ? 0 : ms;
}

function mergeEventsById(existing: WalletEvent[], incoming: WalletEvent[]): WalletEvent[] {
    const byId = new Map<string, WalletEvent>();
    for (const ev of existing) {
        byId.set(ev.eventId, ev);
    }
    for (const ev of incoming) {
        byId.set(ev.eventId, ev);
    }
    return Array.from(byId.values()).sort((a, b) => {
        const diff = parseEventTimestampMs(b.timestamp) - parseEventTimestampMs(a.timestamp);
        if (diff !== 0) return diff;
        return b.eventId.localeCompare(a.eventId);
    });
}

export function useTransactionHistory(
    initialExpandedId?: string,
    initialTab?: TransactionHistoryTab,
) {
    const { t } = useTranslation();
    const { navigate, goBack } = useNavigation();
    const session = useOptionalSession();
    const protectAction =
        session?.protectAction ??
        (<T,>(action: (password: string | null) => Promise<T>): Promise<T | void> => action(null));
    const { resolveIdentity, isKnownContact, contacts, refresh: refreshContacts } = useContactResolver();
    const { formatUnit } = useStandardUnits();

    const [history, setHistory] = useState<TransactionRecord[]>([]);
    const [events, setEvents] = useState<WalletEvent[]>([]);
    const [eventsError, setEventsError] = useState('');
    const [hasMoreEvents, setHasMoreEvents] = useState(false);
    const [isLoadingMoreEvents, setIsLoadingMoreEvents] = useState(false);
    const [loadMoreError, setLoadMoreError] = useState('');
    const [activeTab, setActiveTab] = useState<TransactionHistoryTab>(initialTab ?? 'payments');
    const [showTransfersInEventLog, setShowTransfersInEventLog] = useState(false);
    const [config, setConfig] = useState<AppConfigDto | null>(null);
    const [hasOwnSync, setHasOwnSync] = useState(false);
    const [error, setError] = useState('');
    const [isLoading, setIsLoading] = useState(true);
    const [bundleFeedback, setBundleFeedback] = useState<Record<string, string>>({});
    const [isSavingBundle, setIsSavingBundle] = useState<string | null>(null);
    const [expandedId, setExpandedId] = useState<string | null>(initialExpandedId ?? null);
    const resolvedInitialForRef = useRef<string | undefined>(undefined);
    const eventsRef = useRef<WalletEvent[]>([]);
    const hasLoadedEventsRef = useRef(false);
    const loadingMoreRef = useRef(false);
    const postSummarySeqRef = useRef(0);
    const mountedRef = useRef(true);
    const tRef = useRef(t);
    tRef.current = t;

    useEffect(() => {
        mountedRef.current = true;
        return () => {
            mountedRef.current = false;
        };
    }, []);

    useEffect(() => {
        if (initialTab !== undefined) {
            setActiveTab(initialTab);
        }
    }, [initialTab]);

    useEffect(() => {
        resolvedInitialForRef.current = undefined;
        if (initialExpandedId !== undefined) {
            setExpandedId(initialExpandedId);
        }
    }, [initialExpandedId]);

    useEffect(() => {
        if (!initialExpandedId || history.length === 0) return;
        if (resolvedInitialForRef.current === initialExpandedId) return;
        const match = history.find(
            (record) => record.id === initialExpandedId || record.bundleId === initialExpandedId,
        );
        if (match) {
            resolvedInitialForRef.current = initialExpandedId;
            setExpandedId(match.id);
        }
    }, [initialExpandedId, history]);
    const [unacknowledgedPayments, setUnacknowledgedPayments] = useState<string[]>([]);
    const [pendingOutgoingPayments, setPendingOutgoingPayments] = useState<
        FrontendPendingOutgoingPayment[]
    >([]);
    const [isConfirmingOfflineId, setIsConfirmingOfflineId] = useState<string | null>(null);
    const [offlineConfirmFeedback, setOfflineConfirmFeedback] = useState<Record<string, string>>({});
    const [isRedepositingId, setIsRedepositingId] = useState<string | null>(null);
    const [redepositFeedback, setRedepositFeedback] = useState<Record<string, string>>({});

    const [searchQuery, setSearchQuery] = useState('');
    const [directionFilter, setDirectionFilter] = useState<DirectionFilter>('all');
    const [currencyFilter, setCurrencyFilter] = useState<string>('all');
    const [periodFilter, setPeriodFilter] = useState<PeriodFilter>('all');
    const [customFrom, setCustomFrom] = useState<string>('');
    const [customTo, setCustomTo] = useState<string>('');
    const [exportSuccessMsg, setExportSuccessMsg] = useState<string | null>(null);
    const [exportErrorMsg, setExportErrorMsg] = useState<string | null>(null);
    const [contactModalData, setContactModalData] = useState<{ did: string; name?: string } | null>(
        null,
    );

    useEffect(() => {
        let active = true;
        async function fetchHistory() {
            logger.info('TransactionHistoryView: Loading history.');
            const hasGetEventHistory = typeof transferService.getEventHistory === 'function';
            const [historyResult, eventsResult] = await Promise.allSettled([
                transferService.getHistory(),
                hasGetEventHistory
                    ? Promise.resolve(transferService.getEventHistory(0, EVENT_PAGE_SIZE))
                    : Promise.resolve([] as WalletEvent[]),
            ]);
            if (!active) return;

            if (historyResult.status === 'fulfilled') {
                const records = [...historyResult.value].sort(
                    (a, b) => new Date(b.timestamp).getTime() - new Date(a.timestamp).getTime(),
                );
                setHistory(records);
                setError('');
            } else {
                logger.error(`Failed to load transaction history: ${stringifyError(historyResult.reason)}`);
                setError(
                    tRef.current('history.loadFailed', {
                        error: translateError(historyResult.reason, tRef.current),
                    }),
                );
            }

            if (eventsResult.status === 'fulfilled') {
                const page = Array.isArray(eventsResult.value) ? eventsResult.value : [];
                setEventsError('');
                if (!hasLoadedEventsRef.current) {
                    hasLoadedEventsRef.current = true;
                    const merged = mergeEventsById([], page);
                    eventsRef.current = merged;
                    setEvents(merged);
                    setHasMoreEvents(hasGetEventHistory && page.length === EVENT_PAGE_SIZE);
                } else {
                    const merged = mergeEventsById(eventsRef.current, page);
                    eventsRef.current = merged;
                    setEvents(merged);
                }
            } else {
                logger.error(`Failed to load event history: ${stringifyError(eventsResult.reason)}`);
                setEventsError(
                    tRef.current('history.eventLogLoadFailed', {
                        error: translateError(eventsResult.reason, tRef.current),
                    }),
                );
            }

            setIsLoading(false);
        }
        fetchHistory();

        const loadPostSummary = () => {
            const seq = ++postSummarySeqRef.current;
            postService
                .getPostInboxSummary()
                .then((summary) => {
                    if (!active || seq !== postSummarySeqRef.current) return;
                    setUnacknowledgedPayments(summary.unacknowledgedPayments || []);
                    setPendingOutgoingPayments(summary.pendingOutgoingPayments || []);
                })
                .catch(() => {});
        };
        if (typeof settingsService.getConfig === 'function') {
            Promise.resolve(settingsService.getConfig())
                .then((loadedConfig) => {
                    if (active && loadedConfig) {
                        setConfig(loadedConfig);
                    }
                })
                .catch(() => {});
        }
        if (typeof marketService?.getSyncOverviewStatus === 'function') {
            Promise.resolve(marketService.getSyncOverviewStatus())
                .then((overview) => {
                    if (active) {
                        setHasOwnSync(Boolean(overview?.hasOwnSync));
                    }
                })
                .catch(() => {});
        }
        const handlePostInboxUpdated = () => {
            loadPostSummary();
            void fetchHistory();
        };
        loadPostSummary();
        window.addEventListener(APP_EVENTS.POST_INBOX_UPDATED, handlePostInboxUpdated);
        return () => {
            active = false;
            window.removeEventListener(APP_EVENTS.POST_INBOX_UPDATED, handlePostInboxUpdated);
        };
    }, []);

    const availableCurrencies = useMemo(() => {
        const set = new Set<string>();
        for (const record of history) {
            if (record.summableAmounts) {
                for (const unit of Object.keys(record.summableAmounts)) set.add(unit);
            }
            if (record.involvedSourcesDetails) {
                for (const d of record.involvedSourcesDetails) {
                    if (d.displayCurrency) set.add(d.displayCurrency);
                    else if (d.unit) set.add(d.unit);
                }
            }
        }
        return Array.from(set).sort();
    }, [history]);

    const { customFromDate, customToDate, isInvalidDateRange } = useMemo(() => {
        if (periodFilter !== 'custom') {
            return { customFromDate: null, customToDate: null, isInvalidDateRange: false };
        }
        const fromDate = parseLocalDateBoundary(customFrom, 'start');
        const toDate = parseLocalDateBoundary(customTo, 'end');
        return {
            customFromDate: fromDate,
            customToDate: toDate,
            isInvalidDateRange:
                fromDate !== null && toDate !== null && fromDate.getTime() > toDate.getTime(),
        };
    }, [periodFilter, customFrom, customTo]);

    const filteredHistory = useMemo(() => {
        if (isInvalidDateRange) return [];

        const now = new Date();
        const thirtyDaysAgo = new Date(
            now.getFullYear(),
            now.getMonth(),
            now.getDate() - 30,
            0,
            0,
            0,
            0,
        );
        const threeMonthsAgo = subtractCalendarMonths(now, 3);
        const sixMonthsAgo = subtractCalendarMonths(now, 6);
        const currentYear = now.getFullYear();
        const query = searchQuery.trim().toLowerCase();

        return history.filter((record) => {
            if (directionFilter !== 'all' && record.direction !== directionFilter) return false;

            if (periodFilter !== 'all') {
                const recordDate = new Date(record.timestamp);
                const recordTime = recordDate.getTime();
                const hasCustomBound = customFromDate !== null || customToDate !== null;
                if ((periodFilter !== 'custom' || hasCustomBound) && Number.isNaN(recordTime)) {
                    return false;
                }
                if (periodFilter === 'last30Days') {
                    if (recordTime < thirtyDaysAgo.getTime()) return false;
                } else if (periodFilter === 'last3Months') {
                    if (recordTime < threeMonthsAgo.getTime()) return false;
                } else if (periodFilter === 'last6Months') {
                    if (recordTime < sixMonthsAgo.getTime()) return false;
                } else if (periodFilter === 'thisYear') {
                    if (recordDate.getFullYear() !== currentYear) return false;
                } else if (periodFilter === 'custom') {
                    if (customFromDate !== null && recordTime < customFromDate.getTime()) {
                        return false;
                    }
                    if (customToDate !== null && recordTime > customToDate.getTime()) {
                        return false;
                    }
                }
            }

            if (currencyFilter !== 'all') {
                const hasInSummable =
                    record.summableAmounts &&
                    Object.keys(record.summableAmounts).includes(currencyFilter);
                const hasInDetails = record.involvedSourcesDetails?.some(
                    (d) => d.displayCurrency === currencyFilter || d.unit === currencyFilter,
                );
                if (!hasInSummable && !hasInDetails) return false;
            }

            if (query) {
                const isSent = record.direction === 'sent';
                const resolvedName = resolveIdentity(
                    isSent ? record.recipientId : record.senderId,
                    isSent ? null : record.senderProfileName,
                ).toLowerCase();
                const summaryText = formatSummary(
                    record.summableAmounts,
                    record.countableItems,
                ).toLowerCase();
                const localizedSummaryText = formatSummary(
                    record.summableAmounts,
                    record.countableItems,
                    formatUnit,
                ).toLowerCase();

                const matches = [
                    resolvedName,
                    record.notes || '',
                    record.bundleId || '',
                    record.id,
                    record.recipientId || '',
                    record.senderId || '',
                    record.senderProfileName || '',
                    summaryText,
                    localizedSummaryText,
                ].some((field) => field.toLowerCase().includes(query));

                if (!matches) return false;
            }

            return true;
        });
    }, [
        history,
        directionFilter,
        periodFilter,
        customFromDate,
        customToDate,
        isInvalidDateRange,
        currencyFilter,
        searchQuery,
        resolveIdentity,
        formatUnit,
    ]);

    const summaryData = useMemo(
        () => summarizeTransactionHistory(filteredHistory),
        [filteredHistory],
    );

    const lifecycleEvents = useMemo(
        () => events.filter((ev) => !isTransferWalletEvent(ev)),
        [events],
    );

    const visibleEvents = showTransfersInEventLog ? events : lifecycleEvents;

    const loadMoreEvents = async () => {
        if (loadingMoreRef.current || !hasMoreEvents) return;
        if (typeof transferService.getEventHistory !== 'function') return;
        loadingMoreRef.current = true;
        setIsLoadingMoreEvents(true);
        setLoadMoreError('');
        try {
            const pageRaw = await transferService.getEventHistory(
                eventsRef.current.length,
                EVENT_PAGE_SIZE,
            );
            if (!mountedRef.current) return;
            const page = Array.isArray(pageRaw) ? pageRaw : [];
            const merged = mergeEventsById(eventsRef.current, page);
            eventsRef.current = merged;
            setEvents(merged);
            setHasMoreEvents(page.length === EVENT_PAGE_SIZE);
        } catch (e) {
            if (!mountedRef.current) return;
            logger.error(`Failed to load more wallet events: ${stringifyError(e)}`);
            setLoadMoreError(
                t('history.eventLogLoadMoreFailed', { error: translateError(e, t) }),
            );
        } finally {
            loadingMoreRef.current = false;
            if (mountedRef.current) {
                setIsLoadingMoreEvents(false);
            }
        }
    };

    const handleSaveBundle = async (record: TransactionRecord) => {
        if (!record.bundleData || record.bundleData.length === 0) {
            setBundleFeedback((f) => ({ ...f, [record.id]: t('history.noBundleData') }));
            return;
        }
        setIsSavingBundle(record.id);
        try {
            const saved = await shareOrSaveBytes(record.bundleData, {
                defaultFilename: buildTransferFilename(
                    record.recipientId ?? '',
                    record.timestamp,
                    record.bundleId || record.id,
                ),
                filters: [{ name: t('history.saveFilterName'), extensions: ['transfer'] }],
                preferShare: canNativeShareFile(),
            });
            if (saved) {
                setBundleFeedback((f) => ({
                    ...f,
                    [record.id]: saved.shared ? t('history.shared') : t('history.saved'),
                }));
            }
        } catch (e) {
            setBundleFeedback((f) => ({
                ...f,
                [record.id]: t('history.saveError', { error: translateError(e, t) }),
            }));
        } finally {
            setIsSavingBundle(null);
        }
    };

    const handleRedeposit = async (bundleId: string) => {
        setIsRedepositingId(bundleId);
        try {
            const res = await protectAction(async (pwd) => {
                return await postService.depositTransferToPost(bundleId, pwd || undefined);
            });
            if (res) {
                const recipientCount = res.recipientDepositedTo ?? 0;
                const parts: string[] = [];
                if (res.deliveryStatus === 'acknowledged') {
                    parts.push(t('history.statusSentAcknowledged'));
                } else if (recipientCount > 0) {
                    parts.push(t('history.redepositSuccess'));
                } else if (res.depositedTo > 0) {
                    parts.push(
                        t('history.redepositOwnCopyOnly'),
                    );
                }
                if (res.errors.length > 0) {
                    const translatedErrors = res.errors.map((e) => translateError(e, t)).join('; ');
                    parts.push(
                        recipientCount > 0
                            ? t('transfer.depositedPartialWarning', { details: translatedErrors })
                            : translatedErrors,
                    );
                }
                if (parts.length > 0) {
                    setRedepositFeedback((prev) => ({
                        ...prev,
                        [bundleId]: parts.join(' — '),
                    }));
                }
            }
        } catch (err) {
            setRedepositFeedback((prev) => ({ ...prev, [bundleId]: translateError(err, t) }));
        } finally {
            setIsRedepositingId(null);
        }
    };

    const pendingOutgoingByBundleId = useMemo(() => {
        const map = new Map<string, FrontendPendingOutgoingPayment>();
        for (const item of pendingOutgoingPayments) {
            map.set(item.bundleId, item);
        }
        return map;
    }, [pendingOutgoingPayments]);

    const handleConfirmOfflineReceived = async (bundleId: string) => {
        setIsConfirmingOfflineId(bundleId);
        try {
            const confirmedAt = await protectAction(async (pwd) => {
                return await postService.confirmOutgoingPaymentOfflineReceived(
                    bundleId,
                    pwd || undefined,
                );
            });
            if (typeof confirmedAt === 'number') {
                postSummarySeqRef.current += 1;
                setHistory((prev) =>
                    prev.map((rec) =>
                        rec.direction === 'sent' && rec.bundleId === bundleId
                            ? { ...rec, manualReceivedConfirmedAt: rec.manualReceivedConfirmedAt ?? confirmedAt }
                            : rec,
                    ),
                );
                setPendingOutgoingPayments((prev) =>
                    prev.map((item) =>
                        item.bundleId === bundleId
                            ? {
                                  ...item,
                                  needsOfflineCheck: false,
                                  isExpiringSoon: false,
                                  manualReceivedConfirmedAt: item.manualReceivedConfirmedAt ?? confirmedAt,
                              }
                            : item,
                    ),
                );
                setUnacknowledgedPayments((prev) => prev.filter((id) => id !== bundleId));
                setOfflineConfirmFeedback((prev) => {
                    const next = { ...prev };
                    delete next[bundleId];
                    return next;
                });
            }
        } catch (err) {
            setOfflineConfirmFeedback((prev) => ({
                ...prev,
                [bundleId]: translateError(err, t),
            }));
        } finally {
            setIsConfirmingOfflineId(null);
        }
    };

    const handleExportCsv = async () => {
        try {
            const datePart = new Date().toISOString().split('T')[0];
            const csvString = buildStatementCsv(filteredHistory, {
                resolveContactName: (did, name) => resolveIdentity(did, name),
                typeLabels: {
                    sent: t('history.filterOutbound'),
                    received: t('history.filterInbound'),
                },
                headers: {
                    date: t('history.date'),
                    type: t('history.txStatus'),
                    counterparty: t('history.counterparty'),
                    did: 'ID',
                    amount: t('history.value'),
                    currency: t('history.currency'),
                    purpose: t('history.notes'),
                    txId: t('history.receiptNumber'),
                },
            });

            const saved = await saveBytesToFile(new TextEncoder().encode(csvString), {
                defaultFilename: `kontoauszug-${datePart}.csv`,
                filters: [{ name: 'CSV (*.csv)', extensions: ['csv'] }],
                mimeType: 'text/csv;charset=utf-8',
            });
            if (saved) {
                setExportSuccessMsg(t('history.exportCsvSuccess'));
                setTimeout(() => setExportSuccessMsg(null), 3500);
            }
        } catch (e) {
            logger.error(`CSV export error: ${stringifyError(e)}`);
            setExportErrorMsg(t('history.exportCsvError', { error: translateError(e, t) }));
            setTimeout(() => setExportErrorMsg(null), 4000);
        }
    };

    return {
        navigate,
        goBack,
        resolveIdentity,
        isKnownContact,
        refreshContacts,
        history,
        events,
        lifecycleEvents,
        visibleEvents,
        eventsError,
        hasMoreEvents,
        isLoadingMoreEvents,
        loadMoreError,
        loadMoreEvents,
        activeTab,
        setActiveTab,
        showTransfersInEventLog,
        setShowTransfersInEventLog,
        error,
        isLoading,
        bundleFeedback,
        isSavingBundle,
        expandedId,
        setExpandedId,
        unacknowledgedPayments,
        pendingOutgoingByBundleId,
        isConfirmingOfflineId,
        offlineConfirmFeedback,
        handleConfirmOfflineReceived,
        isRedepositingId,
        redepositFeedback,
        searchQuery,
        setSearchQuery,
        directionFilter,
        setDirectionFilter,
        currencyFilter,
        setCurrencyFilter,
        periodFilter,
        setPeriodFilter,
        customFrom,
        setCustomFrom,
        customTo,
        setCustomTo,
        isInvalidDateRange,
        exportSuccessMsg,
        exportErrorMsg,
        contactModalData,
        setContactModalData,
        availableCurrencies,
        filteredHistory,
        summaryData,
        handleSaveBundle,
        handleRedeposit,
        handleExportCsv,
        resetFilters: () => {
            setSearchQuery('');
            setDirectionFilter('all');
            setCurrencyFilter('all');
            setPeriodFilter('all');
            setCustomFrom('');
            setCustomTo('');
        },
        protectAction,
        canRedepositRecord: (record: TransactionRecord, isUnacknowledged: boolean) =>
            isUnacknowledged ||
            hasTransferSyncCapability(
                config,
                findContactByDid(contacts, record.recipientId),
                hasOwnSync,
            ),
    };
}
