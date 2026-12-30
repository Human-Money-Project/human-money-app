// src/utils/marketSearchOrigin.ts
import { isValidCoordinate } from './geoUtils';
import { findNearestOfflineCity } from './offlineGeoMap';

export type MarketSearchOriginSource = 'gps' | 'manual' | 'card';

export interface MarketSearchOrigin {
    /** Latitude rounded to 3 decimal places (~110 m). */
    lat: number;
    /** Longitude rounded to 3 decimal places (~70-110 m). */
    lon: number;
    label?: string;
    source: MarketSearchOriginSource;
}

const STORAGE_KEY_PREFIX = 'humoco_market_search_origin_';
const VALID_SOURCES = new Set<MarketSearchOriginSource>(['gps', 'manual', 'card']);

function normalizeProfileId(profileId: string | null | undefined): string | null {
    if (typeof profileId !== 'string') return null;
    const trimmed = profileId.trim();
    return trimmed.length > 0 ? trimmed : null;
}

export function getMarketSearchOriginStorageKey(profileId: string | null | undefined): string | null {
    const cleanId = normalizeProfileId(profileId);
    return cleanId ? `${STORAGE_KEY_PREFIX}${cleanId}` : null;
}

/**
 * Rounds coordinates to 3 decimal places (~100 m): accurate enough for km-level
 * marketplace distances while avoiding exact street-address storage on disk.
 */
export function roundSearchOriginCoord(value: number): number {
    const rounded = Math.round(value * 1000) / 1000;
    return rounded === 0 ? 0 : rounded;
}

export function formatSearchOriginCoords(origin: Pick<MarketSearchOrigin, 'lat' | 'lon'>): string {
    return `${roundSearchOriginCoord(origin.lat).toFixed(3)}, ${roundSearchOriginCoord(origin.lon).toFixed(3)}`;
}

/**
 * Resolves a concise, locale-neutral city name for GPS coordinates when a reference city
 * is within 80 km; omits the label otherwise instead of freezing a translated fallback string.
 */
export function resolveSearchOriginLabelFromGps(lat: number, lon: number): string | undefined {
    const nearest = findNearestOfflineCity(lat, lon);
    return nearest && nearest.distanceKm <= 80 ? nearest.name : undefined;
}

/**
 * Reads the strictly local marketplace search origin for a given profile ID.
 * Returns `null` when missing, malformed, or when `profileId` is empty.
 */
export function loadMarketSearchOrigin(profileId: string | null | undefined): MarketSearchOrigin | null {
    const key = getMarketSearchOriginStorageKey(profileId);
    if (!key) return null;
    try {
        const raw = localStorage.getItem(key);
        if (!raw) return null;
        const parsed = JSON.parse(raw) as Partial<MarketSearchOrigin> | null;
        if (!parsed || typeof parsed !== 'object') return null;
        const lat = Number(parsed.lat);
        const lon = Number(parsed.lon);
        if (!isValidCoordinate(lat, lon)) return null;
        const source = parsed.source as MarketSearchOriginSource;
        if (!VALID_SOURCES.has(source)) return null;
        const label = typeof parsed.label === 'string' && parsed.label.trim() ? parsed.label.trim() : undefined;
        return {
            lat: roundSearchOriginCoord(lat),
            lon: roundSearchOriginCoord(lon),
            ...(label ? { label } : {}),
            source,
        };
    } catch {
        return null;
    }
}

/**
 * Saves the strictly local marketplace search origin for a given profile ID,
 * rounding coordinates to 3 decimal places. Refuses to write when `profileId`
 * is empty or coordinates are invalid.
 */
export function saveMarketSearchOrigin(
    profileId: string | null | undefined,
    origin: MarketSearchOrigin,
): MarketSearchOrigin | null {
    const key = getMarketSearchOriginStorageKey(profileId);
    if (!key || !isValidCoordinate(origin.lat, origin.lon) || !VALID_SOURCES.has(origin.source)) {
        return null;
    }
    const cleanLabel = origin.label?.trim();
    const sanitized: MarketSearchOrigin = {
        lat: roundSearchOriginCoord(origin.lat),
        lon: roundSearchOriginCoord(origin.lon),
        ...(cleanLabel ? { label: cleanLabel } : {}),
        source: origin.source,
    };
    try {
        localStorage.setItem(key, JSON.stringify(sanitized));
    } catch {
        // Best-effort storage (e.g. private mode / quota exceeded)
    }
    return sanitized;
}

/**
 * Removes the local marketplace search origin for a given profile ID.
 */
export function clearMarketSearchOrigin(profileId: string | null | undefined): void {
    const key = getMarketSearchOriginStorageKey(profileId);
    if (!key) return;
    try {
        localStorage.removeItem(key);
    } catch {
        // Ignore storage errors
    }
}
