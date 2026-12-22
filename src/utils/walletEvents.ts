// src/utils/walletEvents.ts
import type { TransactionRecord, WalletEvent } from '../types';
import {
    formatAmount,
    formatScaledBigInt,
    getDecimalFractionLength,
    parseDecimalToScaledBigInt,
    sumExactDecimalStrings,
} from './format';
import { truncateUserId } from './userIdHelper';

export type WalletEventKind =
    | 'created'
    | 'sent'
    | 'received'
    | 'quarantined'
    | 'activated'
    | 'voided'
    | 'expired'
    | 'unknown';

export type WalletEventDirection = 'in' | 'out' | 'neutral';

export type TranslateFn = (key: string, params?: Record<string, unknown>) => string;
export type ResolveIdentityFn = (did?: string | null, providedName?: string | null) => string;

export interface WalletEventPresentation {
    kind: WalletEventKind;
    direction: WalletEventDirection;
    isTransfer: boolean;
    label: string;
    color: string;
    bgColor: string;
    amountDisplay: string;
}

export interface WalletEventDateGroup {
    dateKey: string;
    events: WalletEvent[];
}

export interface CurrencyFlowSummary {
    inbound: number;
    outbound: number;
    net: number;
}

export interface TransactionHistorySummary {
    totalBookings: number;
    inboundSums: Record<string, number>;
    outboundSums: Record<string, number>;
    summaryUnits: string[];
}

export type DashboardActivityItem =
    | {
          kind: 'transaction';
          id: string;
          timestamp: string;
          record: TransactionRecord;
      }
    | {
          kind: 'event';
          id: string;
          timestamp: string;
          event: WalletEvent;
      };

const EVENT_TYPE_TO_KIND: Record<string, WalletEventKind> = {
    voucherCreated: 'created',
    transferSent: 'sent',
    transferReceived: 'received',
    voucherQuarantined: 'quarantined',
    voucherActivated: 'activated',
    voucherVoided: 'voided',
    voucherExpired: 'expired',
};

const EVENT_STYLE_BY_KIND: Record<WalletEventKind, { color: string; bgColor: string }> = {
    created: { color: 'text-blue-600', bgColor: 'bg-blue-50' },
    sent: { color: 'text-rose-600', bgColor: 'bg-rose-50' },
    received: { color: 'text-emerald-600', bgColor: 'bg-emerald-50' },
    quarantined: { color: 'text-amber-600', bgColor: 'bg-amber-50' },
    activated: { color: 'text-emerald-600', bgColor: 'bg-emerald-50' },
    voided: { color: 'text-gray-600', bgColor: 'bg-gray-50' },
    expired: { color: 'text-orange-600', bgColor: 'bg-orange-50' },
    unknown: { color: 'text-gray-600', bgColor: 'bg-gray-50' },
};

export function normalizeWalletEventKind(eventType: WalletEvent['eventType']): WalletEventKind {
    if (typeof eventType === 'string' && Object.prototype.hasOwnProperty.call(EVENT_TYPE_TO_KIND, eventType)) {
        return EVENT_TYPE_TO_KIND[eventType];
    }
    return 'unknown';
}

export function getWalletEventDirection(event: WalletEvent): WalletEventDirection {
    const kind = normalizeWalletEventKind(event.eventType);
    if (kind === 'received' || kind === 'created' || kind === 'activated') return 'in';
    if (kind === 'sent' || kind === 'voided' || kind === 'expired') return 'out';
    return 'neutral';
}

export function isTransferWalletEvent(event: WalletEvent): boolean {
    const kind = normalizeWalletEventKind(event.eventType);
    return kind === 'sent' || kind === 'received';
}

export function resolveEventCounterpartyLabel(
    event: WalletEvent,
    resolveIdentity?: ResolveIdentityFn,
): string {
    const { counterpartyId, counterpartyName } = event.bffData;
    if (resolveIdentity) {
        return resolveIdentity(counterpartyId, counterpartyName);
    }
    if (
        counterpartyName &&
        counterpartyName.trim() !== '' &&
        counterpartyName.toLowerCase() !== 'anonymous'
    ) {
        return counterpartyName;
    }
    if (counterpartyId) {
        return truncateUserId(counterpartyId);
    }
    return 'Unknown';
}

export type FormatUnitFn = (
    displayCurrency: string,
    amount: string | number | null | undefined,
    opts?: { standardUuid?: string | null; standardName?: string | null; isTestVoucher?: boolean },
) => string;

