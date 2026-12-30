// src/components/geo/GeoPlacePicker.tsx
import React, { useEffect, useMemo, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { MapPin, Navigation, Search, X } from 'lucide-react';
import { Address } from '../../types';
import { Button } from '../ui/Button';
import { Input } from '../ui/Input';
import {
    GeoLocationError,
    NominatimPlaceCandidate,
    getCurrentDeviceCoordinates,
    isAbortError,
    isGeoLocationError,
    searchPlacesNominatim,
} from '../../utils/geoUtils';
import {
    OfflineCity,
    findUniqueExactOfflineCity,
    searchOfflineCities,
} from '../../utils/offlineGeoMap';
import { translateError } from '../../utils/errorHelper';
import { LocationErrorNotice } from './LocationErrorNotice';

export type GeoPlaceAnchorSource = 'offline' | 'online' | 'gps';

export interface GeoPlaceAnchor {
    lat: number;
    lon: number;
    label: string;
    source: GeoPlaceAnchorSource;
}

export interface GeoPlacePendingState {
    hasText: boolean;
    isSearching: boolean;
    query: string;
}

/**
 * Detects pure postal-code-like input (digits, spaces, or hyphens only, at least 2 digits).
 */
export function isPostalCodeQuery(rawQuery: string): boolean {
    const trimmed = rawQuery.trim();
    if (!trimmed || !/^\d[\d\s-]{1,}$/.test(trimmed)) return false;
    return trimmed.replace(/\D/g, '').length >= 2;
}

/**
 * Appends `countryHint` for pure postal-code queries so Nominatim prioritizes the expected country.
 * Leaves queries that already include a comma or country hint unchanged.
 */
export function buildNominatimQuery(rawQuery: string, countryHint?: string): string {
    const trimmed = rawQuery.trim();
    const country = countryHint?.trim();
    if (!trimmed || !country || trimmed.includes(',')) return trimmed;
    if (!isPostalCodeQuery(trimmed)) return trimmed;
    if (trimmed.toLowerCase().includes(country.toLowerCase())) return trimmed;
    return `${trimmed}, ${country}`;
}

export interface GeoPlacePickerProps {
    query?: string;
    onQueryChange?: (nextQuery: string) => void;
    countryHint?: string;
    addressForShortcut?: Address;
    showGpsButton?: boolean;
    onSelectAnchor: (anchor: GeoPlaceAnchor) => void;
    onPendingStateChange?: (pending: GeoPlacePendingState) => void;
    /** Incrementing this counter focuses the search input without forcing autofocus on mount. */
    focusSignal?: number;
    /** When true, focuses and scrolls the search input (used after re-expanding a collapsed section). */
    focusOnRequest?: boolean;
    onFocusConsumed?: () => void;
    inlineHint?: string | null;
    errorTestId?: string;
    locatingTestId?: string;
    children?: React.ReactNode;
}

/**
 * Reusable offline-first place search picker combining instant offline city matching,
 * explicit Enter/button OpenStreetMap Nominatim lookup, and mobile-ready offline GPS.
 */
export const GeoPlacePicker: React.FC<GeoPlacePickerProps> = ({
    query: controlledQuery,
    onQueryChange,
    countryHint,
    addressForShortcut,
    showGpsButton = true,
    onSelectAnchor,
    onPendingStateChange,
    focusSignal = 0,
    focusOnRequest = false,
    onFocusConsumed,
    inlineHint = null,
    errorTestId = 'profile-geo-error',
    locatingTestId = 'profile-geo-locating',
    children,
}) => {
    const { t, i18n } = useTranslation();
    const [internalQuery, setInternalQuery] = useState('');
    const searchQuery = controlledQuery !== undefined ? controlledQuery : internalQuery;
    const setSearchQuery = (next: string) => {
        if (controlledQuery === undefined) {
            setInternalQuery(next);
        }
        onQueryChange?.(next);
    };

    const [onlineCandidates, setOnlineCandidates] = useState<NominatimPlaceCandidate[]>([]);
    const [isSearching, setIsSearching] = useState(false);
    const [localError, setLocalError] = useState<string | GeoLocationError | null>(null);

    const inputRef = useRef<HTMLInputElement | null>(null);
    const isMountedRef = useRef(true);
    const requestSeqRef = useRef(0);
    const abortControllerRef = useRef<AbortController | null>(null);
    const lastFocusSignalRef = useRef(focusSignal);

    useEffect(() => {
        isMountedRef.current = true;
        return () => {
            isMountedRef.current = false;
            requestSeqRef.current += 1;
            abortControllerRef.current?.abort();
            abortControllerRef.current = null;
        };
    }, []);

    useEffect(() => {
        if (focusOnRequest) {
            inputRef.current?.focus();
            inputRef.current?.scrollIntoView?.({ behavior: 'smooth', block: 'center' });
            onFocusConsumed?.();
            return;
        }
        if (focusSignal > 0 && focusSignal !== lastFocusSignalRef.current) {
            lastFocusSignalRef.current = focusSignal;
            inputRef.current?.focus();
            inputRef.current?.scrollIntoView?.({ behavior: 'smooth', block: 'center' });
        }
    }, [focusSignal, focusOnRequest, onFocusConsumed]);

    const trimmedQuery = searchQuery.trim();
    const hasText = trimmedQuery.length > 0;

    useEffect(() => {
        onPendingStateChange?.({ hasText, isSearching, query: searchQuery });
    }, [hasText, isSearching, searchQuery, onPendingStateChange]);

    const cancelPendingSearch = () => {
        requestSeqRef.current += 1;
        abortControllerRef.current?.abort();
        abortControllerRef.current = null;
        setIsSearching(false);
    };

    const offlineMatches: OfflineCity[] = useMemo(
        () => searchOfflineCities(searchQuery, 5),
        [searchQuery],
    );

    const resolvedCountryHint = countryHint?.trim() || addressForShortcut?.country?.trim() || '';
    const hasAddressShortcut = Boolean(
        addressForShortcut?.city?.trim() || addressForShortcut?.zipCode?.trim(),
    );
    const showEmptyOfflineHint =
        trimmedQuery.length >= 2 &&
        offlineMatches.length === 0 &&
        onlineCandidates.length === 0 &&
        !isSearching &&
        !localError;
    const isPlz = isPostalCodeQuery(trimmedQuery);

    const finishWithAnchor = (anchor: GeoPlaceAnchor) => {
        cancelPendingSearch();
        setSearchQuery('');
        setOnlineCandidates([]);
        setLocalError(null);
        onSelectAnchor(anchor);
    };

    const handleClear = () => {
        cancelPendingSearch();
        setSearchQuery('');
        setOnlineCandidates([]);
        setLocalError(null);
        inputRef.current?.focus();
    };

    const handleOnlineSearch = async (queryOverride?: string) => {
        const raw = (queryOverride ?? searchQuery).trim();
        if (!raw) return;
        const effectiveQuery = queryOverride
            ? raw
            : buildNominatimQuery(raw, resolvedCountryHint);

        const seq = ++requestSeqRef.current;
        abortControllerRef.current?.abort();
        const controller = new AbortController();
        abortControllerRef.current = controller;

        setIsSearching(true);
        setLocalError(null);
        setOnlineCandidates([]);
        try {
            const results = await searchPlacesNominatim(effectiveQuery, {
                language: i18n.language,
                limit: 5,
                signal: controller.signal,
            });
            if (!isMountedRef.current || requestSeqRef.current !== seq) return;
            if (results.length === 0) {
                setLocalError(
                    t(
                        'profile.geo.noPlaceFound',
                        'Kein passender Ort gefunden. Bitte prüfe die Schreibweise oder nimm die nächste größere Stadt.',
                    ),
                );
                return;
            }
            if (results.length === 1) {
                finishWithAnchor({
                    lat: results[0].lat,
                    lon: results[0].lon,
                    label: results[0].shortLabel,
                    source: 'online',
                });
                return;
            }
            setOnlineCandidates(results);
        } catch (err) {
            if (!isMountedRef.current || requestSeqRef.current !== seq || isAbortError(err)) return;
            setLocalError(translateError(err, t));
        } finally {
            if (abortControllerRef.current === controller) {
                abortControllerRef.current = null;
            }
            if (isMountedRef.current && requestSeqRef.current === seq) {
                setIsSearching(false);
            }
        }
    };

    const handleUseAddressShortcut = async () => {
        if (!addressForShortcut) return;
        const city = addressForShortcut.city?.trim() || '';
        const zip = addressForShortcut.zipCode?.trim() || '';
        const country = addressForShortcut.country?.trim() || '';
        const parts = [city, zip, country].filter(Boolean);
        if (parts.length === 0) return;

        if (city && !zip) {
            const offline = findUniqueExactOfflineCity(city, country);
            if (offline) {
                const label = offline.countryCode
                    ? `${offline.name}, ${offline.countryCode}`
                    : offline.name;
                finishWithAnchor({
                    lat: offline.lat,
                    lon: offline.lon,
                    label,
                    source: 'offline',
                });
                return;
            }
        }
        await handleOnlineSearch(parts.join(', '));
    };

    const handleUseDeviceGps = async () => {
        const seq = ++requestSeqRef.current;
        abortControllerRef.current?.abort();
        const controller =
            typeof AbortController !== 'undefined' ? new AbortController() : null;
        abortControllerRef.current = controller;

        setIsSearching(true);
        setLocalError(null);
        setOnlineCandidates([]);
        try {
            const coords = await getCurrentDeviceCoordinates({
                mode: 'region',
                ...(controller ? { signal: controller.signal } : {}),
            });
            if (!isMountedRef.current || requestSeqRef.current !== seq) return;
            finishWithAnchor({
                lat: coords.lat,
                lon: coords.lon,
                label: t('profile.geo.gpsRecognized', 'Aktueller Gerätestandort'),
                source: 'gps',
            });
        } catch (err) {
            if (!isMountedRef.current || requestSeqRef.current !== seq || isAbortError(err)) return;
            setLocalError(isGeoLocationError(err) ? err : translateError(err, t));
        } finally {
            if (abortControllerRef.current === controller) {
                abortControllerRef.current = null;
            }
            if (isMountedRef.current && requestSeqRef.current === seq) {
                setIsSearching(false);
            }
        }
    };

    return (
        <div className="space-y-2.5">
            {inlineHint && (
                <p
                    className="text-[11px] text-amber-950 bg-amber-500/10 border border-amber-500/25 rounded-lg px-2.5 py-1.5 leading-snug"
                    data-testid="geo-picker-inline-hint"
                >
                    {inlineHint}
                </p>
            )}

            {/* Search input + explicit online search action */}
            <div className="flex flex-col sm:flex-row sm:items-start gap-2">
                <div className="relative flex-1 min-w-0">
                    <Input
                        ref={inputRef}
                        value={searchQuery}
                        onChange={(e) => {
                            cancelPendingSearch();
                            setSearchQuery(e.target.value);
                            setOnlineCandidates([]);
                            setLocalError(null);
                        }}
                        onKeyDown={(e) => {
                            if (e.key === 'Enter') {
                                e.preventDefault();
                                if (trimmedQuery && !isSearching) {
                                    void handleOnlineSearch();
                                }
                            }
                        }}
                        enterKeyHint="search"
                        placeholder={t('profile.geo.searchPlaceholder', 'Stadt oder PLZ')}
                        maxLength={100}
                        className={hasText || isSearching ? 'pr-9' : undefined}
                        data-testid="geo-place-search-input"
                    />
                    {(hasText || isSearching) && (
                        <button
                            type="button"
                            onClick={handleClear}
                            aria-label={t('profile.geo.clearSearchAria', 'Suche leeren')}
                            data-testid="geo-place-search-clear-btn"
                            className="absolute right-2 top-1/2 -translate-y-1/2 p-1 rounded-full text-theme-light hover:text-theme-secondary hover:bg-bg-app transition-colors cursor-pointer"
                        >
                            <X size={14} />
                        </button>
                    )}
                </div>

                <div className="flex flex-col items-stretch sm:items-center gap-0.5 w-full sm:w-auto shrink-0">
                    <Button
                        type="button"
                        size="xs"
                        variant={hasText ? 'primary' : 'outline'}
                        disabled={isSearching || !hasText}
                        onClick={() => void handleOnlineSearch()}
                        className="max-w-full whitespace-normal w-full sm:w-auto justify-center text-center h-auto min-h-[34px] px-3"
                        data-testid="geo-online-search-btn"
                    >
                        <Search size={12} className={`mr-1 shrink-0 ${hasText ? 'text-white' : 'text-theme-primary'}`} />
                        {t('profile.geo.onlineSearchBtn', 'Ort suchen')}
                    </Button>
                    <span className="text-[10px] text-theme-light text-center leading-tight">
                        {t('profile.geo.onlineSearchHint', 'OpenStreetMap · Online')}
                    </span>
                </div>
            </div>

            {/* Instant offline-miss guidance (with specific PLZ hint) */}
            {showEmptyOfflineHint && (
                <p
                    className="text-[11px] text-sky-900 bg-sky-50 border border-sky-200 rounded-lg px-2.5 py-1.5 leading-snug"
                    data-testid={isPlz ? 'geo-plz-online-hint' : 'geo-offline-empty-hint'}
                >
                    {isPlz
                        ? t(
                              'profile.geo.plzOnlineHint',
                              'PLZ? Tippe auf „Ort suchen“ (online) – oder gib den Stadtnamen offline ein.',
                          )
                        : t(
                              'profile.geo.offlineEmptyHint',
                              'Offline nicht gefunden – tippe auf „Ort suchen“.',
                          )}
                </p>
            )}

            {/* Instant offline city matches (0 network requests) */}
            {offlineMatches.length > 0 && (
                <div className="space-y-1" data-testid="geo-offline-results">
                    <span className="text-[10px] font-bold uppercase tracking-wider text-theme-light">
                        {t('profile.geo.offlineMatchesTitle', 'Sofort offline verfügbar')}
                    </span>
                    <div className="flex flex-wrap gap-1.5">
                        {offlineMatches.map((city) => (
                            <button
                                key={`${city.name}-${city.countryCode}-${city.lat}-${city.lon}`}
                                type="button"
                                data-testid={`geo-offline-city-${city.name}`}
                                onClick={() =>
                                    finishWithAnchor({
                                        lat: city.lat,
                                        lon: city.lon,
                                        label: city.countryCode
                                            ? `${city.name}, ${city.countryCode}`
                                            : city.name,
                                        source: 'offline',
                                    })
                                }
                                className="px-2.5 py-1 rounded-lg bg-bg-app hover:bg-theme-primary/10 border border-theme-subtle hover:border-theme-primary/40 text-xs font-medium text-theme-secondary cursor-pointer"
                            >
                                {city.countryCode ? `${city.name} (${city.countryCode})` : city.name}
                            </button>
                        ))}
                    </div>
                </div>
            )}

            {/* Nominatim disambiguation candidates */}
            {onlineCandidates.length > 0 && (
                <div className="space-y-1" data-testid="geo-online-results">
                    <span className="text-[10px] font-bold uppercase tracking-wider text-theme-light">
                        {t('profile.geo.selectPlaceTitle', 'Bitte passenden Ort auswählen:')}
                    </span>
                    <div className="space-y-1">
                        {onlineCandidates.map((cand, idx) => (
                            <button
                                key={`${cand.lat}-${cand.lon}-${idx}`}
                                type="button"
                                data-testid={`geo-online-candidate-${idx}`}
                                onClick={() =>
                                    finishWithAnchor({
                                        lat: cand.lat,
                                        lon: cand.lon,
                                        label: cand.shortLabel,
                                        source: 'online',
                                    })
                                }
                                className="w-full text-left px-2.5 py-1.5 rounded-lg bg-bg-app/70 hover:bg-theme-primary/10 border border-theme-subtle hover:border-theme-primary/40 text-xs text-theme-secondary cursor-pointer"
                            >
                                <span className="font-semibold block truncate">{cand.shortLabel}</span>
                                <span className="text-[10px] text-theme-light block truncate">{cand.displayName}</span>
                            </button>
                        ))}
                    </div>
                </div>
            )}

            {/* Offline GPS + optional address shortcut */}
            {(showGpsButton || hasAddressShortcut) && (
                <div className="flex flex-wrap items-center gap-2 pt-0.5 min-w-0">
                    {showGpsButton && (
                        <Button
                            type="button"
                            size="xs"
                            variant="outline"
                            disabled={isSearching}
                            onClick={() => void handleUseDeviceGps()}
                            className="max-w-full whitespace-normal w-full sm:w-auto justify-center text-center h-auto"
                            data-testid="geo-gps-btn"
                        >
                            <Navigation size={12} className="mr-1 shrink-0 text-theme-primary" />
                            {t('profile.geo.useDeviceGpsBtn', 'Aktuellen Standort verwenden (GPS · offline)')}
                        </Button>
                    )}

                    {hasAddressShortcut && (
                        <Button
                            type="button"
                            size="xs"
                            variant="outline"
                            disabled={isSearching}
                            onClick={() => void handleUseAddressShortcut()}
                            className="max-w-full whitespace-normal w-full sm:w-auto justify-center text-center h-auto"
                            data-testid="geo-from-address-btn"
                        >
                            <MapPin size={12} className="mr-1 shrink-0 text-theme-primary" />
                            {t('profile.geo.deriveFromCity', 'Aus Profil-Adresse übernehmen')}
                        </Button>
                    )}
                </div>
            )}

            {isSearching && (
                <p data-testid={locatingTestId} className="text-[11px] text-theme-light italic">
                    {t('profile.locatingInProgress', 'Wird ermittelt...')}
                </p>
            )}

            <LocationErrorNotice error={localError} testId={errorTestId} />

            {children}
        </div>
    );
};
