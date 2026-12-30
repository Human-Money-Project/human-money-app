// src/components/marketplace/SearchOriginModal.tsx
import React, { useEffect, useMemo, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Check, Copy, MapPin, Navigation, RotateCcw, Search } from 'lucide-react';
import { ModalShell } from '../ui/ModalShell';
import { Button } from '../ui/Button';
import { Input } from '../ui/Input';
import { GeoPlaceAnchor, GeoPlacePicker } from '../geo/GeoPlacePicker';
import { LocationErrorNotice } from '../geo/LocationErrorNotice';
import { OfflineGeoMapPreview } from '../geo/OfflineGeoMapPreview';
import {
    DEFAULT_GEO_RADIUS_KM,
    GeoLocationError,
    getCurrentDeviceCoordinates,
    isAbortError,
    isGeoLocationError,
} from '../../utils/geoUtils';
import { findNearestOfflineCity } from '../../utils/offlineGeoMap';
import {
    MarketSearchOrigin,
    MarketSearchOriginSource,
    formatSearchOriginCoords,
    resolveSearchOriginLabelFromGps,
} from '../../utils/marketSearchOrigin';
import { copyToClipboard } from '../../utils/clipboard';
import { translateError } from '../../utils/errorHelper';

export interface SearchOriginModalProps {
    isOpen: boolean;
    onClose: () => void;
    effectiveOrigin: MarketSearchOrigin | null;
    /** True when the effective origin is stored locally for this profile (allows reset). */
    hasStoredOrigin: boolean;
    /** True when the user's public profile currently has no geo regions (`profile.geo` empty). */
    profileGeoEmpty: boolean;
    countryHint?: string;
    onSaveOrigin: (origin: MarketSearchOrigin) => boolean | void;
    onResetOrigin?: () => void;
    onApplyAsPrimaryRegion?: (origin: MarketSearchOrigin) => Promise<void>;
}

const SOURCE_LABEL_KEYS: Record<MarketSearchOriginSource, { key: string; fallback: string }> = {
    gps: { key: 'marketplace.searchOrigin.sourceGps', fallback: 'GPS' },
    manual: { key: 'marketplace.searchOrigin.sourceManual', fallback: 'Manuell' },
    card: { key: 'marketplace.searchOrigin.sourceCard', fallback: 'Aus Hauptstandort' },
};

/**
 * Formats a concise human-readable label for a local marketplace search origin.
 */
export function formatSearchOriginPlaceLabel(origin: MarketSearchOrigin | null): string | null {
    if (!origin) return null;
    if (origin.label?.trim()) {
        return origin.label.trim().split(',')[0].trim() || origin.label.trim();
    }
    const nearest = findNearestOfflineCity(origin.lat, origin.lon);
    if (nearest && nearest.distanceKm <= 160) {
        return nearest.name;
    }
    return formatSearchOriginCoords(origin);
}

/**
 * Strictly local marketplace `Suchort` dialog reusing `ModalShell`, `GeoPlacePicker`,
 * and `OfflineGeoMapPreview` (marker-only). Never modifies `profile.geo` unless the
 * user explicitly clicks "Als Hauptstandort übernehmen".
 */
