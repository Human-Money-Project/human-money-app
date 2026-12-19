// src/components/settings/AndroidScreenshotProtectionControl.tsx
import React, { useState } from 'react';
import { useTranslation } from 'react-i18next';
import {
    getAndroidScreenshotProtectionEnabled,
    isAndroidScreenshotPolicySupported,
    setAndroidScreenshotProtectionEnabled,
} from '../../utils/androidScreenshotGuard';

/**
 * Android-only toggle allowing users to opt into app-wide FLAG_SECURE
 * (blocking screenshots, recordings, and recent-apps previews across all views).
 * Renders nothing on Desktop/Web.
 */
export const AndroidScreenshotProtectionControl: React.FC = () => {
    const { t } = useTranslation();
    const supported = isAndroidScreenshotPolicySupported();
    const [enabled, setEnabled] = useState<boolean>(() =>
        supported ? getAndroidScreenshotProtectionEnabled() : false,
    );

    if (!supported) {
        return null;
    }

    const handleToggle = () => {
        const next = !enabled;
        const ok = setAndroidScreenshotProtectionEnabled(next);
        setEnabled(ok ? next : getAndroidScreenshotProtectionEnabled());
    };

    return (
        <div className="pt-4 border-t border-theme-subtle/50">
            <label
                htmlFor="android-block-screenshots-toggle"
                className="flex items-start justify-between gap-3 cursor-pointer"
            >
                <span className="space-y-0.5 min-w-0">
                    <span className="block text-xs font-bold text-theme-secondary">
                        {t('settings.androidBlockScreenshotsLabel')}
                    </span>
                    <span className="block text-[11px] text-theme-light leading-relaxed">
                        {t('settings.androidBlockScreenshotsDescription')}
                    </span>
                </span>
                <input
                    id="android-block-screenshots-toggle"
                    data-testid="android-block-screenshots-toggle"
                    type="checkbox"
                    role="switch"
                    aria-checked={enabled}
                    checked={enabled}
                    onChange={handleToggle}
                    className="mt-0.5 h-4 w-4 shrink-0 rounded border-theme-subtle text-theme-primary focus:ring-theme-primary cursor-pointer"
                />
            </label>
        </div>
    );
};
