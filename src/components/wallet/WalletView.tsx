// src/components/WalletView.tsx
import { useState, useEffect, useCallback, useRef, useMemo } from "react";
import { useTranslation } from "react-i18next";
import { voucherService } from "../../services/voucherService";
import { postService } from "../../services/postService";
import { contactService } from "../../services/contactService";
import { logger } from "../../utils/log";
import { APP_EVENTS } from "../../utils/appEvents";
import { Button } from "../ui/Button";
import { Contact, FrontendPendingSignRequest, VoucherSummary, EndorsementOverview } from "../../types";
import { EndorsementsTab } from "./EndorsementsTab";
import type { OpenSentSignRequestItem } from "./OpenSignatureRequestsPanel";
import { stringifyError, translateError } from "../../utils/errorHelper";
import { PageLayout } from "../ui/PageLayout";
import { AlertBanner } from "../ui/AlertBanner";
import { SegmentedTabs } from "../ui/SegmentedTabs";
import { VoucherCard } from "../ui/VoucherCard";
import { 
    Plus, 
    History,
    ArrowUpRight,
    ArrowDownLeft,
    ChevronDown
} from "lucide-react";

import { useNavigation } from "../../context/NavigationContext";
import { getVoucherStatusKey, matchesVoucherQuery, useVoucherFilters } from "../../hooks/useVoucherFilters";
import { isSameIdentity } from "../../utils/userIdHelper";
import { VOUCHER_EXPIRING_SOON_DAYS } from "../../utils/walletEvents";
import { VoucherFilterBar } from "../voucher/VoucherFilterBar";

