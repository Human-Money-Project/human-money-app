import { render } from '@testing-library/react';
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { useSensitiveScreenGuard } from '../useSensitiveScreenGuard';
import {
    getActiveSensitiveScreenGuardCountForTest,
    resetSensitiveScreenGuardForTest,
} from '../../utils/androidScreenshotGuard';
import { isAndroidPlatform } from '../../utils/platform';

vi.mock('../../utils/platform', () => ({
    isAndroidPlatform: vi.fn(),
}));

function GuardHarness({ active }: { active: boolean }) {
    useSensitiveScreenGuard(active);
    return null;
}

describe('useSensitiveScreenGuard', () => {
    const setSensitiveScreenActive = vi.fn<(active: boolean) => void>();

    beforeEach(() => {
        resetSensitiveScreenGuardForTest();
        setSensitiveScreenActive.mockReset();
        vi.mocked(isAndroidPlatform).mockReturnValue(true);
        window.HumocoAndroidBridge = {
            isAvailable: () => true,
            setSensitiveScreenActive,
        };
    });

    afterEach(() => {
        resetSensitiveScreenGuardForTest();
        delete window.HumocoAndroidBridge;
    });

    it('acquires on active=true, holds while nested mount stays active, and releases when last unmounts', () => {
        const viewA = render(<GuardHarness active={true} />);
        expect(getActiveSensitiveScreenGuardCountForTest()).toBe(1);
        expect(setSensitiveScreenActive).toHaveBeenLastCalledWith(true);

        const viewB = render(<GuardHarness active={true} />);
        expect(getActiveSensitiveScreenGuardCountForTest()).toBe(2);

        viewA.unmount();
        expect(getActiveSensitiveScreenGuardCountForTest()).toBe(1);
        expect(setSensitiveScreenActive).toHaveBeenCalledTimes(1);

        viewB.rerender(<GuardHarness active={false} />);
        expect(getActiveSensitiveScreenGuardCountForTest()).toBe(0);
        expect(setSensitiveScreenActive).toHaveBeenLastCalledWith(false);
    });
});
