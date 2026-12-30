// src/utils/geoUtils.ts

import { Address } from "../types";
import { withBackgroundLogoutSuppressed } from "./backgroundLogoutGuard";
import {
    GeoLocationError,
    GeoLocationErrorCode,
    GeoLocationMode,
    createAbortError,
    isAbortError,
    isAndroidNativeLocationAvailable,
    isGeoLocationError,
    requestAndroidDeviceLocation,
} from "./androidLocation";

export { GeoLocationError, isAbortError, isGeoLocationError };
export type { GeoLocationErrorCode, GeoLocationMode };

export const MAX_GEO_ENTRIES = 3;
export const MIN_GEO_RADIUS_KM = 1;
export const MAX_GEO_RADIUS_KM = 500;
export const DEFAULT_GEO_RADIUS_KM = 5;
export const GEO_RADIUS_PRESETS = [5, 20, 80, 300] as const;

const EARTH_RADIUS_KM = 6_371.0;

export interface GeoCircle {
    lat: number;
    lon: number;
    radiusKm: number;
}

export interface NominatimPlaceCandidate {
    displayName: string;
    shortLabel: string;
    lat: number;
    lon: number;
}

/**
 * Tries to extract coordinates (lat, lon) from various map URL formats
 * (e.g. Google Maps, OpenStreetMap).
 * Returns string "lat, lon" or null if no pattern is matched.
 */
export function extractCoordinatesFromUrl(url: string): string | null {
    if (!url) return null;

    // Match Google Maps place pin !3d<lat>!4d<lon> (more accurate than viewport @lat,lon)
    const pinPattern = /!3d(-?\d+\.\d+)!4d(-?\d+\.\d+)/;
    const matchPin = url.match(pinPattern);
    if (matchPin) {
        const lat = parseFloat(matchPin[1]);
        const lon = parseFloat(matchPin[2]);
        if (isValidCoordinate(lat, lon)) return `${formatCoord6(lat)}, ${formatCoord6(lon)}`;
    }

    // Match geo:lat,lon URIs (Android map apps)
    const geoPattern = /^\s*geo:(-?\d+(?:\.\d+)?),(-?\d+(?:\.\d+)?)/i;
    const matchGeo = url.match(geoPattern);
    if (matchGeo) {
        const lat = parseFloat(matchGeo[1]);
        const lon = parseFloat(matchGeo[2]);
        if (isValidCoordinate(lat, lon)) return `${formatCoord6(lat)}, ${formatCoord6(lon)}`;
    }

    // Match @lat,lon
    const atPattern = /@(-?\d+\.\d+),(-?\d+\.\d+)/;
    const matchAt = url.match(atPattern);
    if (matchAt) {
        const lat = parseFloat(matchAt[1]);
        const lon = parseFloat(matchAt[2]);
        if (isValidCoordinate(lat, lon)) return `${formatCoord6(lat)}, ${formatCoord6(lon)}`;
    }

    // Match #map=zoom/lat/lon
    const osmPattern = /#map=\d+\/(-?\d+\.\d+)\/(-?\d+\.\d+)/;
    const matchOsm = url.match(osmPattern);
    if (matchOsm) {
        const lat = parseFloat(matchOsm[1]);
        const lon = parseFloat(matchOsm[2]);
        if (isValidCoordinate(lat, lon)) return `${lat.toFixed(6)}, ${lon.toFixed(6)}`;
    }

    // Match query parameters like ?lat=xxx&lon=yyy or &lat=xxx&lon=yyy
    const latParam = url.match(/[?&]lat=(-?\d+\.\d+)/);
    const lonParam = url.match(/[?&]lon=(-?\d+\.\d+)/);
    if (latParam && lonParam) {
        const lat = parseFloat(latParam[1]);
        const lon = parseFloat(lonParam[1]);
        if (isValidCoordinate(lat, lon)) return `${lat.toFixed(6)}, ${lon.toFixed(6)}`;
    }

    // Match query parameters like q=lat,lon
    const qParam = url.match(/[?&]q=(-?\d+\.\d+),(-?\d+\.\d+)/);
    if (qParam) {
        const lat = parseFloat(qParam[1]);
        const lon = parseFloat(qParam[2]);
        if (isValidCoordinate(lat, lon)) return `${lat.toFixed(6)}, ${lon.toFixed(6)}`;
    }

    return null;
}

