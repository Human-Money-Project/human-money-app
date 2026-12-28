import React from 'react';
import { useTranslation } from 'react-i18next';
import { DailyAuthMethod } from '../../services/authService';

export interface DailyAccessBadgesProps {
    method: DailyAuthMethod;
    enabled?: boolean;
    showScope?: boolean;
    showMethod?: boolean;
    showDisabled?: boolean;
    scopeTestId?: string;
    methodTestId?: string;
    containerTestId?: string;
    size?: 'xs' | 'sm';
}

/**
 * Single source of truth for Option-A daily-access badges across Sidebar,
 * Login, and Settings: separates the permission scope ("Everyday mode") from
 * the active unlock method ("Biometrics" or "PIN").
 */
export const DailyAccessBadges: React.FC<DailyAccessBadgesProps> = ({
    method,
    enabled = method !== 'none',
    showScope = true,
    showMethod = true,
    showDisabled = false,
    scopeTestId,
    methodTestId,
    containerTestId,
    size = 'xs',
}) => {
    const { t } = useTranslation();

    const sizeClass =
        size === 'sm'
            ? 'px-2.5 py-0.5 rounded-full text-[10px] font-bold uppercase tracking-wider border whitespace-nowrap shrink-0'
            : 'inline-flex items-center px-1.5 py-0.5 rounded-md text-[10px] font-bold tracking-wide border whitespace-nowrap shrink-0';

    if (!enabled || method === 'none') {
        if (!showDisabled) return null;
        return (
            <span
                data-testid={containerTestId ?? scopeTestId}
                className={`${sizeClass} bg-gray-100 text-gray-600 border-gray-200`}
            >
                {t('settings.pinBadgeDisabled')}
            </span>
        );
    }

    const methodLabel =
        method === 'biometric' ? t('auth.biometricBadge') : t('auth.pinBadge');

    return (
        <span
            data-testid={containerTestId}
            className="inline-flex items-center gap-1.5 flex-wrap"
        >
            {showScope && (
                <span
                    data-testid={scopeTestId}
                    className={`${sizeClass} bg-sky-50 text-sky-800 border-sky-200`}
                >
                    {t('auth.everydayModeBadge')}
                </span>
            )}
            {showMethod && (
                <span
                    data-testid={methodTestId}
                    className={`${sizeClass} bg-emerald-50 text-emerald-700 border-emerald-200`}
                >
                    {methodLabel}
                </span>
            )}
        </span>
    );
};