export function formatWalletEventAmount(event: WalletEvent, formatUnit?: FormatUnitFn): string {
    const { amount, displayCurrency, isTestVoucher } = event.bffData;
    if (!displayCurrency) return '';
    const trimmed = String(amount ?? '').trim();
    const resolvedUnit = formatUnit
        ? formatUnit(displayCurrency, trimmed || amount, { isTestVoucher })
        : displayCurrency;
    if (!trimmed) return resolvedUnit;
    const decimals = Math.min(18, getDecimalFractionLength(trimmed));
    return `${formatAmount(trimmed, decimals)} ${resolvedUnit}`;
}

/**
 * Formats a WalletEvent into display metadata (label, direction, Tailwind palette, amount text)
 * for either the Dashboard or Transaction History views.
 */
export function getWalletEventPresentation(
    event: WalletEvent,
    context: 'dashboard' | 'history',
    translate: TranslateFn,
    resolveIdentity?: ResolveIdentityFn,
    formatUnit?: FormatUnitFn,
): WalletEventPresentation {
    const kind = normalizeWalletEventKind(event.eventType);
    const direction = getWalletEventDirection(event);
    const { color, bgColor } = EVENT_STYLE_BY_KIND[kind];
    const counterparty = resolveEventCounterpartyLabel(event, resolveIdentity);
    const amountDisplay = formatWalletEventAmount(event, formatUnit);

    let label: string;
    if (context === 'dashboard') {
        switch (kind) {
            case 'created':
                label = translate('dashboard.eventVoucherCreated');
                break;
            case 'sent':
                label = translate('dashboard.eventSent', { name: counterparty });
                break;
            case 'received':
                label = translate('dashboard.eventReceived', { name: counterparty });
                break;
            case 'quarantined':
                label = translate('dashboard.eventVoucherQuarantined');
                break;
            case 'activated':
                label = translate('dashboard.eventVoucherActivated');
                break;
            case 'voided':
                label = translate('dashboard.eventVoucherVoided');
                break;
            case 'expired':
                label = translate('dashboard.eventVoucherExpired');
                break;
            default:
                label = translate('dashboard.eventUnknown');
        }
    } else {
        switch (kind) {
            case 'created':
                label = translate('history.eventCreated');
                break;
            case 'sent':
                label = translate('history.eventSent', { recipient: counterparty });
                break;
            case 'received':
                label = translate('history.eventReceived', { sender: counterparty });
                break;
            case 'quarantined':
                label = translate('history.eventQuarantine');
                break;
            case 'activated':
                label = translate('history.eventActivated');
                break;
            case 'voided':
                label = translate('history.eventVoided');
                break;
            case 'expired':
                label = translate('history.eventExpired');
                break;
            default:
                label = translate('history.eventDefault');
        }
    }

    return {
        kind,
        direction,
        isTransfer: kind === 'sent' || kind === 'received',
        label,
        color,
        bgColor,
        amountDisplay,
    };
}

/**
 * Groups wallet events by UTC calendar day (YYYY-MM-DD), ordered newest day first.
 */
export function groupWalletEventsByDate(events: WalletEvent[]): WalletEventDateGroup[] {
    const sorted = [...events].sort(
        (a, b) => new Date(b.timestamp).getTime() - new Date(a.timestamp).getTime(),
    );
    const groups = new Map<string, WalletEvent[]>();

    for (const ev of sorted) {
        const parsed = new Date(ev.timestamp);
        const dateKey = Number.isNaN(parsed.getTime())
            ? 'unknown'
            : parsed.toISOString().slice(0, 10);
        const existing = groups.get(dateKey);
        if (existing) {
            existing.push(ev);
        } else {
            groups.set(dateKey, [ev]);
        }
    }

    return Array.from(groups.entries()).map(([dateKey, groupEvents]) => ({
        dateKey,
        events: groupEvents,
    }));
}

/**
 * Merges aggregated `TransactionRecord` entries with voucher lifecycle `WalletEvent` entries
 * for the Dashboard "Recent Activity" list.
 *
 * Strictly suppresses ONLY `transferSent` / `transferReceived` events that are already covered
 * by a `TransactionRecord`; non-transfer lifecycle events (e.g. `voucherCreated`,
 * `voucherActivated`, `voucherQuarantined`, `voucherExpired`, `voucherVoided`) are NEVER
 * suppressed even if they happen on the same voucher within 60 seconds of a transfer.
 */