export function isValidCoordinate(lat: number, lon: number): boolean {
    return Number.isFinite(lat) && Number.isFinite(lon) && lat >= -90 && lat <= 90 && lon >= -180 && lon <= 180;
}

function formatCoord6(value: number): string {
    const formatted = value.toFixed(6);
    return formatted === "-0.000000" ? "0.000000" : formatted;
}

const STRICT_DECIMAL_RE = /^[+-]?(?:\d+\.?\d*|\.\d+)$/;

/**
 * Normalizes a coordinate string into "latitude, longitude" format.
 * Supports various separators like ",", ";", " ", and trims whitespace.
 * Strictly requires two decimal numbers so German decimal commas ("48,14, 11,58")
 * and trailing text are rejected instead of misparsed.
 * Also supports map URLs and `geo:` URIs by extracting coordinates from them.
 * Returns null if the input cannot be parsed into valid coordinates.
 */
export function normalizeCoordinates(input: string): string | null {
    if (!input || input.trim() === "") return null;

    const lower = input.toLowerCase();
    if (
        lower.includes("http://") ||
        lower.includes("https://") ||
        lower.includes("www.") ||
        lower.includes("maps") ||
        lower.trimStart().startsWith("geo:")
    ) {
        const extracted = extractCoordinatesFromUrl(input);
        if (extracted) return extracted;
    }

    const cleaned = input.replace(/[,;]/g, " ").trim();
    const parts = cleaned.split(/\s+/);
    if (parts.length !== 2) return null;
    if (!STRICT_DECIMAL_RE.test(parts[0]) || !STRICT_DECIMAL_RE.test(parts[1])) return null;

    const lat = Number(parts[0]);
    const lon = Number(parts[1]);
    if (!isValidCoordinate(lat, lon)) return null;

    return `${formatCoord6(lat)}, ${formatCoord6(lon)}`;
}

export type CoordinatePrecision = 2 | 3 | 4;

/**
 * Rounds coordinate string to the specified decimal precision.
 * Precision: 2 = ~1 km city district, 3 = ~100 m neighborhood, 4 = ~10 m exact.
 */
export function roundCoordinates(input: string, decimals: CoordinatePrecision = 2): string | null {
    const normalized = normalizeCoordinates(input);
    if (!normalized) return null;
    const parts = normalized.split(",").map((s) => s.trim());
    if (parts.length < 2) return null;
    const lat = parseFloat(parts[0]);
    const lon = parseFloat(parts[1]);
    if (isNaN(lat) || isNaN(lon)) return null;
    return `${lat.toFixed(decimals)}, ${lon.toFixed(decimals)}`;
}

/**
 * Infers the coordinate precision (2, 3, or 4 decimal places) from the literal
 * fractional digits of a coordinate string (preserving trailing zeros).
 * Returns 2 for empty, invalid, or URL inputs.
 */
export function inferCoordinatePrecision(input?: string | null): CoordinatePrecision {
    if (!input || !input.trim()) return 2;
    if (!normalizeCoordinates(input)) return 2;
    if (input.includes("http://") || input.includes("https://") || input.includes("www.") || input.includes("maps")) {
        return 2;
    }
    const parts = input.replace(/[,;]/g, " ").trim().split(/\s+/);
    if (parts.length < 2) return 2;
    const latDec = parts[0].split(".")[1]?.length ?? 0;
    const lonDec = parts[1].split(".")[1]?.length ?? 0;
    const maxDec = Math.max(latDec, lonDec);
    if (maxDec >= 4) return 4;
    if (maxDec === 3) return 3;
    return 2;
}

/**
 * Antimeridian-safe Haversine distance in kilometers between two `(lat, lon)` points.
 */
