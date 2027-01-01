// src/components/transfer/TransactionDetailsModal.tsx
import React from 'react';
import { useTranslation } from 'react-i18next';
import {
    User,
    Download,
    Layers,
    Info,
    CheckCircle2,
    UserPlus,
    RefreshCw,
    UploadCloud,
    PlusCircle,
    ArrowUpRight,
    ArrowDownLeft,
    ShieldAlert,
    XCircle,
    Clock,
    History,
} from 'lucide-react';
import { Button } from '../ui/Button';
import { Advanced } from '../ui/Advanced';
import { Disclosure } from '../ui/Disclosure';
import { TechId } from '../ui/TechId';
import { formatAmount, formatDateTime, getDecimalFractionLength } from '../../utils/format';
import { useStandardUnits } from '../../hooks/useStandardUnits';
import {
    getWalletEventPresentation,
    matchEventsForTransactionRecord,
    type WalletEventKind,
} from '../../utils/walletEvents';
import type {
    FrontendPendingOutgoingPayment,
    TransactionRecord,
    WalletEvent,
} from '../../types';

export const HISTORY_EVENT_ICONS: Record<WalletEventKind, React.ElementType> = {
    created: PlusCircle,
    sent: ArrowUpRight,
    received: ArrowDownLeft,
    quarantined: ShieldAlert,
    activated: CheckCircle2,
    voided: XCircle,
    expired: Clock,
    unknown: Info,
};

interface TransactionDetailsModalProps {
    record: TransactionRecord;
    events: WalletEvent[];
    isUnacknowledged?: boolean;
    pendingOutgoing?: FrontendPendingOutgoingPayment;
    isConfirmingOffline?: boolean;
    offlineConfirmFeedback?: string;
    onConfirmOfflineReceived?: (bundleId: string) => void;
    isSavingBundle: boolean;
    bundleFeedback?: string;
    isRedepositing: boolean;
    canRedeposit?: boolean;
    redepositFeedback?: string;
    canSaveAsContact: boolean;
    counterpartyDid: string;
    resolveIdentity: (did?: string | null, providedName?: string | null) => string;
    onSaveBundle: (record: TransactionRecord) => void;
    onRedeposit: (bundleId: string) => void;
    onOpenContactDialog: (data: { did: string; name?: string }) => void;
    onOpenVoucher?: (localInstanceId: string) => void;
}

