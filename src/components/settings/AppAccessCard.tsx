import React, { useCallback, useState } from 'react';
import { QuickPinCard } from './QuickPinCard';
import { ChangePasswordSection } from './ChangePasswordSection';
import { AutoLogoutControl, SessionTimeoutControl } from './ViewAndLockCard';
import { AndroidScreenshotProtectionControl } from './AndroidScreenshotProtectionControl';

export interface AppAccessCardProps {
    inputId: string;
    sessionTimeoutSeconds: number;
    autoLogoutSeconds?: number;
    autoLogoutOnHide?: boolean;
    hasQuickPin?: boolean;
    onPinStatusChange?: (enabled: boolean) => void;
    onSaveTimeout: (seconds: number) => Promise<boolean | void> | void;
    onSaveAutoLogout?: (seconds: number) => Promise<boolean | void> | void;
    onToggleAutoLogoutOnHide?: (enabled: boolean) => Promise<boolean | void> | void;
}

/**
 * Unified App Access & Lock card combining Quick-PIN management, master password
 * rotation, password cache timeout, and auto-logout settings for both Simple and Expert layouts.
 */
export const AppAccessCard: React.FC<AppAccessCardProps> = ({
    inputId,
    sessionTimeoutSeconds,
    autoLogoutSeconds = 900,
    autoLogoutOnHide = false,
    hasQuickPin = false,
    onPinStatusChange,
    onSaveTimeout,
    onSaveAutoLogout,
    onToggleAutoLogoutOnHide,
}) => {
    const [pinResetVersion, setPinResetVersion] = useState(0);

    const handlePinReset = useCallback(() => {
        setPinResetVersion((v) => v + 1);
        onPinStatusChange?.(false);
    }, [onPinStatusChange]);

    return (
        <div id="settings-access-section">
            <QuickPinCard
                titleKey="settings.appAccessTitle"
                pinResetVersion={pinResetVersion}
                onPinStatusChange={onPinStatusChange}
                footer={
                    <div className="space-y-4">
                        <ChangePasswordSection
                            hasQuickPin={hasQuickPin}
                            onPinReset={handlePinReset}
                        />
                        <div className="pt-4 border-t border-theme-subtle/50">
                            <SessionTimeoutControl
                                inputId={inputId}
                                sessionTimeoutSeconds={sessionTimeoutSeconds}
                                hasQuickPin={hasQuickPin}
                                onSaveTimeout={onSaveTimeout}
                            />
                        </div>
                        {onSaveAutoLogout && onToggleAutoLogoutOnHide && (
                            <div className="pt-4 border-t border-theme-subtle/50">
                                <AutoLogoutControl
                                    inputId={`${inputId}-auto-logout`}
                                    autoLogoutSeconds={autoLogoutSeconds}
                                    autoLogoutOnHide={autoLogoutOnHide}
                                    onSaveAutoLogout={onSaveAutoLogout}
                                    onToggleAutoLogoutOnHide={onToggleAutoLogoutOnHide}
                                />
                            </div>
                        )}
                        <AndroidScreenshotProtectionControl />
                    </div>
                }
            />
        </div>
    );
};