export function haversineKm(lat1: number, lon1: number, lat2: number, lon2: number): number {
    const lat1Rad = (lat1 * Math.PI) / 180;
    const lat2Rad = (lat2 * Math.PI) / 180;
    const dLat = ((lat2 - lat1) * Math.PI) / 180;

    let dLonDeg = Math.abs(lon2 - lon1) % 360;
    if (dLonDeg > 180) {
        dLonDeg = 360 - dLonDeg;
    }
    const dLon = (dLonDeg * Math.PI) / 180;

    const sinDlat = Math.sin(dLat * 0.5);
    const sinDlon = Math.sin(dLon * 0.5);
    const a = Math.min(
        1,
        Math.max(0, sinDlat * sinDlat + Math.cos(lat1Rad) * Math.cos(lat2Rad) * sinDlon * sinDlon),
    );
    const c = 2 * Math.atan2(Math.sqrt(a), Math.sqrt(1 - a));
    return EARTH_RADIUS_KM * c;
}

/**
 * Calculates the Haversine distance in kilometers between two "lat, lon" strings.
 * Returns null if either coordinate string is missing or invalid.
 */
export function calculateDistanceKm(coordsA?: string | null, coordsB?: string | null): number | null {
    if (!coordsA || !coordsB) return null;
    const normA = normalizeCoordinates(coordsA);
    const normB = normalizeCoordinates(coordsB);
    if (!normA || !normB) return null;

    const partsA = normA.split(",").map((s) => s.trim());
    const partsB = normB.split(",").map((s) => s.trim());
    if (partsA.length < 2 || partsB.length < 2) return null;

    const lat1 = parseFloat(partsA[0]);
    const lon1 = parseFloat(partsA[1]);
    const lat2 = parseFloat(partsB[0]);
    const lon2 = parseFloat(partsB[1]);

    if (isNaN(lat1) || isNaN(lon1) || isNaN(lat2) || isNaN(lon2)) return null;
    return haversineKm(lat1, lon1, lat2, lon2);
}

// --- Canonical integer-hundredths geo circle helpers (100% parity with human-money-core/src/services/geo.rs) ---

function parseCoordHundredths(raw: string, minC: number, maxC: number, forbidMinLon: boolean): number | null {
    if (!raw) return null;

    const neg = raw.startsWith("-");
    const unsigned = neg ? raw.slice(1) : raw;
    if (!unsigned) return null;

    const dotIdx = unsigned.indexOf(".");
    let intStr: string;
    let fracHundredths = 0;

    if (dotIdx !== -1) {
        if (unsigned.indexOf(".", dotIdx + 1) !== -1) return null;
        intStr = unsigned.slice(0, dotIdx);
        const fracPart = unsigned.slice(dotIdx + 1);
        if (!intStr || !fracPart || fracPart.length > 2 || !/^\d+$/.test(fracPart) || fracPart.endsWith("0")) {
            return null;
        }
        const fracVal = Number(fracPart);
        fracHundredths = fracPart.length === 1 ? fracVal * 10 : fracVal;
    } else {
        intStr = unsigned;
    }

    if (!/^\d+$/.test(intStr)) return null;
    if (intStr.length > 1 && intStr.startsWith("0")) return null;

    const intVal = Number(intStr);
    if (!Number.isSafeInteger(intVal)) return null;
    const absC = intVal * 100 + fracHundredths;
    if (neg && absC === 0) return null;

    const val = neg ? -absC : absC;
    if (val < minC || val > maxC) return null;
    if (forbidMinLon && val === -18_000) return null;
    return val;
}

function formatCoordHundredths(hundredths: number): string {
    const clean = hundredths === 0 ? 0 : hundredths;
    const sign = clean < 0 ? "-" : "";
    const abs = Math.abs(clean);
    const whole = Math.floor(abs / 100);
    const rem = abs % 100;
    if (rem === 0) {
        return `${sign}${whole}`;
    }
    if (rem % 10 === 0) {
        return `${sign}${whole}.${rem / 10}`;
    }
    return `${sign}${whole}.${String(rem).padStart(2, "0")}`;
}

function parseRadiusKm(raw: string): number | null {
    if (!raw || raw.startsWith("0") || !/^\d+$/.test(raw)) return null;
    const val = Number(raw);
    if (!Number.isSafeInteger(val) || val < MIN_GEO_RADIUS_KM || val > MAX_GEO_RADIUS_KM) {
        return null;
    }
    return val;
}

/**
 * Parses a strictly canonical `"lat:lon:radius_km"` string.
 */
