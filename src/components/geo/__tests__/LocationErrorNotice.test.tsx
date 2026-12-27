import { fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { LocationErrorNotice } from '../LocationErrorNotice';
import { GeoLocationError } from '../../../utils/androidLocation';
import {
    consumeHideSuppression,
    resetBackgroundLogoutGuardForTest,
} from '../../../utils/backgroundLogoutGuard';

const ANDROID_UA = 'Mozilla/5.0 (Linux; Android 14; Pixel 8) AppleWebKit/537.36';

describe('LocationErrorNotice', () => {
    const originalUa = navigator.userAgent;

    afterEach(() => {
        delete window.HumocoAndroidBridge;
        Object.defineProperty(navigator, 'userAgent', {
            value: originalUa,
            configurable: true,
        });
        resetBackgroundLogoutGuardForTest();
    });

    it('renders nothing when error is null', () => {
        render(<LocationErrorNotice error={null} testId="geo-err" />);
        expect(screen.queryByTestId('geo-err')).not.toBeInTheDocument();
    });

    it('renders plain non-geo errors without a settings button', () => {
        render(<LocationErrorNotice error="Custom network failure" testId="geo-err" />);
        expect(screen.getByTestId('geo-err')).toHaveTextContent('Custom network failure');
        expect(screen.queryByTestId('location-open-settings-btn')).not.toBeInTheDocument();
    });

    it('renders location settings button on Android for locationDisabled and suppresses hide logout', () => {
        const openSpy = vi.fn(() => true);
        Object.defineProperty(navigator, 'userAgent', { value: ANDROID_UA, configurable: true });
        window.HumocoAndroidBridge = {
            isAvailable: () => true,
            openAndroidSettings: openSpy,
        };

        render(
            <LocationErrorNotice
                error={new GeoLocationError('locationDisabled')}
                testId="geo-err"
            />,
        );

        const btn = screen.getByTestId('location-open-settings-btn');
        fireEvent.click(btn);
        expect(openSpy).toHaveBeenCalledWith('location');
        expect(consumeHideSuppression()).toBe(true);
    });

    it.each(['permissionBlocked', 'exactNeedsFinePermission', 'coarseOnlyUnavailable'] as const)(
        'renders app permissions button on Android for %s',
        (code) => {
            const openSpy = vi.fn(() => true);
            Object.defineProperty(navigator, 'userAgent', { value: ANDROID_UA, configurable: true });
            window.HumocoAndroidBridge = {
                isAvailable: () => true,
                openAndroidSettings: openSpy,
            };

            render(
                <LocationErrorNotice
                    error={new GeoLocationError(code)}
                    testId="geo-err"
                />,
            );

            fireEvent.click(screen.getByTestId('location-open-settings-btn'));
            expect(openSpy).toHaveBeenCalledWith('app_permissions');
        },
    );

    it.each(['permissionDenied', 'timeout', 'unavailable', 'unsupported'] as const)(
        'does not render a settings button on Android for %s',
        (code) => {
            Object.defineProperty(navigator, 'userAgent', { value: ANDROID_UA, configurable: true });
            window.HumocoAndroidBridge = {
                isAvailable: () => true,
                openAndroidSettings: vi.fn(() => true),
            };

            render(
                <LocationErrorNotice
                    error={new GeoLocationError(code)}
                    testId="geo-err"
                />,
            );

            expect(screen.getByTestId('geo-err')).toBeInTheDocument();
            expect(screen.queryByTestId('location-open-settings-btn')).not.toBeInTheDocument();
        },
    );
});
