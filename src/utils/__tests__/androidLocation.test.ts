import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import {
    GeoLocationError,
    GeoLocationErrorCode,
    canOpenAndroidSettings,
    isAndroidNativeLocationAvailable,
    openAndroidSettings,
    requestAndroidDeviceLocation,
} from '../androidLocation';
import {
    consumeHideSuppression,
    resetBackgroundLogoutGuardForTest,
} from '../backgroundLogoutGuard';

const ANDROID_UA = 'Mozilla/5.0 (Linux; Android 14; Pixel 8) AppleWebKit/537.36';
const DESKTOP_UA = 'Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36';

describe('androidLocation', () => {
    const originalUa = navigator.userAgent;

    beforeEach(() => {
        resetBackgroundLogoutGuardForTest();
        Object.defineProperty(navigator, 'userAgent', {
            value: ANDROID_UA,
            configurable: true,
        });
    });

    afterEach(() => {
        delete window.HumocoAndroidBridge;
        delete window.__humocoOnAndroidLocationResult;
        Object.defineProperty(navigator, 'userAgent', {
            value: originalUa,
            configurable: true,
        });
        resetBackgroundLogoutGuardForTest();
        vi.useRealTimers();
    });

    it('detects native Android bridge availability and respects non-Android platforms', () => {
        expect(isAndroidNativeLocationAvailable()).toBe(false);
        expect(canOpenAndroidSettings()).toBe(false);

        window.HumocoAndroidBridge = {
            isAvailable: () => true,
            requestDeviceLocation: vi.fn(() => true),
            openAndroidSettings: vi.fn(() => true),
        };
        expect(isAndroidNativeLocationAvailable()).toBe(true);
        expect(canOpenAndroidSettings()).toBe(true);

        Object.defineProperty(navigator, 'userAgent', {
            value: DESKTOP_UA,
            configurable: true,
        });
        expect(isAndroidNativeLocationAvailable()).toBe(false);
        expect(canOpenAndroidSettings()).toBe(false);
    });

    it('resolves native coordinates while suppressing background auto-logout until settled', async () => {
        let capturedId = '';
        let capturedMode = '';
        const requestDeviceLocation = vi.fn((id: string, mode: 'region' | 'exact') => {
            capturedId = id;
            capturedMode = mode;
            return true;
        });
        window.HumocoAndroidBridge = {
            isAvailable: () => true,
            requestDeviceLocation,
        };

        const promise = requestAndroidDeviceLocation({ mode: 'exact' });
        expect(requestDeviceLocation).toHaveBeenCalledTimes(1);
        expect(capturedMode).toBe('exact');
        expect(capturedId).toMatch(/^[a-zA-Z0-9_-]{1,64}$/);
        expect(consumeHideSuppression()).toBe(true);

        window.__humocoOnAndroidLocationResult?.({
            requestId: capturedId,
            ok: true,
            lat: 48.1371,
            lon: 11.5761,
            accuracy: 12.5,
        });

        await expect(promise).resolves.toEqual({
            lat: 48.1371,
            lon: 11.5761,
            accuracy: 12.5,
        });
        expect(consumeHideSuppression()).toBe(false);
    });

    it.each<GeoLocationErrorCode>([
        'locationDisabled',
        'permissionDenied',
        'permissionBlocked',
        'exactNeedsFinePermission',
        'coarseOnlyUnavailable',
        'timeout',
        'unavailable',
    ])('maps native errorCode %s to GeoLocationError', async (errorCode) => {
        let capturedId = '';
        window.HumocoAndroidBridge = {
            isAvailable: () => true,
            requestDeviceLocation: vi.fn((id: string) => {
                capturedId = id;
                return true;
            }),
        };

        const promise = requestAndroidDeviceLocation({ mode: 'region' });
        window.__humocoOnAndroidLocationResult?.({
            requestId: capturedId,
            ok: false,
            errorCode,
        });

        await expect(promise).rejects.toMatchObject({
            name: 'GeoLocationError',
            code: errorCode,
        });
        expect(consumeHideSuppression()).toBe(false);
    });

    it('rejects out-of-range native coordinates as unavailable GeoLocationError', async () => {
        let capturedId = '';
        window.HumocoAndroidBridge = {
            isAvailable: () => true,
            requestDeviceLocation: vi.fn((id: string) => {
                capturedId = id;
                return true;
            }),
        };

        const promise = requestAndroidDeviceLocation({ mode: 'region' });
        window.__humocoOnAndroidLocationResult?.({
            requestId: capturedId,
            ok: true,
            lat: 123,
            lon: 11.5,
        });

        await expect(promise).rejects.toMatchObject({
            name: 'GeoLocationError',
            code: 'unavailable',
            message: 'Received invalid coordinates from GPS',
        });
        await expect(
            (async () => {
                let id2 = '';
                window.HumocoAndroidBridge!.requestDeviceLocation = vi.fn((id: string) => {
                    id2 = id;
                    return true;
                });
                const p2 = requestAndroidDeviceLocation({ mode: 'region' });
                window.__humocoOnAndroidLocationResult?.({
                    requestId: id2,
                    ok: true,
                    lat: Number.NaN,
                    lon: 11.5,
                });
                await p2;
            })(),
        ).rejects.toBeInstanceOf(GeoLocationError);
    });

    it('cancels native request on AbortSignal and ignores late callbacks', async () => {
        let capturedId = '';
        const cancelDeviceLocation = vi.fn();
        window.HumocoAndroidBridge = {
            isAvailable: () => true,
            requestDeviceLocation: vi.fn((id: string) => {
                capturedId = id;
                return true;
            }),
            cancelDeviceLocation,
        };

        const controller = new AbortController();
        const promise = requestAndroidDeviceLocation({ mode: 'region', signal: controller.signal });
        controller.abort();

        await expect(promise).rejects.toMatchObject({ name: 'AbortError' });
        expect(cancelDeviceLocation).toHaveBeenCalledWith(capturedId);
        expect(consumeHideSuppression()).toBe(false);

        // Late callback must be a harmless no-op
        window.__humocoOnAndroidLocationResult?.({
            requestId: capturedId,
            ok: true,
            lat: 52.52,
            lon: 13.4,
        });
        expect(consumeHideSuppression()).toBe(false);
    });

    it('triggers JS safety timeout after 120s (not prematurely at 25s) and cancels native request', async () => {
        vi.useFakeTimers();
        let capturedId = '';
        let settled = false;
        const cancelDeviceLocation = vi.fn();
        window.HumocoAndroidBridge = {
            isAvailable: () => true,
            requestDeviceLocation: vi.fn((id: string) => {
                capturedId = id;
                return true;
            }),
            cancelDeviceLocation,
        };

        const promise = requestAndroidDeviceLocation({ mode: 'exact' });
        promise.then(
            () => {
                settled = true;
            },
            () => {
                settled = true;
            },
        );
        const assertion = expect(promise).rejects.toMatchObject({
            name: 'GeoLocationError',
            code: 'timeout',
        });

        await vi.advanceTimersByTimeAsync(25_000);
        expect(settled).toBe(false);
        expect(cancelDeviceLocation).not.toHaveBeenCalled();

        await vi.advanceTimersByTimeAsync(95_001);
        await assertion;
        expect(cancelDeviceLocation).toHaveBeenCalledWith(capturedId);
        expect(consumeHideSuppression()).toBe(false);
    });

    it('rejects native cancelled errorCode as AbortError and releases hide suppression', async () => {
        let capturedId = '';
        window.HumocoAndroidBridge = {
            isAvailable: () => true,
            requestDeviceLocation: vi.fn((id: string) => {
                capturedId = id;
                return true;
            }),
        };

        const promise = requestAndroidDeviceLocation({ mode: 'region' });
        expect(consumeHideSuppression()).toBe(true);
        window.__humocoOnAndroidLocationResult?.({
            requestId: capturedId,
            ok: false,
            errorCode: 'cancelled',
        });

        await expect(promise).rejects.toMatchObject({ name: 'AbortError' });
        expect(consumeHideSuppression()).toBe(false);
    });

    it('marks background auto-logout suppression before opening Android settings and clears it on failure', () => {
        const openSpy = vi.fn(() => true);
        window.HumocoAndroidBridge = {
            isAvailable: () => true,
            openAndroidSettings: openSpy,
        };

        expect(openAndroidSettings('location')).toBe(true);
        expect(openSpy).toHaveBeenCalledWith('location');
        expect(consumeHideSuppression()).toBe(true);

        expect(openAndroidSettings('app_permissions')).toBe(true);
        expect(openSpy).toHaveBeenCalledWith('app_permissions');
        expect(consumeHideSuppression()).toBe(true);

        openSpy.mockReturnValueOnce(false);
        expect(openAndroidSettings('location')).toBe(false);
        expect(consumeHideSuppression()).toBe(false);

        openSpy.mockImplementationOnce(() => {
            throw new Error('Intent failed');
        });
        expect(openAndroidSettings('app_permissions')).toBe(false);
        expect(consumeHideSuppression()).toBe(false);
    });
});
