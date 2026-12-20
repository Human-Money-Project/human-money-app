import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import {
    acquireSensitiveScreenGuard,
    getActiveSensitiveScreenGuardCountForTest,
    getAndroidScreenshotProtectionEnabled,
    isAndroidScreenshotPolicySupported,
    resetSensitiveScreenGuardForTest,
    setAndroidScreenshotProtectionEnabled,
} from '../androidScreenshotGuard';
import { isAndroidPlatform } from '../platform';

vi.mock('../platform', () => ({
    isAndroidPlatform: vi.fn(),
}));

describe('androidScreenshotGuard', () => {
    const isScreenshotProtectionEnabled = vi.fn<() => boolean>();
    const setScreenshotProtectionEnabled = vi.fn<(enabled: boolean) => boolean>();
    const setSensitiveScreenActive = vi.fn<(active: boolean) => void>();

    beforeEach(() => {
        resetSensitiveScreenGuardForTest();
        isScreenshotProtectionEnabled.mockReset();
        setScreenshotProtectionEnabled.mockReset();
        setSensitiveScreenActive.mockReset();
        vi.mocked(isAndroidPlatform).mockReturnValue(true);
        window.HumocoAndroidBridge = {
            isAvailable: () => true,
            isScreenshotProtectionEnabled,
            setScreenshotProtectionEnabled,
            setSensitiveScreenActive,
        };
    });

    afterEach(() => {
        resetSensitiveScreenGuardForTest();
        delete window.HumocoAndroidBridge;
    });

    it('reports unsupported on non-Android platforms and skips bridge calls', () => {
        vi.mocked(isAndroidPlatform).mockReturnValue(false);
        expect(isAndroidScreenshotPolicySupported()).toBe(false);
        expect(getAndroidScreenshotProtectionEnabled()).toBe(false);
        expect(setAndroidScreenshotProtectionEnabled(true)).toBe(false);
        expect(setScreenshotProtectionEnabled).not.toHaveBeenCalled();
    });

    it('reads and updates screenshot protection preference via Android bridge', () => {
        isScreenshotProtectionEnabled.mockReturnValue(true);
        setScreenshotProtectionEnabled.mockReturnValue(true);

        expect(isAndroidScreenshotPolicySupported()).toBe(true);
        expect(getAndroidScreenshotProtectionEnabled()).toBe(true);
        expect(setAndroidScreenshotProtectionEnabled(false)).toBe(true);
        expect(setScreenshotProtectionEnabled).toHaveBeenCalledWith(false);
    });

    it('ref-counts nested sensitive guards idempotently and clears on beforeunload', () => {
        const releaseA = acquireSensitiveScreenGuard();
        const releaseB = acquireSensitiveScreenGuard();

        expect(getActiveSensitiveScreenGuardCountForTest()).toBe(2);
        expect(setSensitiveScreenActive).toHaveBeenCalledTimes(1);
        expect(setSensitiveScreenActive).toHaveBeenLastCalledWith(true);

        // Calling releaseA twice only decrements once
        releaseA();
        releaseA();
        expect(getActiveSensitiveScreenGuardCountForTest()).toBe(1);
        expect(setSensitiveScreenActive).toHaveBeenCalledTimes(1);

        // Releasing final guard restores false
        releaseB();
        expect(getActiveSensitiveScreenGuardCountForTest()).toBe(0);
        expect(setSensitiveScreenActive).toHaveBeenLastCalledWith(false);

        // beforeunload resets active guards immediately
        acquireSensitiveScreenGuard();
        expect(getActiveSensitiveScreenGuardCountForTest()).toBe(1);
        window.dispatchEvent(new Event('beforeunload'));
        expect(getActiveSensitiveScreenGuardCountForTest()).toBe(0);
        expect(setSensitiveScreenActive).toHaveBeenLastCalledWith(false);
    });

    it('degrades safely when bridge reports unavailable or throws', () => {
        window.HumocoAndroidBridge = {
            isAvailable: () => false,
            isScreenshotProtectionEnabled,
            setScreenshotProtectionEnabled,
            setSensitiveScreenActive,
        };
        expect(isAndroidScreenshotPolicySupported()).toBe(false);
        expect(getAndroidScreenshotProtectionEnabled()).toBe(false);
        expect(setAndroidScreenshotProtectionEnabled(true)).toBe(false);
        expect(isScreenshotProtectionEnabled).not.toHaveBeenCalled();

        window.HumocoAndroidBridge = {
            isAvailable: () => true,
            isScreenshotProtectionEnabled: () => {
                throw new Error('bridge crash');
            },
            setScreenshotProtectionEnabled: () => {
                throw new Error('bridge crash');
            },
            setSensitiveScreenActive: () => {
                throw new Error('bridge crash');
            },
        };
        expect(getAndroidScreenshotProtectionEnabled()).toBe(false);
        expect(setAndroidScreenshotProtectionEnabled(true)).toBe(false);
        const release = acquireSensitiveScreenGuard();
        expect(getActiveSensitiveScreenGuardCountForTest()).toBe(1);
        release();
        expect(getActiveSensitiveScreenGuardCountForTest()).toBe(0);
    });
});
