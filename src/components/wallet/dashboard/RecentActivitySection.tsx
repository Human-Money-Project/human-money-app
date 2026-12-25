// src/components/wallet/dashboard/RecentActivitySection.tsx
import React, { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import {
    Plus,
    ArrowUpRight,
    ArrowDownLeft,
    CheckCircle2,
    Clock,
    AlertCircle,
} from 'lucide-react';
import { Card } from '../../ui/Card';
import { formatDateTime, formatSummary } from '../../../utils/format';
import { useStandardUnits } from '../../../hooks/useStandardUnits';
import {
    formatRecentActivityTimestamp,
    getWalletEventPresentation,
    type DashboardActivityItem,
    type WalletEventKind,
} from '../../../utils/walletEvents';
import type { useNavigation } from '../../../context/NavigationContext';

type NavigateFn = ReturnType<typeof useNavigation>['navigate'];

const ICON_BY_KIND: Record<WalletEventKind, React.ElementType> = {
    created: Plus,
    sent: ArrowUpRight,
    received: ArrowDownLeft,
    quarantined: AlertCircle,
    activated: CheckCircle2,
    voided: AlertCircle,
    expired: Clock,
    unknown: AlertCircle,
};

const ONE_HOUR_MS = 60 * 60_000;

interface RecentActivitySectionProps {
    recentActivities: DashboardActivityItem[];
    resolveIdentity: (did?: string | null, providedName?: string | null) => string;
    onNavigate: NavigateFn;
}

export function RecentActivitySection({
    recentActivities,
    resolveIdentity,
    onNavigate,
}: RecentActivitySectionProps) {
    const { t } = useTranslation();
    const { formatUnit } = useStandardUnits();
    const [, setClockTick] = useState(0);
    const nowMs = Date.now();

    const hasSubHourActivity = recentActivities.some((item) => {
        const ms = new Date(item.timestamp).getTime();
        if (Number.isNaN(ms)) return false;
        const diff = nowMs - ms;
        return diff >= 0 && diff < ONE_HOUR_MS;
    });

    useEffect(() => {
        if (!hasSubHourActivity) return;
        const timer = window.setInterval(() => {
            setClockTick((tick) => tick + 1);
        }, 60_000);
        return () => window.clearInterval(timer);
    }, [hasSubHourActivity]);

    return (
        <section>
            <div className="flex items-center justify-between mb-6 px-2">
                <h2 className="text-xs font-black text-theme-light uppercase tracking-[0.2em]">
                    {t('dashboard.recentActivity')}
                </h2>
                <button
                    onClick={() => onNavigate({ view: 'transaction_history' })}
                    className="text-[10px] font-black text-theme-accent uppercase tracking-widest hover:underline"
                >
                    {t('dashboard.historyLink')}
                </button>
            </div>

            <div className="space-y-3">
                {recentActivities.length > 0 ? (
                    recentActivities.map((item) => {
                        const relativeTime = formatRecentActivityTimestamp(item.timestamp, t, nowMs);
                        const fullDateTitle = formatDateTime(item.timestamp);

                        if (item.kind === 'transaction') {
                            const { record } = item;
                            const isSent = record.direction === 'sent';
                            const Icon = isSent ? ArrowUpRight : ArrowDownLeft;
                            const counterpartyName = isSent
                                ? resolveIdentity(record.recipientId, null)
                                : resolveIdentity(record.senderId, record.senderProfileName);
                            const label = isSent
                                ? t('dashboard.eventSent', { name: counterpartyName })
                                : t('dashboard.eventReceived', { name: counterpartyName });
                            const amountText = `${isSent ? '-' : '+'}${formatSummary(
                                record.summableAmounts,
                                record.countableItems,
                                formatUnit,
                            )}`;

                            return (
                                <Card
                                    key={item.id}
                                    variant="default"
                                    className="p-4 flex items-center justify-between gap-3 group"
                                    hover
                                    data-testid={`recent-activity-tx-${record.id}`}
                                    onClick={() =>
                                        onNavigate({
                                            view: 'transaction_history',
                                            initialExpandedId: record.id,
                                        })
                                    }
                                >
                                    <div className="flex items-center gap-4 flex-1 min-w-0">
                                        <div
                                            className={`p-3 rounded-2xl transition-transform group-hover:scale-110 shrink-0 ${
                                                isSent
                                                    ? 'bg-rose-50 text-rose-600'
                                                    : 'bg-emerald-50 text-emerald-600'
                                            }`}
                                        >
                                            <Icon size={20} />
                                        </div>
                                        <div className="min-w-0">
                                            <p className="font-bold text-sm text-theme-secondary truncate">
                                                {label}
                                            </p>
                                            <p
                                                className={`text-xs font-bold tracking-tight mt-0.5 ${
                                                    isSent ? 'text-slate-700' : 'text-emerald-600'
                                                }`}
                                            >
                                                {amountText}
                                            </p>
                                            {record.notes && record.notes.trim() !== '' && (
                                                <p className="text-[11px] text-theme-light/80 italic truncate mt-0.5">
                                                    &quot;{record.notes.trim()}&quot;
                                                </p>
                                            )}
                                        </div>
                                    </div>
                                    <div className="text-right shrink-0">
                                        <span
                                            title={fullDateTitle}
                                            className="text-[10px] font-bold text-theme-placeholder tracking-wide"
                                        >
                                            {relativeTime}
                                        </span>
                                    </div>
                                </Card>
                            );
                        }

                        const { event } = item;
                        const presentation = getWalletEventPresentation(
                            event,
                            'dashboard',
                            t,
                            resolveIdentity,
                            formatUnit,
                        );
                        const Icon = ICON_BY_KIND[presentation.kind];
                        return (
                            <Card
                                key={item.id}
                                variant="default"
                                className="p-4 flex items-center justify-between gap-3 group"
                                hover
                                data-testid={`recent-activity-ev-${event.eventId}`}
                                onClick={() => {
                                    if (presentation.isTransfer) {
                                        onNavigate({ view: 'transaction_history' });
                                    } else {
                                        onNavigate({
                                            view: 'voucher_details',
                                            voucherId: event.localInstanceId,
                                            previousView: { view: 'logged_in' },
                                        });
                                    }
                                }}
                            >
                                <div className="flex items-center gap-4 flex-1 min-w-0">
                                    <div
                                        className={`p-3 rounded-2xl ${presentation.bgColor} ${presentation.color} transition-transform group-hover:scale-110 shrink-0`}
                                    >
                                        <Icon size={20} />
                                    </div>
                                    <div className="min-w-0">
                                        <p className="font-bold text-sm text-theme-secondary truncate">
                                            {presentation.label}
                                        </p>
                                        <p className="text-[10px] font-bold text-theme-light uppercase tracking-widest mt-0.5">
                                            {presentation.amountDisplay}
                                        </p>
                                    </div>
                                </div>
                                <div className="text-right shrink-0">
                                    <span
                                        title={fullDateTitle}
                                        className="text-[10px] font-bold text-theme-placeholder tracking-wide"
                                    >
                                        {relativeTime}
                                    </span>
                                </div>
                            </Card>
                        );
                    })
                ) : (
                    <div className="text-center py-8 px-6">
                        <Card
                            variant="none"
                            className="border-2 border-dashed border-theme-subtle p-8"
                        >
                            <p className="text-sm font-bold uppercase tracking-widest text-theme-placeholder">
                                {t('dashboard.noRecentActivity')}
                            </p>
                        </Card>
                    </div>
                )}
            </div>
        </section>
    );
}