export function buildRecentDashboardActivities(
    transactions: TransactionRecord[],
    events: WalletEvent[],
    limit: number = 5,
): DashboardActivityItem[] {
    if (limit <= 0) return [];

    const txItems: DashboardActivityItem[] = transactions.map((record) => ({
        kind: 'transaction',
        id: `tx:${record.id}`,
        timestamp: record.timestamp,
        record,
    }));

    const transferEvents: WalletEvent[] = [];
    const lifecycleEvents: WalletEvent[] = [];
    for (const ev of events) {
        if (isTransferWalletEvent(ev)) {
            transferEvents.push(ev);
        } else {
            lifecycleEvents.push(ev);
        }
    }

    const coveredTransferEventIds = new Set<string>();
    for (const record of transactions) {
        const matched = matchEventsForTransactionRecord(record, transferEvents);
        for (const ev of matched) {
            coveredTransferEventIds.add(ev.eventId);
        }
    }

    const eventItems: DashboardActivityItem[] = [];
    for (const ev of lifecycleEvents) {
        eventItems.push({
            kind: 'event',
            id: `ev:${ev.eventId}`,
            timestamp: ev.timestamp,
            event: ev,
        });
    }
    for (const ev of transferEvents) {
        if (!coveredTransferEventIds.has(ev.eventId)) {
            eventItems.push({
                kind: 'event',
                id: `ev:${ev.eventId}`,
                timestamp: ev.timestamp,
                event: ev,
            });
        }
    }

    const parseMs = (iso: string): number => {
        const ms = new Date(iso).getTime();
        return Number.isNaN(ms) ? 0 : ms;
    };

    const combined = [...txItems, ...eventItems];
    combined.sort((a, b) => {
        const diff = parseMs(b.timestamp) - parseMs(a.timestamp);
        if (diff !== 0) return diff;
        return b.id.localeCompare(a.id);
    });
    return combined.slice(0, limit);
}

function isSameLocalCalendarDay(a: Date, b: Date): boolean {
    return (
        a.getFullYear() === b.getFullYear() &&
        a.getMonth() === b.getMonth() &&
        a.getDate() === b.getDate()
    );
}

/**
 * Formats an activity timestamp into adaptive human-friendly local time buckets:
 * 1. `< 1 min` -> "Just now"
 * 2. `1–59 min` -> "X min ago" (also handles midnight crossing cleanly)
 * 3. Same local day -> "Today, HH:MM"
 * 4. Yesterday (local) -> "Yesterday, HH:MM"
 * 5. Same local year -> short month & day (e.g. "Dec 12")
 * 6. Different year -> short month, day & year (e.g. "Dec 12, 2025")
 */
export function formatRecentActivityTimestamp(
    isoString: string,
    translate: TranslateFn,
    nowMs: number = Date.now(),
): string {
    const d = new Date(isoString);
    if (Number.isNaN(d.getTime())) return '';

    const diffMs = nowMs - d.getTime();
    if (diffMs >= 0 && diffMs < 60_000) {
        return translate('dashboard.timeJustNow');
    }
    if (diffMs >= 60_000 && diffMs < 60 * 60_000) {
        return translate('dashboard.timeMinutesAgo', {
            count: Math.floor(diffMs / 60_000),
        });
    }

    const now = new Date(nowMs);
    const time = d.toLocaleTimeString(undefined, {
        hour: '2-digit',
        minute: '2-digit',
    });

    if (isSameLocalCalendarDay(d, now)) {
        return translate('dashboard.timeTodayAt', { time });
    }

    const yesterday = new Date(now.getFullYear(), now.getMonth(), now.getDate() - 1);
    if (isSameLocalCalendarDay(d, yesterday)) {
        return translate('dashboard.timeYesterdayAt', { time });
    }

    if (d.getFullYear() === now.getFullYear()) {
        return d.toLocaleDateString(undefined, {
            month: 'short',
            day: 'numeric',
        });
    }

    return d.toLocaleDateString(undefined, {
        year: 'numeric',
        month: 'short',
        day: 'numeric',
    });
}

/**
 * Aggregates transfer inbound/outbound/net totals per currency across a list of wallet events.
 */
