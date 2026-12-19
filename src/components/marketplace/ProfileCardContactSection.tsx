// src/components/marketplace/ProfileCardContactSection.tsx
import React from 'react';
import { useTranslation } from 'react-i18next';
import { Mail, MapPin, Search, Info } from 'lucide-react';
import { CardFieldVisibility, FrontendUserProfile } from '../../types';
import { Advanced } from '../ui/Advanced';
import { Button } from '../ui/Button';
import { Input } from '../ui/Input';
import { CoordinatePrecision } from '../../utils/geoUtils';
import { GeoRegionEditor } from '../geo/GeoRegionEditor';
import { FieldVisibilityIndicator } from './ProfileCardVisibilitySection';
import type { CoordNotice } from './useProfileCardEditor';
import type { ReachHops } from '../settings/ReachChainSelector';

export interface ProfileCardContactSectionProps {
    profile: FrontendUserProfile;
    visibility: CardFieldVisibility;
    published: boolean;
    maxHops: ReachHops;
    coordPrecision: CoordinatePrecision;
    coordNotice?: CoordNotice | null;
    isLocating: boolean;
    geoError: string | null;
    onProfileChange: React.Dispatch<React.SetStateAction<FrontendUserProfile>>;
    onCycleVisibility: (key: keyof CardFieldVisibility) => void;
    onPrecisionChange: (precision: CoordinatePrecision) => void;
    onGeoChange: (nextGeo: string[]) => void;
    onCoordinatesChange?: (coordinates: string) => void;
    onFetchGps: () => void;
    onGeocodeAddress: () => void;
    onHideCityAndZip?: () => void;
}

/**
 * Prominent address-independent GeoRegionEditor, Address (incl. country), Expert GPS coordinate lookup, and contact section.
 */
