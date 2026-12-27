// src/components/geo/LocationErrorNotice.tsx
import React from 'react';
import { useTranslation } from 'react-i18next';
import { Settings } from 'lucide-react';
import { Button } from '../ui/Button';
import { translateError } from '../../utils/errorHelper';
import {
    GeoLocationError,
    GeoLocationErrorCode,
    canOpenAndroidSettings,
    isGeoLocationError,
    openAndroidSettings,
} from '../../utils/androidLocation';

const GEO_ERROR_I18N_KEYS: Record<GeoLocationErrorCode, string> = {
    locationDisabled: 'profile.geo.error.locationDisabled',
    permissionDenied: 'profile.geo.error.permissionDenied',
    permissionBlocked: 'profile.geo.error.permissionBlocked',
    exactNeedsFinePermission: 'profile.geo.error.exactNeedsFinePermission',
    coarseOnlyUnavailable: 'profile.geo.error.coarseOnlyUnavailable',
    timeout: 'profile.geo.error.timeout',
    unavailable: 'profile.geo.error.unavailable',
    unsupported: 'profile.geo.error.unsupported',
};

const APP_SETTINGS_ERROR_CODES = new Set<GeoLocationErrorCode>([
    'permissionBlocked',
    'exactNeedsFinePermission',
    'coarseOnlyUnavailable',
]);

export interface LocationErrorNoticeProps {
    error: string | GeoLocationError | null;
    testId: string;
}

/**
 * Displays a localized location or geocoding error with at most one calm
 * Android settings action button when the user needs to enable location or
 * unblock/upgrade the permission.
 */
export const LocationErrorNotice: React.FC<LocationErrorNoticeProps> = ({ error, testId }) => {
    const { t } = useTranslation();

    if (!error) return null;

    const isGeoErr = isGeoLocationError(error);
    const message = isGeoErr
        ? t(GEO_ERROR_I18N_KEYS[error.code], error.message)
        : translateError(error, t);

    let settingsTarget: 'location' | 'app_permissions' | null = null;
    if (isGeoErr && canOpenAndroidSettings()) {
        if (error.code === 'locationDisabled') {
            settingsTarget = 'location';
        } else if (APP_SETTINGS_ERROR_CODES.has(error.code)) {
            settingsTarget = 'app_permissions';
        }
    }

    return (
        <div
            data-testid={testId}
            className="text-xs text-rose-700 bg-rose-50 p-2 rounded-lg border border-rose-200 space-y-1.5"
        >
            <p className="leading-relaxed">{message}</p>
            {settingsTarget && (
                <Button
                    type="button"
                    size="xs"
                    variant="outline"
                    data-testid="location-open-settings-btn"
                    onClick={() => {
                        openAndroidSettings(settingsTarget);
                    }}
                    className="inline-flex items-center gap-1.5 bg-white"
                >
                    <Settings size={12} className="text-theme-primary shrink-0" />
                    <span>
                        {settingsTarget === 'location'
                            ? t('profile.geo.openLocationSettingsBtn', 'Standort-Einstellungen öffnen')
                            : t('profile.geo.openAppSettingsBtn', 'App-Berechtigungen öffnen')}
                    </span>
                </Button>
            )}
        </div>
    );
};
