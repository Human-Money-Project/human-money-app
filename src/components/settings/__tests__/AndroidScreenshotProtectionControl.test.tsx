import { render, screen, fireEvent } from '@testing-library/react';
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { AndroidScreenshotProtectionControl } from '../AndroidScreenshotProtectionControl';
import { isAndroidPlatform } from '../../../utils/platform';

vi.mock('../../../utils/platform', () => ({
    isAndroidPlatform: vi.fn(),
}));

describe('AndroidScreenshotProtectionControl', () => {
    const isScreenshotProtectionEnabled = vi.fn<() => boolean>();
    const setScreenshotProtectionEnabled = vi.fn<(enabled: boolean) => boolean>();

    beforeEach(() => {
        isScreenshotProtectionEnabled.mockReset();
        setScreenshotProtectionEnabled.mockReset();
        isScreenshotProtectionEnabled.mockReturnValue(false);
        setScreenshotProtectionEnabled.mockReturnValue(true);
        vi.mocked(isAndroidPlatform).mockReturnValue(true);
        window.HumocoAndroidBridge = {
            isAvailable: () => true,
            isScreenshotProtectionEnabled,
            setScreenshotProtectionEnabled,
        };
    });

    afterEach(() => {
        delete window.HumocoAndroidBridge;
    });

    it('renders nothing on non-Android platforms', () => {
        vi.mocked(isAndroidPlatform).mockReturnValue(false);
        const { container } = render(<AndroidScreenshotProtectionControl />);
        expect(container.firstChild).toBeNull();
    });

    it('renders switch toggle reflecting bridge state and persists changes', () => {
        isScreenshotProtectionEnabled.mockReturnValue(false);
        render(<AndroidScreenshotProtectionControl />);

        const toggle = screen.getByTestId('android-block-screenshots-toggle');
        expect(toggle).toHaveAttribute('role', 'switch');
        expect(toggle).toHaveAttribute('aria-checked', 'false');

        fireEvent.click(toggle);
        expect(setScreenshotProtectionEnabled).toHaveBeenCalledWith(true);
        expect(toggle).toHaveAttribute('aria-checked', 'true');
    });

    it('re-reads bridge state if native setter returns false', () => {
        isScreenshotProtectionEnabled.mockReturnValue(false);
        setScreenshotProtectionEnabled.mockReturnValue(false);
        render(<AndroidScreenshotProtectionControl />);

        const toggle = screen.getByTestId('android-block-screenshots-toggle');
        fireEvent.click(toggle);
        expect(setScreenshotProtectionEnabled).toHaveBeenCalledWith(true);
        expect(toggle).toHaveAttribute('aria-checked', 'false');
    });
});
