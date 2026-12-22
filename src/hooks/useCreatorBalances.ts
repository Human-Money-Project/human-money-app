// src/hooks/useCreatorBalances.ts
import { useCallback, useEffect, useState } from 'react';
import { voucherService } from '../services/voucherService';
import { APP_EVENTS, useAppEvent } from '../utils/appEvents';
import { isExactSameUserId } from '../utils/userIdHelper';
import type { CreatorBalanceSummary } from '../types';

export interface ResolvedCreatorBalance {
    creatorDid: string;
    amount: string;
    unit: string;
    activeCount: number;
    expiredAmount?: string;
    expiredCount: number;
    extraStandardsCount?: number;
}

/**
 * Loads aggregated local voucher balances grouped by creator DID and refreshes automatically
 * when the local wallet or sync state mutates. Zero network calls, zero extra popups.
 */
export function useCreatorBalances() {
    const [summaries, setSummaries] = useState<CreatorBalanceSummary[]>([]);

    const refresh = useCallback(async () => {
        if (typeof voucherService?.getCreatorBalances !== 'function') return;
        try {
            const list = await voucherService.getCreatorBalances();
            setSummaries(Array.isArray(list) ? list : []);
        } catch {
            // Best-effort passive badge; ignore before wallet unlock or in mocked unit tests
        }
    }, []);

    useEffect(() => {
        void refresh();
    }, [refresh]);

    useAppEvent(APP_EVENTS.SYNC_COMPLETED, () => {
        void refresh();
    });

    useAppEvent(APP_EVENTS.CONFLICTS_UPDATED, () => {
        void refresh();
    });

    const getActiveBalanceForDid = useCallback(
        (targetDid: string | undefined | null): ResolvedCreatorBalance | null => {
            if (!targetDid || summaries.length === 0) return null;
            const summary = summaries.find((s) => isExactSameUserId(s.creatorDid, targetDid));
            if (!summary) return null;
            const activeBalances = summary.balances.filter((b) => b.activeCount > 0);
            const realActiveBalances = activeBalances.filter((b) => !b.isTestVoucher);
            const preferred = realActiveBalances[0] || activeBalances[0];
            if (!preferred) return null;
            const countPool = realActiveBalances.length > 0 ? realActiveBalances : activeBalances;
            return {
                creatorDid: summary.creatorDid,
                amount: preferred.activeAmount,
                unit: preferred.abbreviation || preferred.unit,
                activeCount: preferred.activeCount,
                expiredAmount: preferred.expiredCount > 0 ? preferred.expiredAmount : undefined,
                expiredCount: preferred.expiredCount,
                extraStandardsCount: Math.max(0, countPool.length - 1),
            };
        },
        [summaries],
    );

    return {
        summaries,
        refresh,
        getActiveBalanceForDid,
    };
}
