// src/components/wallet/dashboard/BalanceSummaryCards.tsx
import { useState, useEffect, useRef } from 'react';
import { createPortal } from 'react-dom';
import { useTranslation } from 'react-i18next';
import { Plus, ArrowDownLeft, Info, ChevronRight } from 'lucide-react';
import { Button } from '../../ui/Button';
import { Card } from '../../ui/Card';
import { InfoHint } from '../../ui/InfoHint';
import { formatAmount } from '../../../utils/format';
import { useStandardUnits } from '../../../hooks/useStandardUnits';
import { formatSignedNetBalance } from '../../../utils/walletEvents';
import type { useNavigation } from '../../../context/NavigationContext';
import type { AggregatedBalance } from '../../../types';

type NavigateFn = ReturnType<typeof useNavigation>['navigate'];

interface BalanceSummaryCardsProps {
    isLoading: boolean;
    balances: AggregatedBalance[];
    voucherCountsByStandard: Record<string, number>;
    balanceViewMode: 'spendable' | 'net';
    onViewModeChange: (mode: 'spendable' | 'net') => void;
    onProtectedNavigate: (target: Parameters<NavigateFn>[0]) => void;
    onNavigate: NavigateFn;
}

function calculatePopoverPosition(
    rect: DOMRect,
    popoverEl?: HTMLElement | null,
): { top: number; left: number } {
    const popoverWidth = popoverEl?.offsetWidth || 256;
    const popoverHeight = popoverEl?.offsetHeight || 180;
    const margin = 12;

    let left = rect.right - popoverWidth;
    if (left < margin) left = margin;
    if (typeof window !== 'undefined' && left + popoverWidth > window.innerWidth - margin) {
        left = window.innerWidth - popoverWidth - margin;
    }

    const spaceBelow =
        typeof window !== 'undefined' ? window.innerHeight - rect.bottom - margin : 300;
    const top =
        spaceBelow < popoverHeight && rect.top > popoverHeight + margin
            ? rect.top - popoverHeight - 8
            : rect.bottom + 8;

    const clampedTop = Math.max(
        margin,
        typeof window !== 'undefined'
            ? Math.min(top, window.innerHeight - popoverHeight - margin)
            : top,
    );
    return { top: clampedTop, left };
}

const ACCENT_STRIPE_CLASSES = [
    'bg-slate-600',
    'bg-theme-primary',
    'bg-theme-success',
] as const;

