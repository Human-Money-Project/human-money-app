import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { SessionLockScreen } from '../../ui/SessionLockScreen';
import { AuthModal } from '../../ui/AuthModal';
import { authService } from '../../../services/authService';
import {
    consumeHideSuppression,
    resetBackgroundLogoutGuardForTest,
    withBackgroundLogoutSuppressed,
} from '../../../utils/backgroundLogoutGuard';

vi.mock('react-i18next', () => ({
    useTranslation: () => ({
        t: (key: string, fallback?: string) => (typeof fallback === 'string' ? fallback : key),
    }),
}));

vi.mock('../../../utils/mobileBackHandler', () => ({
    registerBackHandler: () => () => {},
}));

vi.mock('../../../services/authService', async (importOriginal) => {
    const actual = await importOriginal<typeof import('../../../services/authService')>();
    return {
        ...actual,
        authService: {
            ...actual.authService,
            unlockSessionWithBiometric: vi.fn(),
            elevateSessionWithPassword: vi.fn(),
            unlockSession: vi.fn(),
            unlockSessionWithPin: vi.fn(),
        },
    };
});

describe('Biometric unlock UI flows', () => {
    beforeEach(() => {
        vi.clearAllMocks();
        resetBackgroundLogoutGuardForTest();
    });

    it('SessionLockScreen unlocks with biometrics and falls back to password when invalidated', async () => {
        const onUnlocked = vi.fn();
        const onLogout = vi.fn();

        vi.mocked(authService.unlockSessionWithBiometric).mockResolvedValueOnce({
            isUnlocked: true,
            hasCachedSession: true,
            accessMode: 'dailyPay',
            baseAccessMode: 'dailyPay',
        });

        const { rerender } = render(
            <SessionLockScreen
                profileName="Alice"
                folderName="alice_folder"
                credentialKind="biometric"
                onUnlocked={onUnlocked}
                onLogout={onLogout}
            />
        );

        fireEvent.click(screen.getByTestId('session-lock-biometric-btn'));
        await waitFor(() => {
            expect(onUnlocked).toHaveBeenCalledWith(
                expect.objectContaining({ accessMode: 'dailyPay' })
            );
        });

        // System biometric change (Invalidated) switches lock screen cleanly to password input
        vi.mocked(authService.unlockSessionWithBiometric).mockRejectedValueOnce({
            code: 'error.auth.biometricInvalidated',
            message: 'Biometrics changed',
            details: {},
        });
        rerender(
            <SessionLockScreen
                profileName="Alice"
                folderName="alice_folder"
                credentialKind="biometric"
                onUnlocked={onUnlocked}
                onLogout={onLogout}
            />
        );
        fireEvent.click(screen.getByTestId('session-lock-biometric-btn'));
        await waitFor(() => {
            expect(screen.getByTestId('session-lock-credential-input')).toBeInTheDocument();
        });
        expect(screen.queryByTestId('session-lock-biometric-btn')).not.toBeInTheDocument();
    });

    it('AuthModal renders generic biometric unlock button and password fallback link', () => {
        const onConfirm = vi.fn();
        const onSwitchToPassword = vi.fn();
        render(
            <AuthModal
                isOpen={true}
                credentialKind="biometric"
                canSwitchToPassword={true}
                onConfirm={onConfirm}
                onCancel={vi.fn()}
                onSwitchToPassword={onSwitchToPassword}
            />
        );
        expect(screen.getByTestId('auth-modal-biometric-btn')).toHaveTextContent(
            'auth.unlockWithBiometric'
        );
        fireEvent.click(screen.getByTestId('auth-modal-biometric-btn'));
        expect(onConfirm).toHaveBeenCalledWith('__biometric__');
        fireEvent.click(screen.getByTestId('auth-modal-switch-password'));
        expect(onSwitchToPassword).toHaveBeenCalledTimes(1);
    });

    it('suppresses autoLogoutOnHide while native biometric dialog promise is active', async () => {
        let release!: () => void;
        const pending = withBackgroundLogoutSuppressed(
            () => new Promise<string>((resolve) => { release = () => resolve('ok'); })
        );
        expect(consumeHideSuppression()).toBe(true);
        release();
        await expect(pending).resolves.toBe('ok');
        expect(consumeHideSuppression()).toBe(false);
    });
});