export function parseGeoCircle(raw: string): GeoCircle | null {
    if (typeof raw !== "string") return null;
    const parts = raw.split(":");
    if (parts.length !== 3) return null;

    const latC = parseCoordHundredths(parts[0], -9_000, 9_000, false);
    const lonC = parseCoordHundredths(parts[1], -18_000, 18_000, true);
    const radiusKm = parseRadiusKm(parts[2]);

    if (latC === null || lonC === null || radiusKm === null) return null;
    return {
        lat: latC / 100,
        lon: lonC / 100,
        radiusKm,
    };
}

/**
 * Rounds `(lat, lon)` to integer hundredths (normalizing `-0` -> `0` and `-180` -> `180`)
 * and formats canonical `"lat:lon:radius_km"` when `radiusKm` is an integer in `1..=500`.
 */
export function formatGeoCircle(lat: number, lon: number, radiusKm: number): string | null {
    if (!Number.isFinite(lat) || !Number.isFinite(lon) || !Number.isInteger(radiusKm)) {
        return null;
    }
    if (radiusKm < MIN_GEO_RADIUS_KM || radiusKm > MAX_GEO_RADIUS_KM) {
        return null;
    }

    const clampedLat = Math.max(-90, Math.min(90, lat));
    const latC = Math.round(clampedLat * 100);
    const lonWrapped = ((((lon + 180) % 360) + 360) % 360) - 180;
    let lonC = Math.round(lonWrapped * 100);
    if (lonC <= -18_000) {
        lonC = 18_000;
    }

    return `${formatCoordHundredths(latC)}:${formatCoordHundredths(lonC)}:${radiusKm}`;
}

export function isValidGeoEntry(raw: string): boolean {
    return parseGeoCircle(raw) !== null;
}

export function normalizeGeoList(list?: readonly string[] | null): string[] {
    if (!list || !Array.isArray(list)) return [];
    const seen = new Set<string>();
    const out: string[] = [];
    for (const raw of list) {
        if (typeof raw !== "string") continue;
        const trimmed = raw.trim();
        if (!isValidGeoEntry(trimmed) || seen.has(trimmed)) continue;
        seen.add(trimmed);
        out.push(trimmed);
        if (out.length >= MAX_GEO_ENTRIES) break;
    }
    return out;
}

export interface PrivacyJitterOptions {
    /** When true, uses the wider legacy offset up to `0.5 * radiusKm` (e.g. for sparse rural areas). */
    strongProtection?: boolean;
}

/**
 * Computes the target maximum privacy offset in km before 2-decimal rounding.
 * Default mode uses tiered caps (`2 / 3 / 4 / 5 km`) to hide street/house number
 * without pushing the circle unnecessarily far from the user's real town.
 */
export function getPrivacyJitterMaxKm(radiusKm: number, strongProtection = false): number {
    const clampedRadius = Math.max(MIN_GEO_RADIUS_KM, Math.min(MAX_GEO_RADIUS_KM, radiusKm));
    if (strongProtection) {
        return 0.5 * clampedRadius;
    }
    if (clampedRadius <= 5) return 2;
    if (clampedRadius <= 20) return 3;
    if (clampedRadius <= 80) return 4;
    return 5;
}

/**
 * Applies a uniform-in-area random privacy offset using `crypto.getRandomValues`
 * and rounds to 2 decimal places (`~1 km` grid, which can add up to `~0.8 km`
 * diagonally on top of the pre-rounding target cap).
 * Intended to be called once upon user action, never per payment request.
 */
