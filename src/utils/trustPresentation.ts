// src/utils/trustPresentation.ts
import type { AppState, FrontendTrustTier, VoucherTrustDto } from '../types';

export type TrustVisualKind =
    | 'offender'
    | 'own'
    | 'verifiedHuman'
    | 'unknown'
    | 'first'
    | 'good'
    | 'strong';

export interface TrustVisualClassification {
    kind: TrustVisualKind;
    badgeClasses: string;
}

/**
 * Single source of truth for classifying local/WoT trust signals across
 * voucher badges, receive confirmation, and marketplace views.
 */
export function classifyTrustVisual(trust: VoucherTrustDto): TrustVisualClassification {
    if (trust.blockedByOffender) {
        return {
            kind: 'offender',
            badgeClasses: 'bg-rose-100 text-rose-800 border-rose-200',
        };
    }
    if (trust.isOwnVoucher) {
        return {
            kind: 'own',
            badgeClasses: 'bg-sky-50 text-sky-700 border-sky-200',
        };
    }
    if (typeof trust.trustPercent !== 'number' || trust.trustPercent <= 0) {
        if (trust.isDirectVerifiedHuman) {
            return {
                kind: 'verifiedHuman',
                badgeClasses: 'bg-slate-100 text-slate-700 border-slate-300',
            };
        }
        return {
            kind: 'unknown',
            badgeClasses: 'bg-slate-100 text-slate-600 border-slate-200',
        };
    }
    if (trust.trustPercent >= 60) {
        return {
            kind: 'strong',
            badgeClasses: 'bg-emerald-50 text-emerald-800 border-emerald-200',
        };
    }
    if (trust.trustPercent >= 25) {
        return {
            kind: 'good',
            badgeClasses: 'bg-amber-50 text-amber-800 border-amber-200',
        };
    }
    return {
        kind: 'first',
        badgeClasses: 'bg-sky-50 text-sky-800 border-sky-200',
    };
}

/**
 * Resolves the real backend `wotTrust` for marketplace items, falling back
 * to `legacyTrust` only when older test fixtures omit `wotTrust`.
 */
export function resolveMarketTrustDto(
    wotTrust?: VoucherTrustDto | null,
    legacyTrust?: FrontendTrustTier,
): VoucherTrustDto | null {
    if (wotTrust) {
        return wotTrust;
    }
    if (!legacyTrust) {
        return null;
    }
    return {
        score: legacyTrust === 'trusted' ? 0.85 : 0,
        trustPercent: legacyTrust === 'trusted' ? 85 : 0,
        isOwnVoucher: false,
        blockedByOffender: false,
        additionalPathsCount: 0,
        viaGuarantor: false,
        bestPathNames: [],
        isDirectVerifiedHuman: false,
    };
}

/**
 * Computes the clamped initial Atlas depth (2..3) for a trust DTO so depth-3
 * targets load in a single request without getting wiped by a depth-2 render.
 */
export function resolveAtlasDepthForTrust(trust: VoucherTrustDto): number {
    const rawHops = trust.shortestHops ?? 2;
    const targetHops = trust.viaGuarantor ? Math.max(1, rawHops - 1) : rawHops;
    return Math.min(3, Math.max(2, targetHops));
}

/**
 * Navigates to the Network Atlas focused on the reachable target from a trust DTO.
 * Returns `true` when navigation occurred, `false` when no Atlas target exists.
 */
export function openTrustTargetInAtlas(
    navigation: { navigate: (state: AppState) => void } | null | undefined,
    trust: VoucherTrustDto | null | undefined,
): boolean {
    if (!navigation || !trust?.targetNodeKey) {
        return false;
    }
    navigation.navigate({
        view: 'network_atlas',
        initialTargetKey: trust.targetNodeKey,
        initialDepth: resolveAtlasDepthForTrust(trust),
    });
    return true;
}
