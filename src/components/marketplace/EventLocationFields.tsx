// src/components/marketplace/EventLocationFields.tsx
import React from 'react';
import { useTranslation } from 'react-i18next';
import { ChevronDown, ChevronUp, MapPin, CheckCircle2 } from 'lucide-react';
import { Input } from '../ui/Input';
import { MAX_EVENT_LOCATION_CHARS } from '../../utils/adEventFormat';
import { looksLikeMapUrl, normalizeCoordinates } from '../../utils/geoUtils';

export interface EventLocationFieldsProps {
    eventLocation: string;
    eventCoordinates: string;
    isRemote: boolean;
    coordsOpen: boolean;
    onLocationChange: (value: string) => void;
    onCoordinatesChange: (value: string) => void;
    onToggleCoordsOpen: () => void;
}

/**
 * Optional venue and coordinates/map-link inputs for Event ads.
 * Intentionally omits GPS and home-address fallback to prevent accidental home-address leaks.
 */
export const EventLocationFields: React.FC<EventLocationFieldsProps> = ({
    eventLocation,
    eventCoordinates,
    isRemote,
    coordsOpen,
    onLocationChange,
    onCoordinatesChange,
    onToggleCoordsOpen,
}) => {
    const { t } = useTranslation();

    if (isRemote) {
        return null;
    }

    const locationCharCount = eventLocation.trim().length;
    const trimmedCoords = eventCoordinates.trim();
    const normalizedCoords = trimmedCoords ? normalizeCoordinates(trimmedCoords) : null;
    const isShortOrInvalidMapUrl = Boolean(trimmedCoords && !normalizedCoords && looksLikeMapUrl(trimmedCoords));

    const handleCoordsBlur = () => {
        if (normalizedCoords && trimmedCoords !== normalizedCoords) {
            onCoordinatesChange(normalizedCoords);
        }
    };

    return (
        <div className="space-y-2 pt-2 border-t border-violet-200/70" data-testid="event-location-fields">
            <div className="space-y-1">
                <div className="flex items-center justify-between gap-2">
                    <label
                        htmlFor="ad-event-location"
                        className="text-[11px] font-black text-theme-light uppercase tracking-wider flex items-center gap-1"
                    >
                        <MapPin size={11} className="text-violet-600 shrink-0" aria-hidden="true" />
                        <span>{t('marketplace.adEventLocationLabel', 'Veranstaltungsort (optional)')}</span>
                    </label>
                    <span
                        className={`text-[10px] ${
                            locationCharCount > MAX_EVENT_LOCATION_CHARS ? 'text-rose-600 font-bold' : 'text-theme-light'
                        }`}
                    >
                        {locationCharCount} / {MAX_EVENT_LOCATION_CHARS}
                    </span>
                </div>
                <Input
                    id="ad-event-location"
                    value={eventLocation}
                    onChange={(e) => onLocationChange(e.target.value)}
                    placeholder={t('marketplace.adEventLocationPlaceholder', 'z. B. Café Linde, Marktplatz 3, Musterstadt')}
                    maxLength={MAX_EVENT_LOCATION_CHARS}
                    data-testid="ad-event-location-input"
                />
                <p className="text-[11px] text-theme-light leading-snug">
                    {t(
                        'marketplace.adEventLocationPrivacyHint',
                        'Leer lassen, wenn der Ort erst auf Anfrage geteilt wird. Dein Wohnort aus der Visitenkarte wird bei Terminen nicht übernommen.',
                    )}
                </p>
            </div>

            <div className="space-y-1.5">
                <button
                    type="button"
                    onClick={onToggleCoordsOpen}
                    aria-expanded={coordsOpen}
                    data-testid="ad-event-coords-toggle"
                    className="inline-flex items-center gap-1.5 text-[11px] font-bold text-violet-800 hover:text-violet-950 transition-colors cursor-pointer"
                >
                    {coordsOpen ? <ChevronUp size={13} /> : <ChevronDown size={13} />}
                    <span>{t('marketplace.adEventCoordsToggle', 'Koordinaten hinzufügen (optional)')}</span>
                    {!coordsOpen && normalizedCoords && (
                        <CheckCircle2 size={12} className="text-emerald-600 shrink-0" aria-hidden="true" />
                    )}
                </button>

                {coordsOpen && (
                    <div className="space-y-1.5" data-testid="ad-event-coords-panel">
                        <Input
                            id="ad-event-coordinates"
                            value={eventCoordinates}
                            onChange={(e) => onCoordinatesChange(e.target.value)}
                            onBlur={handleCoordsBlur}
                            placeholder={t(
                                'marketplace.adEventCoordsPlaceholder',
                                'z. B. 48.14, 11.58 oder Karten-Link',
                            )}
                            maxLength={1024}
                            data-testid="ad-event-coordinates-input"
                        />
                        {normalizedCoords ? (
                            <p
                                className="inline-flex items-center gap-1 text-[11px] text-emerald-700 font-medium"
                                data-testid="ad-event-coords-preview"
                            >
                                <CheckCircle2 size={12} className="shrink-0" aria-hidden="true" />
                                <span>
                                    {t('marketplace.adEventCoordsRecognized', 'Erkannt: {{coords}}', {
                                        coords: normalizedCoords,
                                    })}
                                </span>
                            </p>
                        ) : isShortOrInvalidMapUrl ? (
                            <p
                                className="text-[11px] text-amber-800 leading-snug"
                                data-testid="ad-event-coords-shortlink-hint"
                            >
                                {t(
                                    'marketplace.adEventCoordsShortLinkHint',
                                    'In diesem Link stehen keine Koordinaten. Öffne ihn kurz im Browser und kopiere den vollständigen Link – oder tippe die Koordinaten direkt ein.',
                                )}
                            </p>
                        ) : trimmedCoords ? (
                            <p
                                className="text-[11px] text-rose-700 leading-snug"
                                data-testid="ad-event-coords-invalid-hint"
                            >
                                {t(
                                    'marketplace.adEventCoordsInvalidHint',
                                    'Format: Breitengrad, Längengrad (z. B. 48.14, 11.58) oder vollständiger Karten-Link.',
                                )}
                            </p>
                        ) : (
                            <p className="text-[11px] text-theme-light leading-snug">
                                {t(
                                    'marketplace.adEventCoordsHint',
                                    'Für Umkreis-Suche und Karten-Link. Du kannst auch einen Link von OpenStreetMap oder Google Maps einfügen.',
                                )}
                            </p>
                        )}
                    </div>
                )}
            </div>
        </div>
    );
};
