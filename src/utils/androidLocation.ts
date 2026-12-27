// src/utils/androidLocation.ts
import { isAndroidPlatform } from './platform';
import {
    clearPendingHideSuppression,
    markFileInputPickerOpening,
    withBackgroundLogoutSuppressed,
} from './backgroundLogoutGuard';
import type { HumocoAndroidBridge } from './androidScreenshotGuard';

export type GeoLocationMode = 'region' | 'exact';

export type GeoLocationErrorCode =
    | 'locationDisabled'
    | 'permissionDenied'
    | 'permissionBlocked'
    | 'exactNeedsFinePermission'
    | 'coarseOnlyUnavailable'
    | 'timeout'
    | 'unavailable'
    | 'unsupported';

export type AndroidSettingsTarget = 'location' | 'app_permissions';

const VALID_ERROR_CODES = new Set<GeoLocationErrorCode>([
    'locationDisabled',
    'permissionDenied',
    'permissionBlocked',
    'exactNeedsFinePermission',
    'coarseOnlyUnavailable',
    'timeout',
    'unavailable',
    'unsupported',
]);

const DEFAULT_ERROR_MESSAGES: Record<GeoLocationErrorCode, string> = {
    locationDisabled: 'Device location is turned off',
    permissionDenied: 'Location permission denied',
    permissionBlocked: 'Location permission is blocked in app settings',
    exactNeedsFinePermission: 'Precise location permission is required for exact coordinates',
    coarseOnlyUnavailable: 'Approximate location is unavailable offline',
    timeout: 'Location request timed out',
    unavailable: 'Location information is unavailable',
    unsupported: 'GPS Geolocation is not supported by your device/browser',
};

const NATIVE_SAFETY_TIMEOUT_MS = 120_000;

export class GeoLocationError extends Error {
    readonly code: GeoLocationErrorCode;

    constructor(code: GeoLocationErrorCode, message?: string) {
        super(message ?? DEFAULT_ERROR_MESSAGES[code]);
        this.name = 'GeoLocationError';
        this.code = code;
    }
}

export function isGeoLocationError(err: unknown): err is GeoLocationError {
    if (err instanceof GeoLocationError) {
        return true;
    }
    return (
        typeof err === 'object' &&
        err !== null &&
        (err as { name?: unknown }).name === 'GeoLocationError' &&
        VALID_ERROR_CODES.has((err as { code?: GeoLocationErrorCode }).code as GeoLocationErrorCode)
    );
}

interface AndroidLocationCallbackPayload {
    requestId?: unknown;
    ok?: unknown;
    lat?: unknown;
    lon?: unknown;
    accuracy?: unknown;
    errorCode?: unknown;
}

type PendingEntry = {
    resolve: (value: { lat: number; lon: number; accuracy?: number }) => void;
    reject: (reason: unknown) => void;
};

declare global {
    interface Window {
        __humocoOnAndroidLocationResult?: (payload: AndroidLocationCallbackPayload) => void;
    }
}

const pendingRequests = new Map<string, PendingEntry>();
let requestCounter = 0;

function ensureGlobalCallbackInstalled(): void {
    if (typeof window === 'undefined') return;
    if (typeof window.__humocoOnAndroidLocationResult === 'function') return;
    window.__humocoOnAndroidLocationResult = (payload: AndroidLocationCallbackPayload) => {
        if (!payload || typeof payload.requestId !== 'string') return;
        const entry = pendingRequests.get(payload.requestId);
        if (!entry) return;
        pendingRequests.delete(payload.requestId);

        if (payload.ok === true) {
            const lat = typeof payload.lat === 'number' ? payload.lat : Number.NaN;
            const lon = typeof payload.lon === 'number' ? payload.lon : Number.NaN;
            if (Number.isFinite(lat) && Number.isFinite(lon) && lat >= -90 && lat <= 90 && lon >= -180 && lon <= 180) {
                const accuracy =
                    typeof payload.accuracy === 'number' && Number.isFinite(payload.accuracy)
                        ? payload.accuracy
                        : undefined;
                entry.resolve({ lat, lon, ...(accuracy !== undefined ? { accuracy } : {}) });
                return;
            }
            entry.reject(new GeoLocationError('unavailable', 'Received invalid coordinates from GPS'));
            return;
        }

        const rawCode = typeof payload.errorCode === 'string' ? payload.errorCode : 'unavailable';
        if (rawCode === 'cancelled') {
            entry.reject(createAbortError());
            return;
        }
        const code: GeoLocationErrorCode = VALID_ERROR_CODES.has(rawCode as GeoLocationErrorCode)
            ? (rawCode as GeoLocationErrorCode)
            : 'unavailable';
        entry.reject(new GeoLocationError(code));
    };
}