export function TransactionDetailsModal({
    record,
    events,
    isUnacknowledged = false,
    pendingOutgoing,
    isConfirmingOffline = false,
    offlineConfirmFeedback,
    onConfirmOfflineReceived,
    isSavingBundle,
    bundleFeedback,
    isRedepositing,
    canRedeposit = true,
    redepositFeedback,
    canSaveAsContact,
    counterpartyDid,
    resolveIdentity,
    onSaveBundle,
    onRedeposit,
    onOpenContactDialog,
    onOpenVoucher,
}: TransactionDetailsModalProps) {
    const { t } = useTranslation();
    const { formatUnit } = useStandardUnits();
    const isSent = record.direction === 'sent';
    const matchingEvents = matchEventsForTransactionRecord(record, events);
    const isQuarantined =
        !isSent && matchingEvents.some((ev) => ev.eventType === 'voucherQuarantined');

    return (
        <div className="px-5 pb-5 pt-3 border-t border-theme-subtle/60 bg-bg-app/30 animate-in slide-in-from-top-1 duration-150 space-y-4">
            {record.notes && (
                <div className="p-3 bg-white border border-theme-subtle rounded-xl text-xs">
                    <p className="text-[10px] font-bold text-theme-light uppercase tracking-wider mb-1">
                        {t('history.notes')}
                    </p>
                    <p className="text-theme-secondary whitespace-pre-wrap break-words leading-relaxed">
                        {record.notes}
                    </p>
                </div>
            )}

            <div className="flex flex-col md:flex-row gap-4">
                {(canSaveAsContact || counterpartyDid) && (
                    <Advanced
                        fallback={
                            canSaveAsContact && counterpartyDid ? (
                                <div className="flex-1 min-w-0 space-y-3" onClick={(e) => e.stopPropagation()}>
                                    <div className="p-3 bg-white border border-theme-subtle rounded-xl flex flex-wrap items-center justify-between gap-2">
                                        <span className="text-xs font-bold text-theme-secondary flex items-center gap-1.5 min-w-0 flex-1">
                                            <User size={13} className="text-theme-light shrink-0" />
                                            <span className="truncate">
                                                {resolveIdentity(counterpartyDid, isSent ? null : record.senderProfileName)}
                                            </span>
                                        </span>
                                        <button
                                            type="button"
                                            onClick={(e) => {
                                                e.stopPropagation();
                                                onOpenContactDialog({
                                                    did: counterpartyDid,
                                                    name: isSent ? undefined : record.senderProfileName,
                                                });
                                            }}
                                            className="text-xs font-bold text-theme-primary hover:text-theme-accent transition-colors flex items-center gap-1 shrink-0"
                                        >
                                            <UserPlus size={12} />
                                            <span className="text-[10px]">
                                                {t('history.saveAsContact')}
                                            </span>
                                        </button>
                                    </div>
                                </div>
                            ) : null
                        }
                    >
                        {counterpartyDid ? (
                            <div className="flex-1 min-w-0 space-y-3" onClick={(e) => e.stopPropagation()}>
                                <div className="p-2.5 bg-white border border-theme-subtle rounded-xl space-y-1">
                                    <div className="flex flex-wrap items-center justify-between gap-2">
                                        <p className="text-[10px] font-bold text-theme-light uppercase tracking-wider flex items-center gap-1">
                                            <User size={12} />{' '}
                                            {isSent ? t('history.recipientDid') : t('history.senderDid')}
                                        </p>
                                        {canSaveAsContact && (
                                            <button
                                                type="button"
                                                onClick={(e) => {
                                                    e.stopPropagation();
                                                    onOpenContactDialog({
                                                        did: counterpartyDid,
                                                        name: isSent ? undefined : record.senderProfileName,
                                                    });
                                                }}
                                                className="text-xs font-bold text-theme-primary hover:text-theme-accent transition-colors flex items-center gap-1"
                                            >
                                                <UserPlus size={12} />
                                                <span className="text-[10px]">
                                                    {t('history.saveAsContact')}
                                                </span>
                                            </button>
                                        )}
                                    </div>
                                    <TechId value={counterpartyDid} kind="did" compact />
                                </div>
                            </div>
                        ) : null}
                    </Advanced>
                )}

                <div className="flex-1 min-w-0 flex flex-col justify-between space-y-3">
                    {isQuarantined ? (
                        <div
                            data-testid="tx-status-box"
                            className="p-3.5 bg-rose-50/80 border border-rose-200 rounded-xl"
                        >
                            <p className="text-[10px] font-bold text-rose-800 uppercase tracking-wider mb-1">
                                {t('history.txStatus')}
                            </p>
                            <div className="flex items-center gap-2 text-rose-900">
                                <ShieldAlert size={16} className="text-rose-600 shrink-0" />
                                <span className="text-xs font-bold leading-tight">
                                    {t('history.statusQuarantined')}
                                </span>
                            </div>
                        </div>
                    ) : isSent && record.acknowledgedAt != null ? (
                        <div
                            data-testid="tx-status-box"
                            className="p-3.5 bg-emerald-50/70 border border-emerald-200/80 rounded-xl"
                        >
                            <p className="text-[10px] font-bold text-emerald-800 uppercase tracking-wider mb-1">
                                {t('history.txStatus')}
                            </p>
                            <div className="flex items-center gap-2 text-emerald-900">
                                <CheckCircle2 size={16} className="text-emerald-600 shrink-0" />
                                <span className="text-xs font-bold leading-tight">
                                    {t('history.statusSentAcknowledged')}
                                </span>
                            </div>
                            <p
                                data-testid="acknowledged-payment-detail"
                                className="text-[11px] font-semibold text-emerald-800 mt-1.5"
                            >
                                ✓{' '}
                                {t('history.postAcknowledgedAt', {
                                    date: formatDateTime(
                                        new Date(record.acknowledgedAt * 1000).toISOString(),
                                    ),
                                })}
                            </p>
                        </div>
                    ) : isSent && record.manualReceivedConfirmedAt != null ? (
                        <div
                            data-testid="tx-status-box"
                            className="p-3.5 bg-slate-50 border border-slate-200 rounded-xl space-y-1.5"
                        >
                            <p className="text-[10px] font-bold text-slate-600 uppercase tracking-wider">
                                {t('history.txStatus')}
                            </p>
                            <div className="flex items-center gap-2 text-slate-800">
                                <CheckCircle2 size={16} className="text-slate-600 shrink-0" />
                                <span className="text-xs font-bold leading-tight">
                                    {t('history.manualConfirmedAt', {
                                        date: formatDateTime(
                                            new Date(
                                                record.manualReceivedConfirmedAt * 1000,
                                            ).toISOString(),
                                        ),
                                    })}
                                </span>
                            </div>
                            <p
                                data-testid="manual-confirmed-payment-detail"
                                className="text-[11px] text-slate-600 leading-snug"
                            >
                                {t('history.manualConfirmedHint')}
                            </p>
                        </div>
                    ) : isSent &&
                      (pendingOutgoing?.needsOfflineCheck || pendingOutgoing?.isExpiringSoon) ? (
                        <div
                            data-testid="tx-status-box"
                            className="p-3.5 bg-amber-50/80 border border-amber-200 rounded-xl space-y-2"
                        >
                            <p className="text-[10px] font-bold text-amber-800 uppercase tracking-wider">
                                {t('history.txStatus')}
                            </p>
                            <div className="flex items-center gap-2 text-amber-950">
                                <Clock size={16} className="text-amber-600 shrink-0" />
                                <span className="text-xs font-bold leading-tight">
                                    {pendingOutgoing.isExpiringSoon
                                        ? t('history.expiringSoonTitle')
                                        : t('history.offlineCheckTitle')}
                                </span>
                            </div>
                            <p className="text-[11px] text-amber-900 leading-snug">
                                {pendingOutgoing.isExpiringSoon
                                    ? t('history.expiringSoonBody', {
                                          date: formatDateTime(
                                              new Date(
                                                  pendingOutgoing.expiresAt * 1000,
                                              ).toISOString(),
                                          ),
                                      })
                                    : t('history.offlineCheckBody')}
                            </p>
                            <div className="flex flex-wrap gap-2 pt-0.5">
                                {record.bundleData && record.bundleData.length > 0 && (
                                    <Button
                                        size="sm"
                                        variant="secondary"
                                        className="gap-1.5 rounded-xl text-xs"
                                        onClick={(e) => {
                                            e.stopPropagation();
                                            onSaveBundle(record);
                                        }}
                                        disabled={isSavingBundle}
                                        data-testid="history-share-file-button"
                                    >
                                        <Download size={12} />
                                        {t('history.shareAsFileBtn')}
                                    </Button>
                                )}
                                {record.bundleId && onConfirmOfflineReceived && (
                                    <Button
                                        size="sm"
                                        variant="outline"
                                        className="gap-1.5 rounded-xl text-xs border-amber-300 text-amber-950 hover:bg-amber-100"
                                        onClick={(e) => {
                                            e.stopPropagation();
                                            if (record.bundleId) {
                                                onConfirmOfflineReceived(record.bundleId);
                                            }
                                        }}
                                        disabled={isConfirmingOffline}
                                        data-testid="history-confirm-offline-received-button"
                                    >
                                        <CheckCircle2 size={12} />
                                        {t('history.confirmOfflineReceivedBtn')}
                                    </Button>
                                )}
                            </div>
                            <p className="text-[10px] text-amber-800/90 leading-snug">
                                {t('history.confirmOfflineReceivedNote')}
                            </p>
                            {offlineConfirmFeedback && (
                                <p className="text-[10px] font-bold text-rose-700">
                                    {offlineConfirmFeedback}
                                </p>
                            )}
                        </div>
                    ) : isSent && isUnacknowledged ? (
                        <div
                            data-testid="tx-status-box"
                            className="p-3.5 bg-amber-50/80 border border-amber-200 rounded-xl"
                        >
                            <p className="text-[10px] font-bold text-amber-800 uppercase tracking-wider mb-1">
                                {t('history.txStatus')}
                            </p>
                            <div className="flex items-center gap-2 text-amber-950">
                                <Clock size={16} className="text-amber-600 shrink-0" />
                                <span className="text-xs font-bold leading-tight">
                                    {t('history.statusWaitingPickup')}
                                </span>
                            </div>
                        </div>
                    ) : isSent ? (
                        <div
                            data-testid="tx-status-box"
                            className="p-3.5 bg-slate-50 border border-slate-200 rounded-xl"
                        >
                            <p className="text-[10px] font-bold text-slate-600 uppercase tracking-wider mb-1">
                                {t('history.txStatus')}
                            </p>
                            <div className="flex items-center gap-2 text-slate-800">
                                <Info size={16} className="text-slate-500 shrink-0" />
                                <span className="text-xs font-bold leading-tight">
                                    {t('history.statusSentNoAck', {
                                        date: formatDateTime(record.timestamp),
                                    })}
                                </span>
                            </div>
                        </div>
                    ) : (
                        <div
                            data-testid="tx-status-box"
                            className="p-3.5 bg-emerald-50/70 border border-emerald-200/80 rounded-xl"
                        >
                            <p className="text-[10px] font-bold text-emerald-800 uppercase tracking-wider mb-1">
                                {t('history.txStatus')}
                            </p>
                            <div className="flex items-center gap-2 text-emerald-900">
                                <CheckCircle2 size={16} className="text-emerald-600 shrink-0" />
                                <span className="text-xs font-bold leading-tight">
                                    {t('history.statusReceivedVerified')}
                                </span>
                            </div>
                        </div>
                    )}

                    {isSent && record.bundleData && record.bundleData.length > 0 && (
                        <div className="pt-2 space-y-2">
                            <Button
                                size="sm"
                                variant="secondary"
                                className="w-full gap-2 rounded-xl text-xs"
                                onClick={(e) => {
                                    e.stopPropagation();
                                    onSaveBundle(record);
                                }}
                                disabled={isSavingBundle}
                            >
                                <Download size={14} />
                                {isSavingBundle ? t('history.saving') : t('history.export')}
                            </Button>
                            {bundleFeedback && (
                                <span className="block text-center text-[10px] font-bold text-emerald-600 mt-1 animate-pulse">
                                    {bundleFeedback}
                                </span>
                            )}

                            {record.bundleId && record.acknowledgedAt == null && canRedeposit && (
                                <div>
                                    <Button
                                        size="sm"
                                        variant="outline"
                                        className="w-full gap-1.5 rounded-xl text-xs border-amber-200 text-amber-900 hover:bg-amber-50"
                                        onClick={(e) => {
                                            e.stopPropagation();
                                            if (record.bundleId) onRedeposit(record.bundleId);
                                        }}
                                        disabled={isRedepositing}
                                        data-testid="history-redeposit-button"
                                    >
                                        {isRedepositing ? (
                                            <RefreshCw size={12} className="animate-spin" />
                                        ) : (
                                            <UploadCloud size={12} />
                                        )}
                                        {isRedepositing
                                            ? t('transfer.depositing')
                                            : t('history.redepositButton')}
                                    </Button>
                                    {redepositFeedback && (
                                        <span className="block text-center text-[10px] font-bold text-amber-700 mt-1">
                                            {redepositFeedback}
                                        </span>
                                    )}
                                </div>
                            )}
                        </div>
                    )}
                </div>
            </div>

            {record.involvedSourcesDetails && record.involvedSourcesDetails.length > 0 && (
                <div className="pt-2 space-y-2">
                    <p className="text-[10px] font-bold text-theme-light uppercase tracking-wider flex items-center gap-1.5">
                        <Layers size={12} />{' '}
                        {t('history.involvedAssets', {
                            count: record.involvedSourcesDetails.length,
                        })}
                    </p>
                    <div className="overflow-x-auto border border-theme-subtle rounded-xl bg-white shadow-xs">
                        <table className="w-full text-xs text-left">
                            <thead className="bg-bg-app border-b border-theme-subtle">
                                <tr>
                                    <th className="px-2.5 sm:px-3.5 py-2 font-bold text-theme-light uppercase text-[10px] tracking-wider">
                                        {t('history.assetStandard')}
                                    </th>
                                    <th className="px-2.5 sm:px-3.5 py-2 font-bold text-theme-light uppercase text-[10px] tracking-wider text-right">
                                        {t('history.value')}
                                    </th>
                                    <Advanced>
                                        <th className="px-2.5 sm:px-3.5 py-2 font-bold text-theme-light uppercase text-[10px] tracking-wider">
                                            {t('history.localId')}
                                        </th>
                                    </Advanced>
                                </tr>
                            </thead>
                            <tbody className="divide-y divide-theme-subtle/50">
                                {record.involvedSourcesDetails.map((detail, idx) => {
                                    const canOpen = Boolean(onOpenVoucher && detail.localInstanceId);
                                    const handleOpen = () => {
                                        if (canOpen) {
                                            onOpenVoucher?.(detail.localInstanceId);
                                        }
                                    };
                                    return (
                                        <tr
                                            key={detail.localInstanceId || idx}
                                            data-testid={canOpen ? `tx-detail-voucher-row-${detail.localInstanceId}` : undefined}
                                            role={canOpen ? 'button' : undefined}
                                            tabIndex={canOpen ? 0 : undefined}
                                            onClick={(e) => {
                                                if (!canOpen) return;
                                                e.stopPropagation();
                                                handleOpen();
                                            }}
                                            onKeyDown={(e) => {
                                                if (!canOpen) return;
                                                if (e.key === 'Enter' || e.key === ' ') {
                                                    e.preventDefault();
                                                    e.stopPropagation();
                                                    handleOpen();
                                                }
                                            }}
                                            className={`transition-colors ${
                                                canOpen
                                                    ? 'hover:bg-theme-primary/5 cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-theme-primary/40'
                                                    : 'hover:bg-bg-app/40'
                                            }`}
                                        >
                                            <td className="px-2.5 sm:px-3.5 py-2 font-bold text-theme-secondary">
                                                {detail.standardName}
                                            </td>
                                            <td className="px-2.5 sm:px-3.5 py-2 font-mono font-bold text-theme-primary text-right whitespace-nowrap">
                                                {formatAmount(detail.amount, getDecimalFractionLength(detail.amount, false))}{' '}
                                                {formatUnit(detail.displayCurrency, detail.amount, {
                                                    standardName: detail.standardName,
                                                    isTestVoucher: detail.isTestVoucher,
                                                })}
                                            </td>
                                            <Advanced>
                                                <td
                                                    className="px-2.5 sm:px-3.5 py-2 font-mono text-theme-light opacity-60 text-[11px] whitespace-nowrap"
                                                    title={detail.localInstanceId}
                                                >
                                                    {detail.localInstanceId.slice(0, 10)}...
                                                </td>
                                            </Advanced>
                                        </tr>
                                    );
                                })}
                            </tbody>
                        </table>
                    </div>
                </div>
            )}

            {matchingEvents.length > 0 && (
                <Advanced>
                    <div className="pt-2" onClick={(e) => e.stopPropagation()}>
                        <Disclosure
                            toggleTestId="tx-event-log-toggle"
                            contentTestId="tx-event-log-content"
                            icon={<History size={13} className="text-theme-light" />}
                            title={
                                <span className="text-[11px] font-bold text-theme-secondary">
                                    {t('history.txEventsToggle', { count: matchingEvents.length })}
                                </span>
                            }
                            className="border border-theme-subtle rounded-xl bg-white overflow-hidden"
                            buttonClassName="w-full flex items-center justify-between gap-2 px-3.5 py-2.5 text-left hover:bg-bg-app/40 transition-colors cursor-pointer"
                            contentClassName="px-3.5 pb-3 pt-1 border-t border-theme-subtle/50 space-y-2"
                        >
                            {matchingEvents.map((ev) => {
                                const pres = getWalletEventPresentation(
                                    ev,
                                    'history',
                                    t,
                                    resolveIdentity,
                                    formatUnit,
                                );
                                const Icon = HISTORY_EVENT_ICONS[pres.kind];
                                return (
                                    <div
                                        key={ev.eventId}
                                        className="flex items-center justify-between gap-3 py-1.5 text-xs"
                                    >
                                        <div className="flex items-center gap-2.5 min-w-0">
                                            <span
                                                className={`inline-flex items-center justify-center h-6 w-6 rounded-lg shrink-0 ${pres.bgColor} ${pres.color}`}
                                            >
                                                <Icon size={13} />
                                            </span>
                                            <div className="min-w-0">
                                                <p className="font-semibold text-theme-secondary truncate">
                                                    {pres.label}
                                                </p>
                                                <div className="flex items-center gap-2 text-[10px] font-mono text-theme-light">
                                                    <span>#{ev.localInstanceId.slice(0, 8)}</span>
                                                    {pres.amountDisplay && (
                                                        <span className="font-bold text-theme-accent">
                                                            {pres.amountDisplay}
                                                        </span>
                                                    )}
                                                </div>
                                            </div>
                                        </div>
                                        <span className="text-[10px] text-theme-light shrink-0">
                                            {formatDateTime(ev.timestamp)}
                                        </span>
                                    </div>
                                );
                            })}
                        </Disclosure>
                    </div>
                </Advanced>
            )}
        </div>
    );
}
