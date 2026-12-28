import React from 'react';
import { fireEvent, render, screen } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { DailyAccessBadges } from '../../ui/DailyAccessBadges';
import { LoginCredentialPanel } from '../LoginCredentialPanel';

describe('DailyAccessBadges & Login password-check reminder', () => {
    it('renders separated Option-A scope and method badges for biometric, PIN, and disabled states', () => {
        const { rerender } = render(
            <DailyAccessBadges
                method="biometric"
                enabled={true}
                scopeTestId="scope"
                methodTestId="method"
            />
        );
        expect(screen.getByTestId('scope')).toHaveTextContent('Everyday mode');
        expect(screen.getByTestId('method')).toHaveTextContent('Biometrics');

        rerender(
            <DailyAccessBadges
                method="pin"
                enabled={true}
                scopeTestId="scope"
                methodTestId="method"
            />
        );
        expect(screen.getByTestId('scope')).toHaveTextContent('Everyday mode');
        expect(screen.getByTestId('method')).toHaveTextContent('PIN');

        rerender(
            <DailyAccessBadges
                method="none"
                enabled={false}
                showDisabled={true}
                containerTestId="disabled"
            />
        );
        expect(screen.getByTestId('disabled')).toHaveTextContent('Not configured');
    });

    it('LoginCredentialPanel shows gentle reminder notice and method-specific skip link when passwordCheckDue is true', () => {
        const onSwitchAuthMethod = vi.fn();
        render(
            <LoginCredentialPanel
                profiles={[{ profileName: 'Alice', folderName: 'alice_folder' }]}
                selectedProfile="alice_folder"
                onSelectProfile={vi.fn()}
                onRequestRename={vi.fn()}
                onRequestDelete={vi.fn()}
                authMethod="password"
                onSwitchAuthMethod={onSwitchAuthMethod}
                pinStatus={{
                    enabled: true,
                    method: 'biometric',
                    biometricAvailable: true,
                    scope: 'dailyPay',
                    failedAttempts: 0,
                    maxAttempts: 5,
                    remainingAttempts: 5,
                    passwordCheckDue: true,
                }}
                pin=""
                onPinChange={vi.fn()}
                password=""
                onPasswordChange={vi.fn()}
                pinInputRef={React.createRef()}
                passwordInputRef={React.createRef()}
                showHandoverUI={false}
                onCancelHandover={vi.fn()}
                isLoading={false}
                isLoggingIn={false}
                onSubmit={vi.fn()}
                onSwitchToCreate={vi.fn()}
                onSwitchToRestoreBackup={vi.fn()}
                onSwitchToReset={vi.fn()}
                feedbackMsg=""
                feedbackType={null}
            />
        );

        expect(screen.getByTestId('login-password-check-notice')).toHaveTextContent(
            'profile password'
        );
        const skipLink = screen.getByTestId('switch-to-pin-btn');
        expect(skipLink).toHaveTextContent('Biometrics');
        fireEvent.click(skipLink);
        expect(onSwitchAuthMethod).toHaveBeenCalledWith('biometric');
    });

    it('LoginCredentialPanel shows biometric remaining attempts only after at least one strike', () => {
        const baseProps = {
            profiles: [{ profileName: 'Alice', folderName: 'alice_folder' }],
            selectedProfile: 'alice_folder',
            onSelectProfile: vi.fn(),
            onRequestRename: vi.fn(),
            onRequestDelete: vi.fn(),
            authMethod: 'biometric' as const,
            onSwitchAuthMethod: vi.fn(),
            pin: '',
            onPinChange: vi.fn(),
            password: '',
            onPasswordChange: vi.fn(),
            pinInputRef: React.createRef<HTMLInputElement | null>(),
            passwordInputRef: React.createRef<HTMLInputElement | null>(),
            showHandoverUI: false,
            onCancelHandover: vi.fn(),
            isLoading: false,
            isLoggingIn: false,
            onSubmit: vi.fn(),
            onSwitchToCreate: vi.fn(),
            onSwitchToRestoreBackup: vi.fn(),
            onSwitchToReset: vi.fn(),
            feedbackMsg: '',
            feedbackType: null,
        };

        const { rerender } = render(
            <LoginCredentialPanel
                {...baseProps}
                pinStatus={{
                    enabled: true,
                    method: 'biometric',
                    biometricAvailable: true,
                    scope: 'dailyPay',
                    failedAttempts: 0,
                    maxAttempts: 5,
                    remainingAttempts: 5,
                }}
            />
        );
        expect(screen.getByTestId('login-biometric-scope-badge')).toHaveTextContent(
            'Everyday mode'
        );
        expect(screen.getByTestId('login-biometric-btn')).toHaveTextContent('Unlock');
        expect(
            screen.queryByTestId('login-biometric-attempts-remaining')
        ).not.toBeInTheDocument();

        rerender(
            <LoginCredentialPanel
                {...baseProps}
                pinStatus={{
                    enabled: true,
                    method: 'biometric',
                    biometricAvailable: true,
                    scope: 'dailyPay',
                    failedAttempts: 3,
                    maxAttempts: 5,
                    remainingAttempts: 2,
                }}
            />
        );
        expect(screen.getByTestId('login-biometric-attempts-remaining')).toHaveTextContent('2');
    });
});
