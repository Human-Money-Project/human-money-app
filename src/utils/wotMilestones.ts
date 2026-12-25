// src/utils/wotMilestones.ts
// Logarithmic 1-2-5 milestone helpers for reachable trust network size (anti-collection guard: never for direct contacts).

const MILESTONE_KEY_PREFIX = 'humoco_wot_milestone_v1:';
const MILESTONE_ENABLED_PREFIX = 'humoco_wot_milestone_enabled_v1:';

/**
 * Returns the highest 1-2-5 milestone (starting at 10: 10, 20, 50, 100, 200, 500, 1000, ...)
 * that is <= `count`, or `null` when `count < 10`.
 */
export function highestReachedMilestone(count: number): number | null {
    if (!Number.isFinite(count) || count < 10) {
        return null;
    }
    const floored = Math.floor(count);
    let best = 10;
    let power = 10;
    while (power <= floored) {
        for (const multiplier of [1, 2, 5]) {
            const candidate = multiplier * power;
            if (candidate <= floored) {
                best = candidate;
            } else {
                return best;
            }
        }
        if (power > Number.MAX_SAFE_INTEGER / 10) {
            return best;
        }
        power *= 10;
    }
    return best;
}

export interface MilestoneCheckResult {
    shouldNotify: boolean;
    milestone: number | null;
    nextStoredHighest: number;
}

/**
 * Pure hysteresis evaluation: notifies once per milestone threshold, jumps directly to the
 * highest newly crossed milestone, never regresses on shrinkage, and respects `enabled`.
 */
export function evaluateReachableMilestone(
    reachableNetworkCount: number,
    storedHighest: number,
    enabled: boolean,
): MilestoneCheckResult {
    const safeStored = Number.isFinite(storedHighest) && storedHighest > 0 ? Math.floor(storedHighest) : 0;
    const candidate = highestReachedMilestone(reachableNetworkCount);

    if (!enabled || candidate === null || candidate <= safeStored) {
        return {
            shouldNotify: false,
            milestone: null,
            nextStoredHighest: safeStored,
        };
    }

    return {
        shouldNotify: true,
        milestone: candidate,
        nextStoredHighest: candidate,
    };
}

function safeStorage(): Storage | null {
    try {
        return typeof window !== 'undefined' ? window.localStorage : null;
    } catch {
        return null;
    }
}

export function getWotMilestonesEnabled(profileKey: string): boolean {
    const storage = safeStorage();
    if (!storage) return true;
    const raw = storage.getItem(`${MILESTONE_ENABLED_PREFIX}${profileKey}`);
    return raw !== 'false';
}

export function setWotMilestonesEnabled(profileKey: string, enabled: boolean): void {
    const storage = safeStorage();
    if (!storage) return;
    storage.setItem(`${MILESTONE_ENABLED_PREFIX}${profileKey}`, enabled ? 'true' : 'false');
}

export function getHighestNotifiedMilestone(profileKey: string): number {
    const storage = safeStorage();
    if (!storage) return 0;
    const raw = storage.getItem(`${MILESTONE_KEY_PREFIX}${profileKey}`);
    if (!raw) return 0;
    const parsed = Number.parseInt(raw, 10);
    return Number.isFinite(parsed) && parsed > 0 ? parsed : 0;
}

export function checkAndRecordReachableMilestone(
    profileKey: string,
    reachableNetworkCount: number,
): number | null {
    const enabled = getWotMilestonesEnabled(profileKey);
    const stored = getHighestNotifiedMilestone(profileKey);
    const result = evaluateReachableMilestone(reachableNetworkCount, stored, enabled);
    if (!result.shouldNotify || result.milestone === null) {
        return null;
    }
    const storage = safeStorage();
    if (storage) {
        storage.setItem(`${MILESTONE_KEY_PREFIX}${profileKey}`, String(result.nextStoredHighest));
    }
    return result.milestone;
}