export function applyPrivacyJitter(
    lat: number,
    lon: number,
    radiusKm: number,
    options?: PrivacyJitterOptions,
): { lat: number; lon: number } {
    if (!Number.isFinite(lat) || !Number.isFinite(lon) || !Number.isFinite(radiusKm) || radiusKm <= 0) {
        return { lat, lon };
    }
    const cryptoApi = globalThis.crypto;
    if (!cryptoApi || typeof cryptoApi.getRandomValues !== "function") {
        throw new Error("Secure random generator unavailable");
    }

    const buf = new Uint32Array(2);
    cryptoApi.getRandomValues(buf);
    const u = buf[0] / 0x1_0000_0000;
    const v = buf[1] / 0x1_0000_0000;

    const maxOffsetKm = getPrivacyJitterMaxKm(radiusKm, Boolean(options?.strongProtection));
    const offsetKm = maxOffsetKm * Math.sqrt(u);
    const bearing = 2 * Math.PI * v;

    const angDist = offsetKm / EARTH_RADIUS_KM;
    const lat1 = (Math.max(-90, Math.min(90, lat)) * Math.PI) / 180;
    const lon1 = (lon * Math.PI) / 180;

    const sinLat2 =
        Math.sin(lat1) * Math.cos(angDist) +
        Math.cos(lat1) * Math.sin(angDist) * Math.cos(bearing);
    const lat2 = Math.asin(Math.max(-1, Math.min(1, sinLat2)));
    const lon2 =
        lon1 +
        Math.atan2(
            Math.sin(bearing) * Math.sin(angDist) * Math.cos(lat1),
            Math.cos(angDist) - Math.sin(lat1) * Math.sin(lat2),
        );

    const outLat = Math.max(-90, Math.min(90, (lat2 * 180) / Math.PI));
    const rawOutLon = (lon2 * 180) / Math.PI;
    const wrappedLon = ((((rawOutLon + 180) % 360) + 360) % 360) - 180;
    const canonicalLon = Math.round(wrappedLon * 100) <= -18_000 ? 180 : Math.round(wrappedLon * 100) / 100;
    const canonicalLat = Math.round(outLat * 100) / 100;

    return {
        lat: canonicalLat === 0 ? 0 : canonicalLat,
        lon: canonicalLon === 0 ? 0 : canonicalLon,
    };
}

/**
 * Builds an OpenStreetMap URL centered on a geo circle at a zoom level matching its radius.
 */
export function buildOsmCheckUrl(circle: GeoCircle): string {
    let zoom = 6;
    if (circle.radiusKm <= 5) zoom = 12;
    else if (circle.radiusKm <= 20) zoom = 10;
    else if (circle.radiusKm <= 80) zoom = 8;

    const formatted = formatGeoCircle(circle.lat, circle.lon, circle.radiusKm);
    const parsed = formatted ? parseGeoCircle(formatted) : circle;
    const lat = parsed ? parsed.lat : circle.lat;
    const lon = parsed ? parsed.lon : circle.lon;
    return `https://www.openstreetmap.org/#map=${zoom}/${lat}/${lon}`;
}

/**
 * Builds an OpenStreetMap point URL (with marker) for validated coordinates, or null if invalid.
 */
export function buildOsmPointUrl(coords?: string | null): string | null {
    if (!coords) return null;
    const normalized = normalizeCoordinates(coords);
    if (!normalized) return null;
    const [latStr, lonStr] = normalized.split(",").map((s) => s.trim());
    const lat = Number(latStr);
    const lon = Number(lonStr);
    if (!isValidCoordinate(lat, lon)) return null;
    return `https://www.openstreetmap.org/?mlat=${latStr}&mlon=${lonStr}#map=16/${latStr}/${lonStr}`;
}

/**
 * Returns true if the input looks like a web/map URL (used to hint about short links without coords).
 */
export function looksLikeMapUrl(input: string): boolean {
    const trimmed = input.trim().toLowerCase();
    return (
        trimmed.startsWith("http://") ||
        trimmed.startsWith("https://") ||
        trimmed.startsWith("www.") ||
        trimmed.startsWith("geo:") ||
        trimmed.includes("maps.app.goo.gl") ||
        trimmed.includes("goo.gl/maps")
    );
}

/**
 * Checks if a string has a valid coordinate format without fully normalizing it yet.
 */
export function isValidCoordinateString(input: string): boolean {
    return normalizeCoordinates(input) !== null;
}

function createFetchSignal(
    timeoutMs: number,
    externalSignal?: AbortSignal,
): { signal?: AbortSignal; cleanup: () => void } {
    if (typeof AbortController !== "undefined") {
        const controller = new AbortController();
        const timer = setTimeout(() => controller.abort(), timeoutMs);
        const onExternalAbort = () => controller.abort();
        if (externalSignal) {
            if (externalSignal.aborted) {
                controller.abort();
            } else {
                externalSignal.addEventListener("abort", onExternalAbort, { once: true });
            }
        }
        return {
            signal: controller.signal,
            cleanup: () => {
                clearTimeout(timer);
                externalSignal?.removeEventListener("abort", onExternalAbort);
            },
        };
    }
    if (typeof AbortSignal !== "undefined" && typeof AbortSignal.timeout === "function") {
        return { signal: externalSignal ?? AbortSignal.timeout(timeoutMs), cleanup: () => {} };
    }
    return { signal: externalSignal, cleanup: () => {} };
}

