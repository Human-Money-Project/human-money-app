// src/components/transfer/HistoryFilterBar.tsx
import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Calendar, ChevronDown, Filter, RotateCcw } from 'lucide-react';
import { SearchFilterBar } from '../ui/SearchFilterBar';
import { formatAmount } from '../../utils/format';
import { useStandardUnits } from '../../hooks/useStandardUnits';
import type { TransactionHistorySummary } from '../../utils/walletEvents';

export type DirectionFilter = 'all' | 'received' | 'sent';
export type PeriodFilter =
    | 'all'
    | 'last30Days'
    | 'last3Months'
    | 'last6Months'
    | 'thisYear'
    | 'custom';

interface HistoryFilterBarProps {
    searchQuery: string;
    onSearchChange: (value: string) => void;
    directionFilter: DirectionFilter;
    onDirectionChange: (value: DirectionFilter) => void;
    currencyFilter: string;
    onCurrencyChange: (value: string) => void;
    periodFilter: PeriodFilter;
    onPeriodChange: (value: PeriodFilter) => void;
    customFrom: string;
    onCustomFromChange: (value: string) => void;
    customTo: string;
    onCustomToChange: (value: string) => void;
    isInvalidDateRange: boolean;
    onResetFilters: () => void;
    availableCurrencies: string[];
    summaryData: TransactionHistorySummary;
}