export const ProfileCardContactSection: React.FC<ProfileCardContactSectionProps> = ({
    profile,
    visibility,
    published,
    maxHops,
    coordPrecision,
    coordNotice = null,
    isLocating,
    geoError,
    onProfileChange,
    onCycleVisibility,
    onPrecisionChange,
    onGeoChange,
    onCoordinatesChange,
    onFetchGps,
    onGeocodeAddress,
    onHideCityAndZip,
}) => {
    const { t } = useTranslation();

    return (
        <>
            <div className="space-y-4 pt-4 border-t border-theme-subtle/60">
                <GeoRegionEditor
                    geo={profile.geo || []}
                    onChange={onGeoChange}
                    addressForShortcut={profile.address}
                />
                <p className="text-[11px] text-theme-light leading-snug">
                    {t(
                        'marketplace.geoCardPrimaryRegionHint',
                        'Diese Region zeigt anderen, wo du aktiv bist. Für die genaue Umkreissuche unten optional einen Ort setzen.',
                    )}
                </p>

                <div className="flex items-center justify-between border-b border-theme-subtle pb-2 pt-2">
                    <h3 className="text-xs font-black uppercase tracking-wider text-theme-secondary flex items-center gap-2">
                        <MapPin size={14} className="text-theme-primary" />
                        <span>{t('marketplace.sectionAddress', 'Adresse')}</span>
                    </h3>
                </div>

                <div className="space-y-1.5">
                    <div className="flex flex-wrap items-center justify-between gap-x-2 gap-y-1">
                        <label className="text-[11px] font-bold text-theme-secondary">
                            {t('profile.city', 'Ort & PLZ')}
                        </label>
                        <FieldVisibilityIndicator field="city" visibility={visibility} published={published} maxHops={maxHops} onCycle={onCycleVisibility} />
                    </div>
                    <div className="grid grid-cols-1 sm:grid-cols-3 gap-2">
                        <Input
                            placeholder={t('profile.zipCode', 'PLZ')}
                            value={profile.address?.zipCode || ''}
                            maxLength={20}
                            onChange={(e) =>
                                onProfileChange({
                                    ...profile,
                                    address: { ...profile.address, zipCode: e.target.value },
                                })
                            }
                        />
                        <Input
                            placeholder={t('profile.city', 'Ort')}
                            value={profile.address?.city || ''}
                            maxLength={80}
                            onChange={(e) =>
                                onProfileChange({
                                    ...profile,
                                    address: { ...profile.address, city: e.target.value },
                                })
                            }
                        />
                        <Input
                            placeholder={t('profile.country', 'Land')}
                            value={profile.address?.country || ''}
                            maxLength={60}
                            data-testid="profile-country-input"
                            onChange={(e) =>
                                onProfileChange({
                                    ...profile,
                                    address: { ...profile.address, country: e.target.value },
                                })
                            }
                        />
                    </div>
                </div>

                <div className="space-y-1.5">
                    <div className="flex flex-wrap items-center justify-between gap-x-2 gap-y-1">
                        <label className="text-[11px] font-bold text-theme-secondary">
                            {t('profile.street', 'Straße & Hausnummer')}
                        </label>
                        <FieldVisibilityIndicator field="street" visibility={visibility} published={published} maxHops={maxHops} onCycle={onCycleVisibility} />
                    </div>
                    <div className="grid grid-cols-3 gap-2">
                        <div className="col-span-2">
                            <Input
                                placeholder={t('profile.street', 'Straße')}
                                value={profile.address?.street || ''}
                                maxLength={100}
                                onChange={(e) =>
                                    onProfileChange({
                                        ...profile,
                                        address: { ...profile.address, street: e.target.value },
                                    })
                                }
                            />
                        </div>
                        <Input
                            placeholder={t('profile.houseNumber', 'Nr.')}
                            value={profile.address?.houseNumber || ''}
                            maxLength={20}
                            onChange={(e) =>
                                onProfileChange({
                                    ...profile,
                                    address: { ...profile.address, houseNumber: e.target.value },
                                })
                            }
                        />
                    </div>
                </div>

                {isLocating && (
                    <p
                        data-testid="profile-coords-locating"
                        className="text-[11px] text-theme-light italic"
                    >
                        {t('profile.locatingInProgress', 'Wird ermittelt...')}
                    </p>
                )}

                {geoError && (
                    <p
                        data-testid="profile-coords-error"
                        className="text-xs text-rose-600 bg-rose-50 p-2 rounded-lg border border-rose-200"
                    >
                        {geoError}
                    </p>
                )}

                <Advanced>
                    <div className="space-y-2">
                        <div className="flex flex-wrap items-center justify-between gap-x-2 gap-y-1">
                            <label className="text-[11px] font-bold text-theme-secondary">
                                {t('profile.coordinates', 'GPS-Koordinaten')}
                            </label>
                            <FieldVisibilityIndicator field="coordinates" visibility={visibility} published={published} maxHops={maxHops} onCycle={onCycleVisibility} />
                        </div>

                        <div className="flex flex-col sm:flex-row gap-2">
                            <div className="flex-1">
                                <Input
                                    placeholder="48.14, 11.58"
                                    value={profile.coordinates || ''}
                                    maxLength={60}
                                    onChange={(e) =>
                                        onCoordinatesChange
                                            ? onCoordinatesChange(e.target.value)
                                            : onProfileChange({
                                                  ...profile,
                                                  coordinates: e.target.value,
                                              })
                                    }
                                    data-testid="profile-coordinates-input"
                                />
                            </div>
                            <select
                                value={coordPrecision}
                                onChange={(e) => onPrecisionChange(Number(e.target.value) as CoordinatePrecision)}
                                className="px-2.5 py-1.5 rounded-xl text-xs font-medium bg-white border border-theme-subtle text-theme-secondary shrink-0 focus:outline-none focus:ring-2 focus:ring-theme-primary/30 cursor-pointer"
                                data-testid="coord-precision-select"
                                title={t('profile.coordPrecisionTooltip', 'Genauigkeit der Koordinaten')}
                            >
                                <option value={2}>{t('profile.coordPrecision2', 'Ungefähr (~1 km, empfohlen)')}</option>
                                <option value={3}>
                                    {t('profile.coordPrecision3Direct', 'Mittel (~100 m) – nur direkt')}
                                </option>
                                <option value={4}>
                                    {t('profile.coordPrecision4Direct', 'Exakt (~10 m) – nur direkt')}
                                </option>
                            </select>
                        </div>

                        {coordNotice && (
                            <div
                                className="p-2.5 rounded-xl bg-sky-50 border border-sky-200 text-sky-900 text-xs leading-relaxed flex items-start gap-2"
                                data-testid="coord-auto-switch-notice"
                            >
                                <Info size={14} className="shrink-0 mt-0.5 text-sky-600" />
                                <span>
                                    {coordNotice === 'autoSwitchedToDirect'
                                        ? t(
                                              'profile.coordAutoSwitchedToDirectNotice',
                                              'Zum Schutz deines Standorts automatisch auf „Nur direkt“ umgestellt (wird nicht weitergereicht).',
                                          )
                                        : t(
                                              'profile.coordPresetResetToCoarseNotice',
                                              'Durch die Vorlage wieder auf ~1 km (Alle) zurückgesetzt.',
                                          )}
                                </span>
                            </div>
                        )}

                        <div className="flex flex-wrap items-center gap-2">
                            <Button
                                type="button"
                                size="xs"
                                variant="outline"
                                disabled={isLocating}
                                onClick={onFetchGps}
                                data-testid="fetch-gps-btn"
                                className="flex items-center gap-1.5"
                            >
                                <MapPin size={12} className="text-theme-primary" />
                                <span>{t('profile.gpsButton', 'GPS')}</span>
                            </Button>

                            <Button
                                type="button"
                                size="xs"
                                variant="outline"
                                disabled={isLocating || (!profile.address?.city?.trim() && !profile.address?.zipCode?.trim())}
                                onClick={onGeocodeAddress}
                                data-testid="geocode-address-btn"
                                className="flex items-center gap-1.5"
                            >
                                <Search size={12} className="text-theme-primary" />
                                <span>{t('profile.autoAddressButton', 'Aus Ort ermitteln')}</span>
                            </Button>
                        </div>

                        {coordPrecision === 2 ? (
                            <div className="space-y-1.5">
                                <p
                                    className="text-[11px] text-theme-light leading-relaxed"
                                    data-testid="coord-coarse-osm-note"
                                >
                                    {t(
                                        'marketplace.coordCoarseOsmNote',
                                        'Bei „Aus Ort ermitteln“ im ~1-km-Modus werden nur PLZ, Ort und Land bei OpenStreetMap abgefragt (ohne Straße/Hausnummer).',
                                    )}
                                </p>
                                <div
                                    className="p-2.5 rounded-xl bg-sky-500/10 border border-sky-500/20 text-sky-950 text-xs leading-relaxed flex flex-col gap-2"
                                    data-testid="coord-coarse-hint"
                                >
                                    <span>
                                        {t(
                                            'marketplace.coordCoarseInaccuracyHint',
                                            'ℹ️ Hinweis (~1 km): Aus Ort/PLZ ermittelte oder gerundete Koordinaten können ungenau sein. Wenn Koordinaten eingetragen sind, kannst du PLZ und Ort ausblenden.',
                                        )}
                                    </span>
                                    {profile.coordinates?.trim() && visibility.city !== 'nobody' && onHideCityAndZip && (
                                        <div>
                                            <Button
                                                type="button"
                                                size="xs"
                                                variant="outline"
                                                onClick={onHideCityAndZip}
                                                data-testid="hide-city-zip-btn"
                                            >
                                                {t('marketplace.hideCityAndZipBtn', 'PLZ & Ort ausblenden')}
                                            </Button>
                                        </div>
                                    )}
                                </div>
                            </div>
                        ) : (
                            <div
                                className="p-2.5 rounded-xl bg-amber-500/10 border border-amber-500/25 text-amber-950 text-xs leading-relaxed"
                                data-testid="coord-osm-precise-notice"
                            >
                                {t(
                                    'marketplace.coordOsmPreciseNotice',
                                    'ℹ️ Hinweis (OpenStreetMap): Wenn du bei diesem kleineren Radius „Aus Ort ermitteln“ wählst, werden auch Straße und Hausnummer zur genauen Koordinatensuche an OpenStreetMap (Nominatim) übertragen.',
                                )}
                            </div>
                        )}

                        {(!profile.coordinates?.trim() || visibility.coordinates === 'nobody') && (
                            <div
                                className="p-2.5 rounded-xl bg-amber-500/10 border border-amber-500/20 text-amber-950 text-xs leading-relaxed"
                                data-testid="coordinates-recommended-hint"
                            >
                                {t(
                                    'marketplace.coordinatesRecommendedHint',
                                    '💡 Empfohlen für lokale Angebote: Trage deinen ungefähren Standort (~1 km Schutz) ein, damit Nachbarn deine Angebote im Umkreis finden können.',
                                )}
                            </div>
                        )}
                    </div>
                </Advanced>
            </div>

            <div className="space-y-4 pt-4 border-t border-theme-subtle/60">
                <div className="flex items-center justify-between border-b border-theme-subtle pb-2">
                    <h3 className="text-xs font-black uppercase tracking-wider text-theme-secondary flex items-center gap-2">
                        <Mail size={14} className="text-theme-primary" />
                        <span>{t('marketplace.sectionContact', 'Kontakt')}</span>
                    </h3>
                </div>

                <div className="space-y-1.5">
                    <div className="flex flex-wrap items-center justify-between gap-x-2 gap-y-1">
                        <label className="text-[11px] font-bold text-theme-secondary">
                            {t('profile.email', 'E-Mail')}
                        </label>
                        <FieldVisibilityIndicator field="email" visibility={visibility} published={published} maxHops={maxHops} onCycle={onCycleVisibility} />
                    </div>
                    <Input
                        type="email"
                        placeholder="name@example.org"
                        value={profile.email || ''}
                        maxLength={100}
                        onChange={(e) => onProfileChange({ ...profile, email: e.target.value })}
                    />
                </div>

                <div className="space-y-1.5">
                    <div className="flex flex-wrap items-center justify-between gap-x-2 gap-y-1">
                        <label className="text-[11px] font-bold text-theme-secondary">
                            {t('profile.phone', 'Telefon')}
                        </label>
                        <FieldVisibilityIndicator field="phone" visibility={visibility} published={published} maxHops={maxHops} onCycle={onCycleVisibility} />
                    </div>
                    <Input
                        type="tel"
                        placeholder="+49 ..."
                        value={profile.phone || ''}
                        maxLength={40}
                        onChange={(e) => onProfileChange({ ...profile, phone: e.target.value })}
                    />
                </div>

                <div className="space-y-1.5">
                    <div className="flex flex-wrap items-center justify-between gap-x-2 gap-y-1">
                        <label className="text-[11px] font-bold text-theme-secondary">
                            {t('profile.url', 'Webseite')}
                        </label>
                        <FieldVisibilityIndicator field="url" visibility={visibility} published={published} maxHops={maxHops} onCycle={onCycleVisibility} />
                    </div>
                    <Input
                        placeholder="https://..."
                        value={profile.url || ''}
                        maxLength={200}
                        onChange={(e) => onProfileChange({ ...profile, url: e.target.value })}
                    />
                </div>
            </div>
        </>
    );
};