function buildShortNominatimLabel(item: {
    display_name?: string;
    address?: Record<string, string | undefined>;
}): string {
    const addr = item.address;
    if (addr) {
        const primary =
            addr.city ||
            addr.town ||
            addr.village ||
            addr.municipality ||
            addr.hamlet ||
            addr.suburb ||
            addr.county;
        const region = addr.state || addr.region;
        const country = addr.country;
        const parts = [primary, region, country].map((p) => p?.trim()).filter(Boolean);
        if (parts.length > 0) {
            return parts.join(", ");
        }
    }
    const raw = (item.display_name || "").trim();
    if (!raw) return "";
    return raw
        .split(",")
        .slice(0, 3)
        .map((p) => p.trim())
        .filter(Boolean)
        .join(", ");
}

export interface SearchPlacesOptions {
    language?: string;
    limit?: number;
    signal?: AbortSignal;
}

/**
 * Searches OpenStreetMap Nominatim for place candidates (`limit=5`, `addressdetails=1`)
 * so ambiguous city names can be disambiguated by the user.
 */
export async function searchPlacesNominatim(
    query: string,
    options?: SearchPlacesOptions,
): Promise<NominatimPlaceCandidate[]> {
    const cleanQuery = query.trim();
    if (!cleanQuery) {
        throw new Error("Address is empty");
    }

    const limit = Math.max(1, Math.min(10, options?.limit ?? 5));
    const params = new URLSearchParams({
        q: cleanQuery,
        format: "json",
        addressdetails: "1",
        limit: String(limit),
    });
    if (options?.language?.trim()) {
        params.set("accept-language", options.language.trim());
    }

    const { signal, cleanup } = createFetchSignal(8000, options?.signal);
    try {
        const response = await fetch(`https://nominatim.openstreetmap.org/search?${params.toString()}`, {
            ...(signal ? { signal } : {}),
        });

        if (response.status === 429) {
            throw new Error("Geocoding rate limit reached. Please try again in a moment.");
        }
        if (!response.ok) {
            throw new Error(`Geocoding server responded with status: ${response.status}`);
        }

        const data = (await response.json()) as Array<{
            lat?: string;
            lon?: string;
            display_name?: string;
            address?: Record<string, string | undefined>;
        }>;
        if (!Array.isArray(data)) return [];

        const candidates: NominatimPlaceCandidate[] = [];
        const seen = new Set<string>();
        for (const item of data) {
            const lat = parseFloat(String(item?.lat ?? ""));
            const lon = parseFloat(String(item?.lon ?? ""));
            if (!isValidCoordinate(lat, lon)) continue;
            const displayName = String(item?.display_name ?? "").trim() || `${lat.toFixed(4)}, ${lon.toFixed(4)}`;
            const shortLabel = buildShortNominatimLabel(item) || displayName;
            const dedupKey = `${shortLabel.toLowerCase()}|${lat.toFixed(2)}|${lon.toFixed(2)}`;
            if (seen.has(dedupKey)) continue;
            seen.add(dedupKey);
            candidates.push({ displayName, shortLabel, lat, lon });
        }
        return candidates;
    } finally {
        cleanup();
    }
}

export interface GeocodeAddressOptions {
    coarseOnly?: boolean;
}

/**
 * Geocodes an Address object using OpenStreetMap Nominatim.
 * Returns coordinates as a "lat, lon" string or throws an error.
 * When `coarseOnly` is true (default for `decimals <= 2`), street and house number
 * are omitted so only city, zip code and country leave the device.
 */