export function BalanceSummaryCards({
    isLoading,
    balances,
    voucherCountsByStandard,
    balanceViewMode,
    onViewModeChange,
    onProtectedNavigate,
    onNavigate,
}: BalanceSummaryCardsProps) {
    const { t } = useTranslation();
    const { formatUnit } = useStandardUnits();
    const [activeInfoPopover, setActiveInfoPopover] = useState<string | null>(null);
    const [popoverAnchorRect, setPopoverAnchorRect] = useState<DOMRect | null>(null);
    const [showAllBalances, setShowAllBalances] = useState(false);
    const popoverRef = useRef<HTMLDivElement | null>(null);

    const balanceCardKey = (b: AggregatedBalance) =>
        `${b.standardUuid}:${b.displayCurrency}:${b.isTestVoucher ? 'test' : 'real'}`;

    const sortedBalances = [...balances].sort((a, b) => {
        if (a.isTestVoucher !== b.isTestVoucher) return a.isTestVoucher ? 1 : -1;
        return (
            a.displayStandardName.localeCompare(b.displayStandardName) ||
            a.displayCurrency.localeCompare(b.displayCurrency) ||
            a.standardUuid.localeCompare(b.standardUuid)
        );
    });
    const COMPACT_THRESHOLD = 4;
    const isCompact = sortedBalances.length >= COMPACT_THRESHOLD;
    const visibleBalances =
        isCompact && !showAllBalances ? sortedBalances.slice(0, COMPACT_THRESHOLD) : sortedBalances;

    useEffect(() => {
        if (!activeInfoPopover) return;
        const closePopover = () => {
            setActiveInfoPopover(null);
            setPopoverAnchorRect(null);
        };
        const handlePointerDown = (e: MouseEvent | TouchEvent) => {
            if ((e.target as Element)?.closest?.('[data-popover-trigger]')) return;
            if (popoverRef.current && !popoverRef.current.contains(e.target as Node)) {
                closePopover();
            }
        };
        const handleKeyDown = (e: KeyboardEvent) => {
            if (e.key === 'Escape') {
                closePopover();
            }
        };

        window.addEventListener('scroll', closePopover, true);
        window.addEventListener('resize', closePopover);
        document.addEventListener('pointerdown', handlePointerDown);
        document.addEventListener('keydown', handleKeyDown);
        return () => {
            window.removeEventListener('scroll', closePopover, true);
            window.removeEventListener('resize', closePopover);
            document.removeEventListener('pointerdown', handlePointerDown);
            document.removeEventListener('keydown', handleKeyDown);
        };
    }, [activeInfoPopover]);

    const activeBalance =
        activeInfoPopover && typeof document !== 'undefined'
            ? balances.find((b) => balanceCardKey(b) === activeInfoPopover)
            : null;
    const popoverPos =
        activeBalance && popoverAnchorRect
            ? calculatePopoverPosition(popoverAnchorRect, popoverRef.current)
            : null;

    return (
        <>
            <section data-testid="dashboard-balances-section">
                <div className="flex flex-wrap items-center justify-between gap-2 mb-3 px-1">
                    <h2 className="text-xs font-black text-theme-light uppercase tracking-[0.2em]">
                        {t('dashboard.yourBalances')}
                    </h2>
                    <div className="flex items-center bg-white/60 p-0.5 rounded-xl border border-theme-subtle/70 text-xs shadow-inner-soft">
                        <button
                            type="button"
                            aria-pressed={balanceViewMode === 'spendable'}
                            onClick={() => onViewModeChange('spendable')}
                            className={`px-3 py-1 rounded-lg font-bold transition-all text-[11px] cursor-pointer ${
                                balanceViewMode === 'spendable'
                                    ? 'bg-white text-theme-secondary shadow-sm'
                                    : 'text-theme-light hover:text-theme-secondary'
                            }`}
                        >
                            {t('dashboard.modeSpendable')}
                        </button>
                        <button
                            type="button"
                            aria-pressed={balanceViewMode === 'net'}
                            onClick={() => onViewModeChange('net')}
                            className={`px-3 py-1 rounded-lg font-bold transition-all text-[11px] cursor-pointer ${
                                balanceViewMode === 'net'
                                    ? 'bg-white text-theme-secondary shadow-sm'
                                    : 'text-theme-light hover:text-theme-secondary'
                            }`}
                        >
                            {t('dashboard.modeNet')}
                        </button>
                    </div>
                </div>

                {isLoading ? (
                    <div className="grid grid-cols-1 sm:grid-cols-2 gap-3.5">
                        {[1, 2].map((i) => (
                            <div
                                key={i}
                                className="h-[100px] bg-white/50 animate-pulse rounded-3xl border border-theme-subtle/50"
                            />
                        ))}
                    </div>
                ) : balances.length === 0 ? (
                    <Card
                        variant="none"
                        className="border-2 border-dashed border-theme-subtle bg-white/30 p-8 rounded-3xl flex flex-col items-center justify-center text-center space-y-4"
                        data-testid="dashboard-empty-balances"
                    >
                        <div className="max-w-md mx-auto space-y-2">
                            <h3 className="text-base font-bold text-theme-primary">
                                {t('dashboard.noVouchersTitle', 'Noch keine Gutscheine')}
                            </h3>
                            <p className="text-sm text-theme-secondary leading-relaxed">
                                {t(
                                    'dashboard.emptyBalanceExplanation',
                                    'Gutscheine sind Versprechen von Menschen – z. B. eine Stunde Hilfe. Erstelle deinen ersten oder lass dir einen schicken.',
                                )}
                            </p>
                            <div className="pt-2 flex justify-center">
                                <InfoHint topic="voucherBasics" />
                            </div>
                        </div>
                        <div className="flex flex-wrap justify-center gap-3 pt-2">
                            <Button
                                onClick={() =>
                                    onProtectedNavigate({
                                        view: 'create_voucher',
                                        previousView: { view: 'logged_in' },
                                    })
                                }
                                className="gap-2 shadow-sm"
                                size="sm"
                                data-testid="empty-balance-create-btn"
                            >
                                <Plus size={16} />
                                <span>{t('voucher.create')}</span>
                            </Button>
                            <Button
                                onClick={() => onNavigate({ view: 'receive_bundle' })}
                                className="gap-2 shadow-sm"
                                variant="secondary"
                                size="sm"
                                data-testid="empty-balance-receive-btn"
                            >
                                <ArrowDownLeft size={16} />
                                <span>{t('transfer.receive')}</span>
                            </Button>
                        </div>
                    </Card>
                ) : (
                    <div
                        className={`grid gap-3.5 ${
                            isCompact
                                ? 'grid-cols-1 sm:grid-cols-2 lg:grid-cols-3'
                                : 'grid-cols-1 sm:grid-cols-2'
                        }`}
                    >
                        {visibleBalances.map((balance, idx) => {
                            const cardKey = balanceCardKey(balance);
                            const count = voucherCountsByStandard[cardKey] ?? 0;
                            const isTest = balance.isTestVoucher;
                            const stripeClass = isTest
                                ? 'bg-amber-500'
                                : ACCENT_STRIPE_CLASSES[idx % ACCENT_STRIPE_CLASSES.length];
                            const rawAmount =
                                balanceViewMode === 'net'
                                    ? (balance.netBalance || balance.totalAmount)
                                    : balance.totalAmount;
                            const isNegativeNet =
                                balanceViewMode === 'net' && parseFloat(rawAmount) < 0;
                            const isPopoverOpen = activeInfoPopover === cardKey;

                            return (
                                <Card
                                    key={cardKey}
                                    variant={isTest ? 'none' : 'default'}
                                    padding="none"
                                    className={`relative overflow-hidden p-4 pl-5 flex flex-col justify-start gap-2 group ${
                                        isTest
                                            ? 'bg-white shadow-premium border border-dashed border-amber-300'
                                            : ''
                                    }`}
                                    hover
                                    onClick={() =>
                                        onNavigate({
                                            view: 'wallet',
                                            initialStandardFilter: balance.displayStandardName,
                                            initialStatusFilter: 'active',
                                        })
                                    }
                                >
                                    <div
                                        aria-hidden="true"
                                        className={`absolute inset-y-0 left-0 w-1.5 ${stripeClass}`}
                                    />

                                    <div className="flex items-center justify-between gap-2 min-w-0">
                                        <h3 className="text-xs font-black text-theme-secondary uppercase tracking-[0.08em] truncate min-w-0">
                                            {balance.displayStandardName}
                                        </h3>
                                        <div className="flex items-center gap-1.5 shrink-0">
                                            <div className="px-2 py-0.5 bg-bg-app rounded-lg border border-theme-subtle text-[11px] font-bold text-theme-light whitespace-nowrap">
                                                {count === 1
                                                    ? t('dashboard.vouchersCountSingle', { count: 1 })
                                                    : t('dashboard.vouchersCount', { count })}
                                            </div>
                                            <button
                                                type="button"
                                                data-popover-trigger={cardKey}
                                                aria-expanded={isPopoverOpen}
                                                onClick={(e) => {
                                                    e.stopPropagation();
                                                    const rect = e.currentTarget.getBoundingClientRect();
                                                    if (isPopoverOpen) {
                                                        setActiveInfoPopover(null);
                                                        setPopoverAnchorRect(null);
                                                    } else {
                                                        setActiveInfoPopover(cardKey);
                                                        setPopoverAnchorRect(rect);
                                                    }
                                                }}
                                                className="p-2 -m-1 rounded-full text-theme-light hover:text-theme-secondary hover:bg-bg-app transition-colors cursor-pointer"
                                                aria-label={t('dashboard.balanceDetailsTooltip')}
                                            >
                                                <Info size={15} />
                                            </button>
                                            <ChevronRight
                                                size={16}
                                                aria-hidden="true"
                                                className="text-theme-light group-hover:text-theme-secondary group-hover:translate-x-0.5 transition-all shrink-0"
                                            />
                                        </div>
                                    </div>

                                    <div className="flex flex-col items-start min-w-0">
                                        <div className="flex flex-wrap items-baseline gap-x-2 max-w-full min-w-0">
                                            <span
                                                className={`text-2xl sm:text-3xl font-black tracking-tight tabular-nums max-w-full truncate ${
                                                    isNegativeNet
                                                        ? 'text-rose-700'
                                                        : 'text-theme-secondary'
                                                }`}
                                            >
                                                {balanceViewMode === 'net'
                                                    ? formatSignedNetBalance(rawAmount)
                                                    : formatAmount(balance.totalAmount)}
                                            </span>
                                            <span className="text-sm font-medium text-theme-light truncate max-w-full">
                                                {formatUnit(balance.displayCurrency, rawAmount, {
                                                    standardUuid: balance.standardUuid,
                                                    standardName: balance.standardName,
                                                    isTestVoucher: balance.isTestVoucher,
                                                })}
                                            </span>
                                        </div>
                                        {balanceViewMode === 'net' &&
                                            balance.ownAvailableAmount &&
                                            parseFloat(balance.ownAvailableAmount) > 0 && (
                                                <span className="text-xs font-medium text-theme-light mt-0.5">
                                                    {t('dashboard.ownFrameAvailable', {
                                                        amount: formatAmount(balance.ownAvailableAmount),
                                                    })}
                                                </span>
                                            )}
                                    </div>
                                </Card>
                            );
                        })}

                        {sortedBalances.length > COMPACT_THRESHOLD && (
                            <div className="col-span-full flex justify-center">
                                <button
                                    type="button"
                                    data-testid="toggle-all-balances-btn"
                                    onClick={() => {
                                        setActiveInfoPopover(null);
                                        setPopoverAnchorRect(null);
                                        setShowAllBalances((prev) => !prev);
                                    }}
                                    className="text-xs font-bold text-theme-primary hover:underline cursor-pointer px-3 py-1.5"
                                >
                                    {showAllBalances
                                        ? t('common.showLess', 'Weniger anzeigen')
                                        : t('common.showAllCount', {
                                              count: sortedBalances.length,
                                              defaultValue: `Alle anzeigen (${sortedBalances.length})`,
                                          })}
                                </button>
                            </div>
                        )}
                    </div>
                )}
            </section>

            {activeBalance &&
                popoverPos &&
                createPortal(
                    <div
                        ref={popoverRef}
                        style={{ top: `${popoverPos.top}px`, left: `${popoverPos.left}px` }}
                        onClick={(e) => e.stopPropagation()}
                        className="fixed z-[9999] w-64 p-3 bg-slate-900/95 backdrop-blur-md text-white rounded-2xl shadow-2xl border border-white/20 text-xs space-y-2 pointer-events-auto animate-in fade-in zoom-in-95 duration-150"
                    >
                        <div className="font-bold border-b border-white/10 pb-1 text-white/90">
                            {t('dashboard.balanceBreakdownTitle')}
                        </div>
                        <div className="flex justify-between items-center text-white/80">
                            <span>{t('dashboard.breakdownReceived')}:</span>
                            <span className="font-mono font-bold text-emerald-400">
                                +{formatAmount(activeBalance.receivedAmount || activeBalance.totalAmount)}
                            </span>
                        </div>
                        <div className="flex justify-between items-center text-white/80">
                            <span>{t('dashboard.breakdownOwnAvailable')}:</span>
                            <span className="font-mono font-bold text-sky-400">
                                +{formatAmount(activeBalance.ownAvailableAmount || '0')}
                            </span>
                        </div>
                        <div className="flex justify-between items-center text-white/80">
                            <span>{t('dashboard.breakdownOwnCirculating')}:</span>
                            <span className="font-mono font-bold text-amber-400">
                                -{formatAmount(activeBalance.ownCirculatingAmount || '0')}
                            </span>
                        </div>
                        <div className="border-t border-white/10 pt-1 flex justify-between items-center font-bold">
                            <span className="text-white/90">{t('dashboard.breakdownNet')}:</span>
                            <span
                                className={`font-mono ${
                                    parseFloat(activeBalance.netBalance || '0') < 0
                                        ? 'text-rose-400'
                                        : 'text-emerald-400'
                                }`}
                            >
                                {formatSignedNetBalance(
                                    activeBalance.netBalance || activeBalance.totalAmount,
                                )}
                            </span>
                        </div>
                    </div>,
                    document.body,
                )}
        </>
    );
}
