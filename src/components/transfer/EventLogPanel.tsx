// src/components/transfer/EventLogPanel.tsx
import { useTranslation } from 'react-i18next';
import { History } from 'lucide-react';
import { formatDateTime } from '../../utils/format';
import { getWalletEventPresentation } from '../../utils/walletEvents';
import { useStandardUnits } from '../../hooks/useStandardUnits';
import { AlertBanner } from '../ui/AlertBanner';
import { Button } from '../ui/Button';
import { HISTORY_EVENT_ICONS } from './TransactionDetailsModal';
import type { WalletEvent } from '../../types';
import type { useNavigation } from '../../context/NavigationContext';

type NavigateFn = ReturnType<typeof useNavigation>['navigate'];

interface EventLogPanelProps {
    events: WalletEvent[];
    showTransfers: boolean;
    onToggleShowTransfers: (next: boolean) => void;
    eventsError: string;
    hasMoreEvents: boolean;
    isLoadingMoreEvents: boolean;
    loadMoreError: string;
    onLoadMore: () => void;
    resolveIdentity: (did?: string | null, providedName?: string | null) => string;
    onNavigate: NavigateFn;
}

export function EventLogPanel({
    events,
    showTransfers,
    onToggleShowTransfers,
    eventsError,
    hasMoreEvents,
    isLoadingMoreEvents,
    loadMoreError,
    onLoadMore,
    resolveIdentity,
    onNavigate,
}: EventLogPanelProps) {
    const { t } = useTranslation();
    const { formatUnit } = useStandardUnits();

    return (
        <div data-testid="history-event-log-panel" className="space-y-3">
            <div className="flex items-center justify-end">
                <label className="inline-flex items-center gap-2 text-xs font-medium text-theme-secondary cursor-pointer select-none px-2 py-1 rounded-lg hover:bg-white/60 transition-colors">
                    <input
                        type="checkbox"
                        data-testid="history-event-log-show-transfers"
                        checked={showTransfers}
                        onChange={(e) => onToggleShowTransfers(e.target.checked)}
                        className="h-3.5 w-3.5 rounded border-theme-subtle text-theme-primary focus:ring-theme-primary/40 cursor-pointer"
                    />
                    <span>{t('history.eventLogShowTransfers')}</span>
                </label>
            </div>

            {eventsError && (
                <AlertBanner variant="error" data-testid="history-event-log-error">
                    {eventsError}
                </AlertBanner>
            )}

            {events.length > 0 ? (
                <div data-testid="history-event-log-content" className="space-y-2">
                    {events.map((ev) => {
                        const pres = getWalletEventPresentation(
                            ev,
                            'history',
                            t,
                            resolveIdentity,
                            formatUnit,
                        );
                        const Icon = HISTORY_EVENT_ICONS[pres.kind];
                        const rowContent = (
                            <>
                                <div className="flex items-center gap-3 min-w-0">
                                    <div
                                        className={`flex items-center justify-center h-9 w-9 rounded-xl shrink-0 ${pres.bgColor} ${pres.color}`}
                                    >
                                        <Icon size={17} />
                                    </div>
                                    <div className="min-w-0">
                                        <p className="text-xs font-bold text-theme-secondary truncate">
                                            {pres.label}
                                        </p>
                                        <div className="flex items-center gap-2 mt-0.5 text-[10px] font-mono text-theme-light">
                                            <span>#{ev.localInstanceId.slice(0, 8)}</span>
                                            {pres.amountDisplay && (
                                                <span className="font-bold text-theme-accent">
                                                    {pres.amountDisplay}
                                                </span>
                                            )}
                                        </div>
                                    </div>
                                </div>
                                <span className="text-[11px] font-medium text-theme-light shrink-0">
                                    {formatDateTime(ev.timestamp)}
                                </span>
                            </>
                        );
                        if (pres.isTransfer) {
                            return (
                                <div
                                    key={ev.eventId}
                                    data-testid="history-event-log-row"
                                    className="w-full text-left p-3 rounded-xl border border-theme-subtle/70 bg-white flex items-center justify-between gap-3"
                                >
                                    {rowContent}
                                </div>
                            );
                        }
                        return (
                            <button
                                key={ev.eventId}
                                type="button"
                                data-testid="history-event-log-row"
                                onClick={() =>
                                    onNavigate({
                                        view: 'voucher_details',
                                        voucherId: ev.localInstanceId,
                                        previousView: {
                                            view: 'transaction_history',
                                            initialTab: 'events',
                                        },
                                    })
                                }
                                className="w-full text-left p-3 rounded-xl border border-theme-subtle/70 bg-white flex items-center justify-between gap-3 transition-colors hover:border-theme-primary/40 hover:bg-bg-app/30 cursor-pointer"
                            >
                                {rowContent}
                            </button>
                        );
                    })}
                </div>
            ) : (
                !eventsError && (
                    <div
                        data-testid="history-event-log-empty"
                        className="text-center py-12 px-6 bg-white/40 backdrop-blur-sm border border-dashed border-theme-subtle rounded-3xl space-y-3"
                    >
                        <div className="inline-flex items-center justify-center h-12 w-12 rounded-full bg-theme-subtle/20 text-theme-light">
                            <History size={24} />
                        </div>
                        <p className="text-xs text-theme-light">
                            {hasMoreEvents
                                ? t('history.eventLogEmptyWithMore')
                                : t('history.eventLogEmpty')}
                        </p>
                    </div>
                )
            )}

            {loadMoreError && (
                <AlertBanner variant="error" data-testid="history-event-log-load-more-error">
                    {loadMoreError}
                </AlertBanner>
            )}

            {hasMoreEvents && (
                <div className="pt-1 flex justify-center">
                    <Button
                        variant="outline"
                        size="sm"
                        data-testid="history-event-log-load-more"
                        disabled={isLoadingMoreEvents}
                        onClick={onLoadMore}
                    >
                        {t('history.eventLogLoadMore')}
                    </Button>
                </div>
            )}
        </div>
    );
}