export async function geocodeAddress(
    address: Address,
    decimals: number = 6,
    options?: GeocodeAddressOptions,
): Promise<string> {
    const coarseOnly = options?.coarseOnly ?? decimals <= 2;
    const parts = (coarseOnly
        ? [address.city, address.zipCode, address.country]
        : [address.street, address.houseNumber, address.city, address.zipCode, address.country]
    )
        .map((p) => p?.trim())
        .filter(Boolean);

    if (parts.length === 0) {
        throw new Error("Address is empty");
    }

    const query = encodeURIComponent(parts.join(", "));
    const { signal, cleanup } = createFetchSignal(8000);
    try {
        const response = await fetch(`https://nominatim.openstreetmap.org/search?q=${query}&format=json&limit=1`, {
            ...(signal ? { signal } : {}),
        });

        if (!response.ok) {
            throw new Error(`Geocoding server responded with status: ${response.status}`);
        }

        const data = await response.json();
        if (data && data.length > 0) {
            const lat = parseFloat(data[0].lat);
            const lon = parseFloat(data[0].lon);
            if (isValidCoordinate(lat, lon)) {
                return `${lat.toFixed(decimals)}, ${lon.toFixed(decimals)}`;
            }
        }

        throw new Error("No coordinates found for this address");
    } finally {
        cleanup();
    }
}

export interface DeviceLocationOptions {
    mode?: GeoLocationMode;
    signal?: AbortSignal;
}

/**
 * Retrieves the current device coordinates offline via the native Android AOSP helper
 * when available, otherwise falling back to browser Geolocation (Desktop / iOS / Web).
 */
export async function getCurrentDeviceCoordinates(
    options?: DeviceLocationOptions,
): Promise<{ lat: number; lon: number }> {
    const signal = options?.signal;
    if (signal?.aborted) {
        throw createAbortError();
    }

    if (isAndroidNativeLocationAvailable()) {
        const { lat, lon } = await requestAndroidDeviceLocation(options);
        return { lat, lon };
    }

    const isExact = options?.mode === "exact";

    return withBackgroundLogoutSuppressed(
        () =>
            new Promise<{ lat: number; lon: number }>((resolve, reject) => {
                if (!navigator.geolocation) {
                    reject(
                        new GeoLocationError(
                            "unsupported",
                            "GPS Geolocation is not supported by your device/browser",
                        ),
                    );
                    return;
                }

                let settled = false;
                const onAbort = () => {
                    if (settled) return;
                    settled = true;
                    reject(createAbortError());
                };
                signal?.addEventListener("abort", onAbort, { once: true });

                const cleanup = () => {
                    signal?.removeEventListener("abort", onAbort);
                };

                navigator.geolocation.getCurrentPosition(
                    (position) => {
                        if (settled) return;
                        settled = true;
                        cleanup();
                        const lat = position.coords.latitude;
                        const lon = position.coords.longitude;
                        if (isValidCoordinate(lat, lon)) {
                            resolve({ lat, lon });
                        } else {
                            reject(
                                new GeoLocationError(
                                    "unavailable",
                                    "Received invalid coordinates from GPS",
                                ),
                            );
                        }
                    },
                    (error) => {
                        if (settled) return;
                        settled = true;
                        cleanup();
                        if (error.code === error.PERMISSION_DENIED) {
                            reject(new GeoLocationError("permissionDenied", "Location permission denied"));
                        } else if (error.code === error.POSITION_UNAVAILABLE) {
                            reject(new GeoLocationError("unavailable", "Location information is unavailable"));
                        } else if (error.code === error.TIMEOUT) {
                            reject(new GeoLocationError("timeout", "Location request timed out"));
                        } else {
                            reject(new GeoLocationError("unavailable", "Could not retrieve GPS location"));
                        }
                    },
                    {
                        enableHighAccuracy: isExact,
                        timeout: 20000,
                        maximumAge: isExact ? 60000 : 300000,
                    },
                );
            }),
    );
}

/**
 * Gets the current device GPS location using the offline device geolocation adapter.
 * Returns coordinates as a "lat, lon" string or throws an error.
 */
export async function getCurrentLocation(
    decimals: number = 6,
    options?: DeviceLocationOptions,
): Promise<string> {
    const { lat, lon } = await getCurrentDeviceCoordinates(options);
    return `${lat.toFixed(decimals)}, ${lon.toFixed(decimals)}`;
}