export const SearchOriginModal: React.FC<SearchOriginModalProps> = ({
    isOpen,
    onClose,
    effectiveOrigin,
    hasStoredOrigin,
    profileGeoEmpty,
    countryHint,
    onSaveOrigin,
    onResetOrigin,
    onApplyAsPrimaryRegion,
}) => {
    const { t } = useTranslation();
    const [showPicker, setShowPicker] = useState(false);
    const [pickerInlineHint, setPickerInlineHint] = useState<string | null>(null);
    const [isLocating, setIsLocating] = useState(false);
    const [gpsError, setGpsError] = useState<string | GeoLocationError | null>(null);
    const [copied, setCopied] = useState(false);
    const [copyFallbackVisible, setCopyFallbackVisible] = useState(false);
    const [isApplyingPrimary, setIsApplyingPrimary] = useState(false);
    const [applyError, setApplyError] = useState<string | null>(null);

    const isMountedRef = useRef(true);
    const wasOpenRef = useRef(false);
    const gpsSeqRef = useRef(0);
    const gpsAbortRef = useRef<AbortController | null>(null);
    const copyTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
    const fallbackInputRef = useRef<HTMLInputElement | null>(null);

    useEffect(() => {
        isMountedRef.current = true;
        return () => {
            isMountedRef.current = false;
            gpsSeqRef.current += 1;
            gpsAbortRef.current?.abort();
            gpsAbortRef.current = null;
            if (copyTimerRef.current) {
                clearTimeout(copyTimerRef.current);
            }
        };
    }, []);

    useEffect(() => {
        if (!isOpen) {
            wasOpenRef.current = false;
            gpsSeqRef.current += 1;
            gpsAbortRef.current?.abort();
            gpsAbortRef.current = null;
            setIsLocating(false);
            setGpsError(null);
            setPickerInlineHint(null);
            setCopied(false);
            setCopyFallbackVisible(false);
            setApplyError(null);
            return;
        }
        // Only initialize picker visibility on closed -> open transition so background refreshes
        // that recreate `effectiveOrigin` never close an in-progress search.
        if (!wasOpenRef.current) {
            wasOpenRef.current = true;
            setShowPicker(!effectiveOrigin);
        }
    }, [isOpen, effectiveOrigin]);

    useEffect(() => {
        if (copyFallbackVisible) {
            fallbackInputRef.current?.select?.();
        }
    }, [copyFallbackVisible]);

    const placeLabel = useMemo(
        () => formatSearchOriginPlaceLabel(effectiveOrigin),
        [effectiveOrigin],
    );
    const formattedCoords = effectiveOrigin ? formatSearchOriginCoords(effectiveOrigin) : '';
    const sourceMeta = effectiveOrigin ? SOURCE_LABEL_KEYS[effectiveOrigin.source] : null;

    const handleRefreshGps = async () => {
        const seq = ++gpsSeqRef.current;
        gpsAbortRef.current?.abort();
        const controller =
            typeof AbortController !== 'undefined' ? new AbortController() : null;
        gpsAbortRef.current = controller;

        setIsLocating(true);
        setGpsError(null);
        setPickerInlineHint(null);
        setCopyFallbackVisible(false);
        try {
            const coords = await getCurrentDeviceCoordinates({
                mode: 'region',
                ...(controller ? { signal: controller.signal } : {}),
            });
            if (!isMountedRef.current || gpsSeqRef.current !== seq) return;
            const resolvedLabel = resolveSearchOriginLabelFromGps(coords.lat, coords.lon);
            const saved = onSaveOrigin({
                lat: coords.lat,
                lon: coords.lon,
                ...(resolvedLabel ? { label: resolvedLabel } : {}),
                source: 'gps',
            });
            if (saved !== false) {
                setShowPicker(false);
            }
        } catch (err) {
            if (!isMountedRef.current || gpsSeqRef.current !== seq || isAbortError(err)) return;
            setGpsError(isGeoLocationError(err) ? err : translateError(err, t));
            // Auto-open place picker WITHOUT autofocus so Android keyboard never hides settings button.
            setShowPicker(true);
            setPickerInlineHint(
                t(
                    'marketplace.searchOrigin.gpsFallbackHint',
                    'GPS nicht verfügbar — Ort oder PLZ eingeben.',
                ),
            );
        } finally {
            if (gpsAbortRef.current === controller) {
                gpsAbortRef.current = null;
            }
            if (isMountedRef.current && gpsSeqRef.current === seq) {
                setIsLocating(false);
            }
        }
    };

    const handleCopyCoords = async () => {
        if (!formattedCoords) return;
        const ok = await copyToClipboard(formattedCoords);
        if (!isMountedRef.current) return;
        if (ok) {
            setCopyFallbackVisible(false);
            setCopied(true);
            if (copyTimerRef.current) {
                clearTimeout(copyTimerRef.current);
            }
            copyTimerRef.current = setTimeout(() => {
                if (isMountedRef.current) {
                    setCopied(false);
                }
            }, 2000);
        } else {
            setCopied(false);
            setCopyFallbackVisible(true);
        }
    };

    const handleSelectAnchor = (anchor: GeoPlaceAnchor) => {
        setGpsError(null);
        setPickerInlineHint(null);
        setCopyFallbackVisible(false);
        const saved = onSaveOrigin({
            lat: anchor.lat,
            lon: anchor.lon,
            label: anchor.label,
            source: anchor.source === 'gps' ? 'gps' : 'manual',
        });
        if (saved !== false) {
            setShowPicker(false);
        }
    };

    const handleApplyPrimary = async () => {
        if (!effectiveOrigin || !onApplyAsPrimaryRegion || isApplyingPrimary) return;
        setIsApplyingPrimary(true);
        setApplyError(null);
        try {
            await onApplyAsPrimaryRegion(effectiveOrigin);
        } catch (err) {
            if (isMountedRef.current) {
                setApplyError(translateError(err, t));
            }
        } finally {
            if (isMountedRef.current) {
                setIsApplyingPrimary(false);
            }
        }
    };

    return (
        <ModalShell
            isOpen={isOpen}
            onClose={onClose}
            maxWidth="lg"
            bodyClassName="px-3 sm:px-5 py-3 space-y-3"
            title={
                <div className="flex items-center gap-2">
                    <div className="w-8 h-8 rounded-xl bg-theme-primary/10 text-theme-primary flex items-center justify-center">
                        <MapPin size={16} />
                    </div>
                    <div>
                        <h2 className="text-sm sm:text-base font-bold text-theme-secondary">
                            {t('marketplace.searchOrigin.title', 'Suchort für den Marktplatz')}
                        </h2>
                        <p className="text-[11px] text-theme-light">
                            {t(
                                'marketplace.searchOrigin.subtitle',
                                'Wird nur lokal für deine Entfernungen & Umkreissuche gespeichert.',
                            )}
                        </p>
                    </div>
                </div>
            }
            footer={
                <div className="flex items-center justify-end gap-2">
                    <Button type="button" variant="secondary" size="sm" onClick={onClose}>
                        {t('common.done', 'Fertig')}
                    </Button>
                </div>
            }
        >
            <div data-testid="search-origin-modal" className="space-y-3">
                {effectiveOrigin && (
                    <div className="rounded-xl bg-bg-app/60 border border-theme-subtle overflow-hidden">
                        <div className="p-2.5 space-y-2">
                            <div className="flex items-center justify-between gap-2 flex-wrap">
                                <div className="min-w-0">
                                    <p
                                        className="text-[11px] text-theme-light font-medium"
                                        data-testid="search-origin-source"
                                    >
                                        {t(
                                            'marketplace.searchOrigin.assumedLabel',
                                            'Angenommener Suchort · {{source}}',
                                            {
                                                source: sourceMeta
                                                    ? t(sourceMeta.key, sourceMeta.fallback)
                                                    : '',
                                            },
                                        )}
                                    </p>
                                    <p
                                        className="text-sm font-bold text-theme-secondary truncate"
                                        data-testid="search-origin-place-label"
                                    >
                                        {placeLabel}
                                    </p>
                                </div>
                                <span
                                    className="text-[11px] font-mono text-theme-light shrink-0"
                                    data-testid="search-origin-coords"
                                >
                                    {formattedCoords}
                                </span>
                            </div>

                            <div className="flex flex-wrap items-center gap-2">
                                <Button
                                    type="button"
                                    size="xs"
                                    variant="outline"
                                    disabled={isLocating}
                                    onClick={() => void handleRefreshGps()}
                                    data-testid="search-origin-gps-btn"
                                >
                                    <Navigation size={12} className="mr-1 text-theme-primary shrink-0" />
                                    {t('marketplace.searchOrigin.refreshGpsBtn', 'Aktualisieren (GPS)')}
                                </Button>

                                <Button
                                    type="button"
                                    size="xs"
                                    variant="outline"
                                    onClick={() => void handleCopyCoords()}
                                    data-testid="search-origin-copy-coords-btn"
                                >
                                    {copied ? (
                                        <Check size={12} className="mr-1 text-emerald-600 shrink-0" />
                                    ) : (
                                        <Copy size={12} className="mr-1 text-theme-primary shrink-0" />
                                    )}
                                    {copied
                                        ? t('common.copied', 'Kopiert!')
                                        : t('marketplace.searchOrigin.copyCoordsBtn', 'Koordinaten kopieren')}
                                </Button>

                                <Button
                                    type="button"
                                    size="xs"
                                    variant="outline"
                                    onClick={() => setShowPicker((v) => !v)}
                                    data-testid="search-origin-change-place-btn"
                                >
                                    <Search size={12} className="mr-1 text-theme-primary shrink-0" />
                                    {t('marketplace.searchOrigin.changePlaceBtn', 'Anderen Ort wählen')}
                                </Button>

                                {hasStoredOrigin && onResetOrigin && (
                                    <Button
                                        type="button"
                                        size="xs"
                                        variant="outline"
                                        onClick={() => {
                                            setGpsError(null);
                                            setPickerInlineHint(null);
                                            onResetOrigin();
                                        }}
                                        data-testid="search-origin-reset-btn"
                                    >
                                        <RotateCcw size={12} className="mr-1 text-theme-light shrink-0" />
                                        {t('marketplace.searchOrigin.resetBtn', 'Zurücksetzen')}
                                    </Button>
                                )}
                            </div>

                            {copyFallbackVisible && (
                                <div className="space-y-1 pt-0.5" data-testid="search-origin-copy-fallback">
                                    <p className="text-[11px] text-theme-light">
                                        {t(
                                            'marketplace.searchOrigin.copyFallbackHint',
                                            'Zwischenablage nicht verfügbar — hier direkt kopieren:',
                                        )}
                                    </p>
                                    <Input
                                        ref={fallbackInputRef}
                                        readOnly
                                        value={formattedCoords}
                                        onFocus={(e) => e.currentTarget.select()}
                                        className="font-mono text-xs bg-white"
                                        data-testid="search-origin-copy-fallback-input"
                                    />
                                </div>
                            )}
                        </div>

                        <OfflineGeoMapPreview
                            circles={[
                                {
                                    lat: effectiveOrigin.lat,
                                    lon: effectiveOrigin.lon,
                                    radiusKm: DEFAULT_GEO_RADIUS_KM,
                                },
                            ]}
                            markerOnly
                            flush
                            height={200}
                            showAnchorLegend={false}
                        />
                    </div>
                )}

                {!effectiveOrigin && (
                    <div className="flex flex-wrap items-center gap-2">
                        <Button
                            type="button"
                            size="xs"
                            variant="outline"
                            disabled={isLocating}
                            onClick={() => void handleRefreshGps()}
                            data-testid="search-origin-gps-btn"
                        >
                            <Navigation size={12} className="mr-1 text-theme-primary shrink-0" />
                            {t('marketplace.searchOrigin.refreshGpsBtn', 'Aktualisieren (GPS)')}
                        </Button>
                    </div>
                )}

                {isLocating && (
                    <p data-testid="search-origin-locating" className="text-[11px] text-theme-light italic">
                        {t('profile.locatingInProgress', 'Wird ermittelt...')}
                    </p>
                )}

                <LocationErrorNotice error={gpsError} testId="search-origin-gps-error" />

                {showPicker && (
                    <div
                        className="p-2.5 rounded-xl bg-white border border-theme-subtle space-y-2"
                        data-testid="search-origin-picker"
                    >
                        <GeoPlacePicker
                            countryHint={countryHint}
                            showGpsButton={false}
                            onSelectAnchor={handleSelectAnchor}
                            inlineHint={pickerInlineHint}
                            errorTestId="search-origin-search-error"
                            locatingTestId="search-origin-search-locating"
                        />
                    </div>
                )}

                {profileGeoEmpty && (
                    <div
                        className="p-2.5 rounded-xl bg-sky-50 border border-sky-200 flex flex-wrap items-center justify-between gap-2"
                        data-testid="search-origin-local-only-banner"
                    >
                        <p className="text-[11px] text-sky-900 leading-snug">
                            {t('marketplace.searchOrigin.localOnlyNotice', 'Nur für deine Suche gespeichert.')}
                        </p>
                        {effectiveOrigin && onApplyAsPrimaryRegion && (
                            <Button
                                type="button"
                                size="xs"
                                variant="outline"
                                disabled={isApplyingPrimary}
                                onClick={() => void handleApplyPrimary()}
                                className="bg-white"
                                data-testid="search-origin-apply-primary-btn"
                            >
                                <MapPin size={12} className="mr-1 text-theme-primary shrink-0" />
                                {t(
                                    'marketplace.searchOrigin.applyAsPrimaryBtn',
                                    'Als Hauptstandort übernehmen',
                                )}
                            </Button>
                        )}
                    </div>
                )}

                {applyError && (
                    <p
                        className="text-[11px] text-rose-700 bg-rose-50 border border-rose-200 rounded-lg px-2.5 py-1.5"
                        data-testid="search-origin-apply-error"
                    >
                        {applyError}
                    </p>
                )}
            </div>
        </ModalShell>
    );
};