export function WalletView() {
    const { t } = useTranslation();
    const { navigate, goBack, appState } = useNavigation();
    
    const [vouchers, setVouchers] = useState<VoucherSummary[]>([]);
    const [endorsementState, setEndorsementState] = useState<{
        loading: boolean;
        overview: EndorsementOverview | null;
        error: string | null;
    }>({ loading: true, overview: null, error: null });
    const initialTab = appState.view === 'wallet' ? appState.initialTab : undefined;
    const [activeTab, setActiveTab] = useState<'vouchers' | 'endorsements'>(
        initialTab === 'endorsements' ? 'endorsements' : 'vouchers'
    );
    const [isArchiveExpanded, setIsArchiveExpanded] = useState(false);

    useEffect(() => {
        if (initialTab === 'endorsements' || initialTab === 'vouchers') {
            setActiveTab(initialTab);
        }
    }, [initialTab]);
    const [ownUserId, setOwnUserId] = useState<string>("");
    const [pendingSignRequests, setPendingSignRequests] = useState<FrontendPendingSignRequest[]>([]);
    const [openSentSignRequests, setOpenSentSignRequests] = useState<OpenSentSignRequestItem[]>([]);
    const [contacts, setContacts] = useState<Contact[]>([]);
    const [feedbackMsg, setFeedbackMsg] = useState("");

    // Extract initial filters from appState if available
    const initialStatusFilter = appState.view === 'wallet' ? appState.initialStatusFilter : undefined;
    const initialStandardFilter = appState.view === 'wallet' ? appState.initialStandardFilter : undefined;
    const initialFilter = appState.view === 'wallet' ? appState.initialFilter : undefined;
    const initialExpiringDays = appState.view === 'wallet' ? appState.initialExpiringDays : undefined;
    const expiringSoonDays =
        initialExpiringDays && initialExpiringDays > 0
            ? initialExpiringDays
            : VOUCHER_EXPIRING_SOON_DAYS;

    const { currentVouchers, archivedVouchers } = useMemo(() => {
        const current: VoucherSummary[] = [];
        const archived: VoucherSummary[] = [];
        for (const v of vouchers || []) {
            if (!v) continue;
            const statusKey = getVoucherStatusKey(v.status);
            if (statusKey === 'endorsed') {
                // Co-signed foreign vouchers live exclusively in the Endorsements tab.
                continue;
            }
            if (statusKey === 'archived') {
                archived.push(v);
            } else {
                current.push(v);
            }
        }
        return { currentVouchers: current, archivedVouchers: archived };
    }, [vouchers]);

    const {
        statusFilters,
        standardFilters,
        searchQuery,
        setSearchQuery,
        originFilter,
        setOriginFilter,
        modeFilter,
        setModeFilter,
        expiringSoonOnly,
        setExpiringSoonOnly,
        sortOption,
        setSortOption,
        statusCounts,
        standardCounts,
        filteredVouchers,
        activeFilterCount,
        toggleStatusFilter,
        toggleStandardFilter,
        resetFilters
    } = useVoucherFilters({ 
        vouchers: currentVouchers, 
        ownUserId,
        initialStatusFilter, 
        initialStandardFilter,
        initialFilter,
        expiringSoonDays,
    });

    const fetchSeqRef = useRef(0);
    const isMountedRef = useRef(true);
    const tRef = useRef(t);
    tRef.current = t;

    useEffect(() => {
        isMountedRef.current = true;
        return () => {
            isMountedRef.current = false;
        };
    }, []);

    const loadWalletData = useCallback(async () => {
        const seq = ++fetchSeqRef.current;
        try {
            voucherService
                .getEndorsementOverview()
                .then((overview) => {
                    if (!isMountedRef.current || fetchSeqRef.current !== seq) return;
                    setEndorsementState({ loading: false, overview, error: null });
                })
                .catch((err) => {
                    if (!isMountedRef.current || fetchSeqRef.current !== seq) return;
                    setEndorsementState({
                        loading: false,
                        overview: null,
                        error: translateError(err, tRef.current) || stringifyError(err),
                    });
                });

            const [voucherList, id] = await Promise.all([
                voucherService.getSummaries(),
                voucherService.getUserId().catch(() => ""),
            ]);
            if (!isMountedRef.current || fetchSeqRef.current !== seq) return;
            setVouchers(voucherList || []);
            setOwnUserId(id || "");

            if (typeof postService?.getPostInboxSummary === 'function') {
                Promise.resolve(postService.getPostInboxSummary())
                    .then((summary) => {
                        if (!isMountedRef.current || fetchSeqRef.current !== seq) return;
                        setPendingSignRequests(summary?.pendingSignRequests ?? []);
                    })
                    .catch(() => {});
            }
            if (typeof postService?.getAllOpenSentSignRequests === 'function') {
                Promise.resolve(postService.getAllOpenSentSignRequests())
                    .then((rows) => {
                        if (!isMountedRef.current || fetchSeqRef.current !== seq) return;
                        setOpenSentSignRequests(Array.isArray(rows) ? rows : []);
                    })
                    .catch(() => {});
            }
            if (typeof contactService?.getContacts === 'function') {
                Promise.resolve(contactService.getContacts())
                    .then((list) => {
                        if (!isMountedRef.current || fetchSeqRef.current !== seq) return;
                        setContacts(Array.isArray(list) ? list : []);
                    })
                    .catch(() => {});
            }
        } catch (e) {
            if (!isMountedRef.current || fetchSeqRef.current !== seq) return;
            void logger.error('Failed to fetch wallet data', e);
            setFeedbackMsg(translateError(e, tRef.current));
        }
    }, []);

    useEffect(() => {
        logger.info("WalletView component displayed");
        void loadWalletData();
    }, [loadWalletData]);

    useEffect(() => {
        const handleLiveRefresh = () => {
            void loadWalletData();
        };
        window.addEventListener(APP_EVENTS.POST_INBOX_UPDATED, handleLiveRefresh);
        window.addEventListener(APP_EVENTS.CONFLICTS_UPDATED, handleLiveRefresh);
        window.addEventListener(APP_EVENTS.SYNC_COMPLETED, handleLiveRefresh);
        return () => {
            window.removeEventListener(APP_EVENTS.POST_INBOX_UPDATED, handleLiveRefresh);
            window.removeEventListener(APP_EVENTS.CONFLICTS_UPDATED, handleLiveRefresh);
            window.removeEventListener(APP_EVENTS.SYNC_COMPLETED, handleLiveRefresh);
        };
    }, [loadWalletData]);

    const walletReturnView = useMemo(
        () => (appState.view === 'wallet' ? { ...appState, initialTab: activeTab } : appState),
        [appState, activeTab],
    );

    const handleOpenVoucher = useCallback((voucherId: string) => {
        navigate({ view: "voucher_details", voucherId, previousView: walletReturnView });
    }, [navigate, walletReturnView]);

    const handleRequestSignature = useCallback((voucherId: string, e: React.MouseEvent) => {
        e.stopPropagation();
        navigate({ view: "voucher_details", voucherId, previousView: walletReturnView });
    }, [navigate, walletReturnView]);

    const allStatusNames = ['active', 'incomplete', 'pending_reconciliation', 'expired', 'quarantined'];
    const availableStatuses = allStatusNames.filter(s => statusCounts[s] > 0 || statusFilters.includes(s));
    const availableStandards = useMemo(
        () =>
            Array.from(
                new Set(currentVouchers.map((v) => v?.displayStandardName).filter(Boolean)),
            ).sort() as string[],
        [currentVouchers],
    );
    const trimmedSearchQuery = searchQuery.trim().toLowerCase();
    const visibleArchivedVouchers = useMemo(() => {
        if (archivedVouchers.length === 0) return [];
        const filtered = archivedVouchers.filter((v) => {
            if (standardFilters.length > 0 && !standardFilters.includes(v.displayStandardName || '')) {
                return false;
            }
            if (originFilter === 'own') {
                if (!ownUserId || !isSameIdentity(v.creatorId, ownUserId)) return false;
            } else if (originFilter === 'received') {
                if (ownUserId && isSameIdentity(v.creatorId, ownUserId)) return false;
            }
            if (modeFilter === 'real' && v.isTestVoucher) return false;
            if (modeFilter === 'test' && !v.isTestVoucher) return false;
            if (trimmedSearchQuery && !matchesVoucherQuery(v, trimmedSearchQuery)) {
                return false;
            }
            return true;
        });
        return [...filtered].sort((a, b) => {
            const parsedA = a.validUntil ? Date.parse(a.validUntil) : NaN;
            const parsedB = b.validUntil ? Date.parse(b.validUntil) : NaN;
            const timeA = Number.isFinite(parsedA) ? parsedA : 0;
            const timeB = Number.isFinite(parsedB) ? parsedB : 0;
            return timeB - timeA;
        });
    }, [archivedVouchers, standardFilters, originFilter, modeFilter, ownUserId, trimmedSearchQuery]);
    const showArchiveSection =
        statusFilters.length === 0 &&
        !expiringSoonOnly &&
        visibleArchivedVouchers.length > 0;
    const draftVouchers = useMemo(
        () =>
            currentVouchers.filter(
                (v) =>
                    v.status === 'incomplete' &&
                    Boolean(ownUserId) &&
                    isSameIdentity(v.creatorId, ownUserId),
            ),
        [currentVouchers, ownUserId],
    );
    const activeEndorsementCount =
        (endorsementState.overview?.groups ?? []).reduce(
            (sum, g) => sum + g.givenActiveCount + g.receivedActiveCount,
            0,
        ) + pendingSignRequests.length;

    return (
        <PageLayout
            onBack={goBack}
            actions={
                <div className="flex items-center gap-1.5 sm:gap-2">
                    <Button 
                        onClick={() => navigate({ view: 'send_vouchers' })} 
                        size="sm"
                        variant="secondary"
                        className="gap-1.5 px-2.5 @[420px]:px-4"
                        aria-label={t('transfer.send')}
                        data-testid="wallet-action-send"
                    >
                        <ArrowUpRight size={16} />
                        <span className="hidden @[375px]:inline whitespace-nowrap">{t('transfer.send')}</span>
                    </Button>
                    <Button 
                        onClick={() => navigate({ view: 'receive_bundle' })} 
                        size="sm"
                        variant="secondary"
                        className="gap-1.5 px-2.5 @[420px]:px-4"
                        aria-label={t('transfer.receive')}
                        data-testid="wallet-action-receive"
                    >
                        <ArrowDownLeft size={16} />
                        <span className="hidden @[375px]:inline whitespace-nowrap">{t('transfer.receive')}</span>
                    </Button>
                    <Button 
                        onClick={() => navigate({ view: 'create_voucher', previousView: walletReturnView })} 
                        size="sm" 
                        variant="primary"
                        className="gap-1.5 px-2.5 @[420px]:px-4"
                        data-testid="wallet-action-create"
                    >
                        <Plus size={16} />
                        <span>{t('common.create')}</span>
                    </Button>
                </div>
            }
        >
            <div className="max-w-5xl mx-auto space-y-6">
                <SegmentedTabs<'vouchers' | 'endorsements'>
                    activeTab={activeTab}
                    onChange={setActiveTab}
                    tabs={[
                        {
                            id: 'vouchers',
                            label: t('wallet.tabs.vouchers'),
                            testId: 'wallet-tab-vouchers',
                        },
                        {
                            id: 'endorsements',
                            label: t('wallet.tabs.endorsements'),
                            testId: 'wallet-tab-endorsements',
                            badge: activeEndorsementCount > 0 ? activeEndorsementCount : undefined,
                            badgeTestId: 'wallet-endorsements-badge',
                        },
                    ]}
                />

                {activeTab === 'endorsements' ? (
                    <EndorsementsTab
                        externalState={endorsementState}
                        pendingSignRequests={pendingSignRequests}
                        openSentSignRequests={openSentSignRequests}
                        draftVouchers={draftVouchers}
                        contacts={contacts}
                        onRequestsChanged={() => { void loadWalletData(); }}
                    />
                ) : (
                    <>
                        {feedbackMsg && (
                            <AlertBanner variant="error">
                                {feedbackMsg}
                            </AlertBanner>
                        )}
                        <VoucherFilterBar 
                    statusFilters={statusFilters}
                    standardFilters={standardFilters}
                    searchQuery={searchQuery}
                    setSearchQuery={setSearchQuery}
                    originFilter={originFilter}
                    setOriginFilter={setOriginFilter}
                    modeFilter={modeFilter}
                    setModeFilter={setModeFilter}
                    expiringSoonOnly={expiringSoonOnly}
                    setExpiringSoonOnly={setExpiringSoonOnly}
                    expiringSoonDays={expiringSoonDays}
                    sortOption={sortOption}
                    setSortOption={setSortOption}
                    statusCounts={statusCounts}
                    standardCounts={standardCounts}
                    activeFilterCount={activeFilterCount}
                    toggleStatusFilter={toggleStatusFilter}
                    toggleStandardFilter={toggleStandardFilter}
                    resetFilters={resetFilters}
                    availableStatuses={availableStatuses}
                    availableStandards={availableStandards}
                />

                <div className="space-y-4">
                    {filteredVouchers.length > 0 ? filteredVouchers.map(v => (
                        <VoucherCard 
                            key={v.localInstanceId}
                            voucher={v}
                            mode="view"
                            onOpen={handleOpenVoucher}
                            onRequestSignature={handleRequestSignature}
                        />
                    )) : (
                        <div className="text-center py-16 px-6 bg-white/50 rounded-3xl border-2 border-dashed border-theme-subtle/50 space-y-4">
                            <History size={48} className="mx-auto text-theme-light opacity-20" />
                            <p className="text-sm font-black text-theme-placeholder uppercase tracking-[0.2em]">
                                {activeFilterCount === 0 && archivedVouchers.length > 0
                                    ? t('wallet.noCurrentVouchers')
                                    : t('wallet.noVouchersFound')}
                            </p>
                            <div className="flex flex-wrap items-center justify-center gap-2 pt-1">
                                {activeFilterCount > 0 ? (
                                    <Button variant="outline" size="sm" onClick={resetFilters}>
                                        {t('voucher.filter.reset')}
                                    </Button>
                                ) : (
                                    <>
                                        <Button variant="primary" size="sm" onClick={() => navigate({ view: 'create_voucher', previousView: walletReturnView })}>
                                            {t('voucher.create')}
                                        </Button>
                                        <Button variant="outline" size="sm" onClick={() => navigate({ view: 'receive_bundle' })}>
                                            {t('transfer.receive')}
                                        </Button>
                                    </>
                                )}
                            </div>
                        </div>
                    )}
                </div>

                {showArchiveSection && (
                    <div className="pt-2 space-y-3" data-testid="wallet-archive-section">
                        <button
                            type="button"
                            data-testid="wallet-archive-toggle"
                            aria-expanded={isArchiveExpanded}
                            onClick={() => setIsArchiveExpanded((prev) => !prev)}
                            className="w-full flex items-center justify-between gap-3 px-4 py-3 rounded-2xl bg-white/60 border border-theme-subtle/50 hover:bg-white transition-colors text-left cursor-pointer"
                        >
                            <div className="flex items-center gap-2.5 min-w-0">
                                <History size={16} className="text-theme-light shrink-0" />
                                <div className="min-w-0">
                                    <span className="text-xs font-black text-theme-secondary uppercase tracking-wider">
                                        {t('wallet.archiveSectionTitle', { count: visibleArchivedVouchers.length })}
                                    </span>
                                    {trimmedSearchQuery.length > 0 && !isArchiveExpanded ? (
                                        <span className="block sm:inline text-xs text-theme-light sm:ml-2">
                                            {t('wallet.archiveSearchMatches', { count: visibleArchivedVouchers.length })}
                                        </span>
                                    ) : (
                                        <span className="hidden sm:inline text-xs text-theme-light ml-2">
                                            {t('wallet.archiveSectionHint')}
                                        </span>
                                    )}
                                </div>
                            </div>
                            <div className="flex items-center gap-2 shrink-0">
                                {trimmedSearchQuery.length > 0 && !isArchiveExpanded && (
                                    <span className="text-xs font-bold text-theme-primary">
                                        {t('wallet.archiveShowMatches')}
                                    </span>
                                )}
                                <ChevronDown
                                    size={16}
                                    className={`text-theme-light transition-transform duration-200 ${isArchiveExpanded ? 'rotate-180' : ''}`}
                                />
                            </div>
                        </button>

                        {isArchiveExpanded && (
                            <div className="space-y-4" data-testid="wallet-archive-list">
                                {visibleArchivedVouchers.map((v) => (
                                    <VoucherCard
                                        key={v.localInstanceId}
                                        voucher={v}
                                        mode="view"
                                        onOpen={handleOpenVoucher}
                                    />
                                ))}
                            </div>
                        )}
                    </div>
                )}
                    </>
                )}
            </div>
        </PageLayout>
    );
}