export function summarizeWalletEventAmounts(
    events: WalletEvent[],
): Record<string, CurrencyFlowSummary> {
    const grouped: Record<string, { inbound: string[]; outbound: string[] }> = {};

    for (const ev of events) {
        const kind = normalizeWalletEventKind(ev.eventType);
        if (kind !== 'sent' && kind !== 'received') continue;
        const unit = ev.bffData.displayCurrency;
        const amt = String(ev.bffData.amount ?? '').trim();
        if (!unit || parseDecimalToScaledBigInt(amt, getDecimalFractionLength(amt, false)) === null) {
            continue;
        }

        if (!grouped[unit]) {
            grouped[unit] = { inbound: [], outbound: [] };
        }
        if (kind === 'received') {
            grouped[unit].inbound.push(amt);
        } else {
            grouped[unit].outbound.push(amt);
        }
    }

    const totals: Record<string, CurrencyFlowSummary> = {};
    for (const [unit, { inbound, outbound }] of Object.entries(grouped)) {
        const all = [...inbound, ...outbound];
        const scale = Math.max(0, ...all.map((a) => getDecimalFractionLength(a, false)));
        let inboundScaled = 0n;
        for (const a of inbound) {
            inboundScaled += parseDecimalToScaledBigInt(a, scale) ?? 0n;
        }
        let outboundScaled = 0n;
        for (const a of outbound) {
            outboundScaled += parseDecimalToScaledBigInt(a, scale) ?? 0n;
        }
        const netScaled = inboundScaled - outboundScaled;
        totals[unit] = {
            inbound: Number(formatScaledBigInt(inboundScaled, scale)),
            outbound: Number(formatScaledBigInt(outboundScaled, scale)),
            net: Number(formatScaledBigInt(netScaled, scale)),
        };
    }

    return totals;
}

/**
 * Finds cryptographic wallet events matching a transaction history record by
 * voucher instance ID or same-direction 60-second timestamp proximity.
 */
export function matchEventsForTransactionRecord(
    record: TransactionRecord,
    events: WalletEvent[],
): WalletEvent[] {
    const recordMs = new Date(record.timestamp).getTime();
    return events.filter((ev) => {
        if (record.involvedVouchers?.includes(ev.localInstanceId)) return true;
        if (record.involvedVouchers?.includes(ev.voucherId)) return true;
        if (record.involvedSourcesDetails?.some((d) => d.localInstanceId === ev.localInstanceId)) {
            return true;
        }
        const matchesDirection =
            (record.direction === 'sent' && ev.eventType === 'transferSent') ||
            (record.direction === 'received' && ev.eventType === 'transferReceived');
        if (matchesDirection && !Number.isNaN(recordMs)) {
            const evMs = new Date(ev.timestamp).getTime();
            if (!Number.isNaN(evMs) && Math.abs(evMs - recordMs) <= 60_000) return true;
        }
        return false;
    });
}

/**
 * Computes per-currency inbound/outbound totals for a filtered TransactionRecord list.
 */
export function summarizeTransactionHistory(
    records: TransactionRecord[],
): TransactionHistorySummary {
    const inboundGrouped: Record<string, string[]> = {};
    const outboundGrouped: Record<string, string[]> = {};

    for (const record of records) {
        const targetMap = record.direction === 'sent' ? outboundGrouped : inboundGrouped;
        if (record.summableAmounts) {
            for (const [unit, amountStr] of Object.entries(record.summableAmounts)) {
                const raw = String(amountStr ?? '').trim();
                if (parseDecimalToScaledBigInt(raw, getDecimalFractionLength(raw, false)) !== null) {
                    if (!targetMap[unit]) targetMap[unit] = [];
                    targetMap[unit].push(raw);
                }
            }
        }
    }

    const inboundSums: Record<string, number> = {};
    for (const [unit, amounts] of Object.entries(inboundGrouped)) {
        inboundSums[unit] = sumExactDecimalStrings(amounts).number;
    }

    const outboundSums: Record<string, number> = {};
    for (const [unit, amounts] of Object.entries(outboundGrouped)) {
        outboundSums[unit] = sumExactDecimalStrings(amounts).number;
    }

    const summaryUnits = Array.from(
        new Set([...Object.keys(inboundSums), ...Object.keys(outboundSums)]),
    ).sort();

    return {
        totalBookings: records.length,
        inboundSums,
        outboundSums,
        summaryUnits,
    };
}