export function HistoryFilterBar({
    searchQuery,
    onSearchChange,
    directionFilter,
    onDirectionChange,
    currencyFilter,
    onCurrencyChange,
    periodFilter,
    onPeriodChange,
    customFrom,
    onCustomFromChange,
    customTo,
    onCustomToChange,
    isInvalidDateRange,
    onResetFilters,
    availableCurrencies,
    summaryData,
}: HistoryFilterBarProps) {
    const { t } = useTranslation();
    const { formatUnit } = useStandardUnits();
    const [isFiltersExpanded, setIsFiltersExpanded] = useState(false);

    const hasActivePeriod =
        periodFilter === 'custom'
            ? Boolean(customFrom || customTo)
            : periodFilter !== 'all';

    const activeFilterCount =
        (directionFilter !== 'all' ? 1 : 0) +
        (currencyFilter !== 'all' ? 1 : 0) +
        (hasActivePeriod ? 1 : 0);

    const hasAnyResettableFilter =
        Boolean(searchQuery) ||
        activeFilterCount > 0 ||
        periodFilter !== 'all' ||
        Boolean(customFrom) ||
        Boolean(customTo);

    return (
        <div className="space-y-2">
            <div className="bg-white/70 backdrop-blur-md border border-theme-subtle rounded-2xl p-2.5 sm:p-3 shadow-sm">
                <div className="flex flex-col sm:flex-row sm:items-center gap-2">
                    <div className="flex-1 min-w-0">
                        <SearchFilterBar
                            value={searchQuery}
                            onChange={onSearchChange}
                            placeholder={t('history.searchPlaceholder')}
                            inputClassName="py-2 bg-bg-app/50 rounded-xl font-medium"
                        />
                    </div>

                    <button
                        type="button"
                        onClick={() => setIsFiltersExpanded((prev) => !prev)}
                        aria-expanded={isFiltersExpanded}
                        aria-controls="history-filters-content"
                        data-testid="history-filters-toggle"
                        className={`inline-flex items-center justify-center gap-2 px-3.5 py-2 rounded-xl border text-xs font-bold transition-all cursor-pointer shrink-0 ${
                            isFiltersExpanded || activeFilterCount > 0
                                ? 'bg-theme-primary text-white border-theme-primary shadow-sm'
                                : 'bg-white/80 text-theme-secondary border-theme-subtle/60 hover:bg-white'
                        }`}
                    >
                        <Filter size={14} className="shrink-0" />
                        <span>{t('voucher.filter.filters')}</span>
                        {activeFilterCount > 0 && (
                            <span
                                data-testid="history-filters-badge"
                                className="text-[10px] px-1.5 py-0.2 rounded-full font-bold bg-white text-theme-primary"
                            >
                                {activeFilterCount}
                            </span>
                        )}
                        <ChevronDown
                            size={14}
                            className={`transition-transform duration-200 shrink-0 ${
                                isFiltersExpanded ? 'rotate-180' : ''
                            }`}
                        />
                    </button>
                </div>

                {isFiltersExpanded && (
                    <div
                        id="history-filters-content"
                        data-testid="history-filters-content"
                        className="mt-2.5 pt-2.5 border-t border-theme-subtle/50 space-y-2.5 text-xs"
                    >
                        <div className="flex flex-wrap items-center justify-between gap-2.5">
                            <div className="flex items-center gap-1 bg-bg-app p-1 rounded-xl border border-theme-subtle/60">
                                <button
                                    type="button"
                                    aria-pressed={directionFilter === 'all'}
                                    onClick={() => onDirectionChange('all')}
                                    className={`px-2.5 py-1 rounded-lg font-bold transition-all cursor-pointer ${
                                        directionFilter === 'all'
                                            ? 'bg-white text-theme-secondary shadow-xs'
                                            : 'text-theme-light hover:text-theme-secondary'
                                    }`}
                                >
                                    {t('history.filterAllDirections')}
                                </button>
                                <button
                                    type="button"
                                    aria-pressed={directionFilter === 'received'}
                                    onClick={() => onDirectionChange('received')}
                                    className={`px-2.5 py-1 rounded-lg font-bold transition-all cursor-pointer ${
                                        directionFilter === 'received'
                                            ? 'bg-emerald-500 text-white shadow-xs'
                                            : 'text-emerald-600 hover:text-emerald-700'
                                    }`}
                                >
                                    {t('history.filterInbound')}
                                </button>
                                <button
                                    type="button"
                                    aria-pressed={directionFilter === 'sent'}
                                    onClick={() => onDirectionChange('sent')}
                                    className={`px-2.5 py-1 rounded-lg font-bold transition-all cursor-pointer ${
                                        directionFilter === 'sent'
                                            ? 'bg-slate-700 text-white shadow-xs'
                                            : 'text-theme-light hover:text-theme-secondary'
                                    }`}
                                >
                                    {t('history.filterOutbound')}
                                </button>
                            </div>

                            <div className="flex flex-wrap items-center gap-2">
                                {availableCurrencies.length > 1 && (
                                    <div className="flex items-center gap-1.5 bg-bg-app px-2.5 py-1.5 rounded-xl border border-theme-subtle/60 text-xs">
                                        <Filter size={12} className="text-theme-light shrink-0" />
                                        <select
                                            aria-label={t('history.filterAllCurrencies')}
                                            value={currencyFilter}
                                            onChange={(e) => onCurrencyChange(e.target.value)}
                                            className="bg-transparent font-bold text-theme-secondary focus:outline-none cursor-pointer pr-1"
                                        >
                                            <option value="all">
                                                {t('history.filterAllCurrencies')}
                                            </option>
                                            {availableCurrencies.map((c) => (
                                                <option key={c} value={c}>
                                                    {c}
                                                </option>
                                            ))}
                                        </select>
                                    </div>
                                )}

                                <div className="flex items-center gap-1.5 bg-bg-app px-2.5 py-1.5 rounded-xl border border-theme-subtle/60">
                                    <Calendar size={12} className="text-theme-light shrink-0" />
                                    <select
                                        aria-label={t('history.periodLabel', 'Zeitraum')}
                                        data-testid="history-period-select"
                                        value={periodFilter}
                                        onChange={(e) =>
                                            onPeriodChange(e.target.value as PeriodFilter)
                                        }
                                        className="bg-transparent font-bold text-theme-secondary focus:outline-none cursor-pointer pr-1"
                                    >
                                        <option value="all">{t('history.periodAll')}</option>
                                        <option value="last30Days">
                                            {t('history.periodLast30Days')}
                                        </option>
                                        <option value="last3Months">
                                            {t('history.periodLast3Months')}
                                        </option>
                                        <option value="last6Months">
                                            {t('history.periodLast6Months')}
                                        </option>
                                        <option value="thisYear">
                                            {t('history.periodThisYear')}
                                        </option>
                                        <option value="custom">
                                            {t('history.periodCustom')}
                                        </option>
                                    </select>
                                </div>
                            </div>
                        </div>

                        {periodFilter === 'custom' && (
                            <div
                                className="flex flex-wrap items-end gap-2.5 pt-1"
                                data-testid="history-custom-range"
                            >
                                <label className="flex flex-col gap-1 text-[11px] font-semibold text-theme-light">
                                    <span>{t('history.periodFrom', 'Von')}</span>
                                    <input
                                        type="date"
                                        data-testid="history-date-from"
                                        value={customFrom}
                                        max={customTo || undefined}
                                        onChange={(e) => onCustomFromChange(e.target.value)}
                                        className="rounded-xl border border-theme-subtle/60 bg-bg-app px-2.5 py-1 text-xs font-medium text-theme-secondary focus:outline-none focus:border-theme-primary"
                                    />
                                </label>
                                <label className="flex flex-col gap-1 text-[11px] font-semibold text-theme-light">
                                    <span>{t('history.periodTo', 'Bis')}</span>
                                    <input
                                        type="date"
                                        data-testid="history-date-to"
                                        value={customTo}
                                        min={customFrom || undefined}
                                        onChange={(e) => onCustomToChange(e.target.value)}
                                        className="rounded-xl border border-theme-subtle/60 bg-bg-app px-2.5 py-1 text-xs font-medium text-theme-secondary focus:outline-none focus:border-theme-primary"
                                    />
                                </label>
                                {isInvalidDateRange && (
                                    <p
                                        role="alert"
                                        data-testid="history-invalid-date-range"
                                        className="text-[11px] font-medium text-rose-600 pb-1"
                                    >
                                        {t(
                                            'history.periodInvalidRange',
                                            'Das Enddatum darf nicht vor dem Startdatum liegen.',
                                        )}
                                    </p>
                                )}
                            </div>
                        )}

                        {hasAnyResettableFilter && (
                            <div className="flex justify-end pt-1 border-t border-theme-subtle/40">
                                <button
                                    type="button"
                                    data-testid="history-filters-reset"
                                    onClick={onResetFilters}
                                    className="inline-flex items-center gap-1.5 text-[11px] font-bold text-theme-light hover:text-theme-primary transition-colors cursor-pointer"
                                >
                                    <RotateCcw size={12} />
                                    <span>{t('history.resetFilters', 'Filter zurücksetzen')}</span>
                                </button>
                            </div>
                        )}
                    </div>
                )}
            </div>

            <div className="flex flex-wrap items-center justify-between gap-2 px-3 py-2 bg-white/50 backdrop-blur-sm border border-theme-subtle/60 rounded-xl text-xs text-theme-secondary shadow-xs">
                <div className="flex items-center gap-2 font-medium">
                    <span className="font-bold text-theme-primary">
                        {t('history.summaryBookings', { count: summaryData.totalBookings })}
                    </span>
                </div>

                <div className="flex flex-wrap items-center gap-3 font-mono">
                    {currencyFilter !== 'all' ? (
                        <>
                            <span className="text-emerald-600 font-bold">
                                +{formatAmount(summaryData.inboundSums[currencyFilter] || 0)}{' '}
                                {formatUnit(currencyFilter, summaryData.inboundSums[currencyFilter] || 0)}
                            </span>
                            <span className="text-theme-light opacity-40">|</span>
                            <span className="text-slate-700 font-bold">
                                -{formatAmount(summaryData.outboundSums[currencyFilter] || 0)}{' '}
                                {formatUnit(currencyFilter, summaryData.outboundSums[currencyFilter] || 0)}
                            </span>
                        </>
                    ) : summaryData.summaryUnits.length > 0 ? (
                        <div className="flex flex-wrap items-center gap-3">
                            {summaryData.summaryUnits.map((unit) => {
                                const inVal = summaryData.inboundSums[unit] || 0;
                                const outVal = summaryData.outboundSums[unit] || 0;
                                const unitAmount = Math.abs(inVal) + Math.abs(outVal);
                                return (
                                    <span
                                        key={unit}
                                        className="text-[11px] font-semibold text-theme-light"
                                    >
                                        <span className="text-emerald-600 font-bold">
                                            +{formatAmount(inVal)}
                                        </span>
                                        {' / '}
                                        <span className="text-slate-700 font-bold">
                                            -{formatAmount(outVal)}
                                        </span>{' '}
                                        {formatUnit(unit, unitAmount)}
                                    </span>
                                );
                            })}
                        </div>
                    ) : null}
                </div>
            </div>
        </div>
    );
}