function getLocationBridge(): HumocoAndroidBridge | null {
    if (typeof window === 'undefined' || !isAndroidPlatform()) {
        return null;
    }
    const bridge = window.HumocoAndroidBridge;
    if (!bridge) return null;
    try {
        if (typeof bridge.isAvailable === 'function' && !bridge.isAvailable()) {
            return null;
        }
    } catch {
        return null;
    }
    return bridge;
}

export function isAndroidNativeLocationAvailable(): boolean {
    const bridge = getLocationBridge();
    return Boolean(bridge && typeof bridge.requestDeviceLocation === 'function');
}

export function canOpenAndroidSettings(): boolean {
    const bridge = getLocationBridge();
    return Boolean(bridge && typeof bridge.openAndroidSettings === 'function');
}

export function openAndroidSettings(target: AndroidSettingsTarget): boolean {
    const bridge = getLocationBridge();
    if (!bridge || typeof bridge.openAndroidSettings !== 'function') {
        return false;
    }
    // Suppress immediate background auto-logout when switching to Android Settings.
    markFileInputPickerOpening();
    try {
        const opened = Boolean(bridge.openAndroidSettings(target));
        if (!opened) {
            clearPendingHideSuppression();
        }
        return opened;
    } catch {
        clearPendingHideSuppression();
        return false;
    }
}

export function createAbortError(): Error {
    if (typeof DOMException === 'function') {
        return new DOMException('Aborted', 'AbortError');
    }
    const err = new Error('Aborted');
    err.name = 'AbortError';
    return err;
}

export function isAbortError(err: unknown): boolean {
    return (
        typeof err === 'object' &&
        err !== null &&
        (err as { name?: unknown }).name === 'AbortError'
    );
}

function nextRequestId(): string {
    requestCounter += 1;
    return `loc_${Date.now().toString(36)}_${requestCounter}`;
}

export async function requestAndroidDeviceLocation(options?: {
    mode?: GeoLocationMode;
    signal?: AbortSignal;
}): Promise<{ lat: number; lon: number; accuracy?: number }> {
    const bridge = getLocationBridge();
    if (!bridge || typeof bridge.requestDeviceLocation !== 'function') {
        throw new GeoLocationError('unsupported');
    }

    const mode: GeoLocationMode = options?.mode === 'exact' ? 'exact' : 'region';
    const signal = options?.signal;
    if (signal?.aborted) {
        throw createAbortError();
    }

    ensureGlobalCallbackInstalled();

    return withBackgroundLogoutSuppressed(
        () =>
            new Promise<{ lat: number; lon: number; accuracy?: number }>((resolve, reject) => {
                const requestId = nextRequestId();
                let settled = false;
                let timer: ReturnType<typeof setTimeout> | null = null;

                const cleanup = () => {
                    if (timer !== null) {
                        clearTimeout(timer);
                        timer = null;
                    }
                    signal?.removeEventListener('abort', onAbort);
                    pendingRequests.delete(requestId);
                };

                const settleResolve = (value: { lat: number; lon: number; accuracy?: number }) => {
                    if (settled) return;
                    settled = true;
                    cleanup();
                    resolve(value);
                };

                const settleReject = (reason: unknown) => {
                    if (settled) return;
                    settled = true;
                    cleanup();
                    reject(reason);
                };

                const cancelNative = () => {
                    try {
                        bridge.cancelDeviceLocation?.(requestId);
                    } catch {
                        // Best-effort cancellation
                    }
                };

                const onAbort = () => {
                    cancelNative();
                    settleReject(createAbortError());
                };

                pendingRequests.set(requestId, {
                    resolve: settleResolve,
                    reject: settleReject,
                });

                signal?.addEventListener('abort', onAbort, { once: true });

                timer = setTimeout(() => {
                    cancelNative();
                    settleReject(new GeoLocationError('timeout'));
                }, NATIVE_SAFETY_TIMEOUT_MS);

                let started = false;
                try {
                    started = Boolean(bridge.requestDeviceLocation?.(requestId, mode));
                } catch {
                    started = false;
                }

                if (!started) {
                    settleReject(new GeoLocationError('unavailable'));
                }
            }),
    );
}