export function formatSignedNetBalance(amountStr?: string): string {
    if (!amountStr) return '0.00';
    const trimmed = amountStr.trim();
    const num = parseFloat(trimmed);
    if (Number.isNaN(num)) return amountStr;
    if (num === 0) return '0.00';
    const decimals = Math.min(18, Math.max(2, getDecimalFractionLength(trimmed, true)));
    const formatted = formatAmount(Math.abs(num), decimals);
    return num > 0 ? `+${formatted}` : `-${formatted}`;
}

export const VOUCHER_EXPIRING_SOON_DAYS = 180;
export const DEFAULT_EXPIRY_WARNING_SNOOZE_DAYS = 30;
export const EXPIRY_WARNING_DAY_OPTIONS = [0, 30, 60, 90, 180, 365] as const;
export const EXPIRY_WARNING_SNOOZE_DAY_OPTIONS = [7, 14, 30, 60, 90] as const;
const DAY_MS = 24 * 60 * 60 * 1000;
const DAY_SEC = 86_400;

/**
 * Returns true if the voucher has a valid expiry strictly in the future and
 * within `thresholdDays` (default 180 days) from `referenceTimeMs`.
 * Returns false when `thresholdDays <= 0`.
 */
export function isVoucherExpiringSoon(
    validUntil: string | undefined,
    referenceTimeMs: number = Date.now(),
    thresholdDays: number = VOUCHER_EXPIRING_SOON_DAYS,
): boolean {
    if (!validUntil || !Number.isFinite(thresholdDays) || thresholdDays <= 0) return false;
    const expiryMs = new Date(validUntil).getTime();
    if (Number.isNaN(expiryMs)) return false;
    return expiryMs > referenceTimeMs && expiryMs <= referenceTimeMs + thresholdDays * DAY_MS;
}

/**
 * Returns true while an expiry-warning snooze timestamp is strictly in the future
 * and within `snoozeDays` of `referenceTimeMs` (guards against clock rollbacks).
 */
export function isExpiryWarningSnoozed(
    snoozedUntilUnix: number | null | undefined,
    snoozeDays: number = DEFAULT_EXPIRY_WARNING_SNOOZE_DAYS,
    referenceTimeMs: number = Date.now(),
): boolean {
    if (typeof snoozedUntilUnix !== 'number' || !Number.isFinite(snoozedUntilUnix) || snoozedUntilUnix <= 0) {
        return false;
    }
    const nowSec = Math.floor(referenceTimeMs / 1000);
    const clampedDays = Number.isFinite(snoozeDays)
        ? Math.max(1, Math.min(365, Math.floor(snoozeDays)))
        : DEFAULT_EXPIRY_WARNING_SNOOZE_DAYS;
    const maxHorizonSec = clampedDays * DAY_SEC;
    return snoozedUntilUnix > nowSec && snoozedUntilUnix <= nowSec + maxHorizonSec;
}

/**
 * Computes the Unix timestamp (seconds) until which the expiry warning stays hidden.
 */
export function computeExpiryWarningSnoozedUntilUnix(
    snoozeDays: number = DEFAULT_EXPIRY_WARNING_SNOOZE_DAYS,
    referenceTimeMs: number = Date.now(),
): number {
    const clampedDays = Number.isFinite(snoozeDays)
        ? Math.max(1, Math.min(365, Math.floor(snoozeDays)))
        : DEFAULT_EXPIRY_WARNING_SNOOZE_DAYS;
    return Math.floor(referenceTimeMs / 1000) + clampedDays * DAY_SEC;
}

export function formatRelativeExpiry(
    validUntil: string | undefined,
    translate: TranslateFn,
    nowMs: number = Date.now(),
): string {
    if (!validUntil) return '';
    const targetMs = new Date(validUntil).getTime();
    if (Number.isNaN(targetMs)) return '';
    const diffDays = Math.ceil((targetMs - nowMs) / (24 * 60 * 60 * 1000));
    if (diffDays < 0) return translate('dashboard.voucherExpiredShort');
    if (diffDays === 0) return translate('dashboard.expiresToday');
    if (diffDays < 60) return translate('dashboard.expiresInDays', { count: diffDays });
    if (diffDays < 730) {
        return translate('dashboard.expiresInMonths', {
            count: Math.max(1, Math.round(diffDays / 30)),
        });
    }
    return translate('dashboard.expiresInYears', {
        count: Math.max(1, Math.round(diffDays / 365)),
    });
}
