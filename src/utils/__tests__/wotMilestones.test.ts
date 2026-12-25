import { describe, it, expect, beforeEach } from 'vitest';
import {
    highestReachedMilestone,
    evaluateReachableMilestone,
    checkAndRecordReachableMilestone,
    getHighestNotifiedMilestone,
    setWotMilestonesEnabled,
    getWotMilestonesEnabled,
} from '../wotMilestones';

describe('wotMilestones', () => {
    beforeEach(() => {
        window.localStorage.clear();
    });

    it('returns null below 10 and exact 1-2-5 thresholds from 10 upward', () => {
        for (const n of [-5, 0, 1, 5, 9, Number.NaN]) {
            expect(highestReachedMilestone(n)).toBeNull();
        }
        expect(highestReachedMilestone(10)).toBe(10);
        expect(highestReachedMilestone(19)).toBe(10);
        expect(highestReachedMilestone(20)).toBe(20);
        expect(highestReachedMilestone(49)).toBe(20);
        expect(highestReachedMilestone(50)).toBe(50);
        expect(highestReachedMilestone(99)).toBe(50);
        expect(highestReachedMilestone(100)).toBe(100);
        expect(highestReachedMilestone(199)).toBe(100);
        expect(highestReachedMilestone(200)).toBe(200);
        expect(highestReachedMilestone(499)).toBe(200);
        expect(highestReachedMilestone(500)).toBe(500);
        expect(highestReachedMilestone(999)).toBe(500);
        expect(highestReachedMilestone(1000)).toBe(1000);
        expect(highestReachedMilestone(2000)).toBe(2000);
        expect(highestReachedMilestone(5000)).toBe(5000);
    });

    it('notifies only the highest threshold on multi-step jumps (8 -> 120 -> 100)', () => {
        const res = evaluateReachableMilestone(120, 0, true);
        expect(res).toEqual({
            shouldNotify: true,
            milestone: 100,
            nextStoredHighest: 100,
        });
    });

    it('enforces hysteresis on shrink and regrowth (52 -> 48 -> 55)', () => {
        const profile = 'alice-profile';
        expect(checkAndRecordReachableMilestone(profile, 52)).toBe(50);
        expect(getHighestNotifiedMilestone(profile)).toBe(50);

        // Drops below 50 then grows back above 50 -> must NOT re-notify for 50
        expect(checkAndRecordReachableMilestone(profile, 48)).toBeNull();
        expect(getHighestNotifiedMilestone(profile)).toBe(50);
        expect(checkAndRecordReachableMilestone(profile, 55)).toBeNull();

        // Crossing 100 triggers once
        expect(checkAndRecordReachableMilestone(profile, 100)).toBe(100);
        expect(checkAndRecordReachableMilestone(profile, 100)).toBeNull();
    });

    it('suppresses notifications when disabled in settings', () => {
        const profile = 'bob-profile';
        expect(getWotMilestonesEnabled(profile)).toBe(true);
        setWotMilestonesEnabled(profile, false);
        expect(getWotMilestonesEnabled(profile)).toBe(false);

        expect(checkAndRecordReachableMilestone(profile, 100)).toBeNull();
        expect(getHighestNotifiedMilestone(profile)).toBe(0);
    });
});
