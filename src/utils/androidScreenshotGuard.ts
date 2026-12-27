// src/utils/androidScreenshotGuard.ts
import { isAndroidPlatform } from './platform';

export interface HumocoAndroidBridge {
    isAvailable?: () => boolean;
    shareStagedFile?: (relativePath: string, chooserTitle: string) => boolean;
    isScreenshotProtectionEnabled?: () => boolean;
    setScreenshotProtectionEnabled?: (enabled: boolean) => boolean;
    setSensitiveScreenActive?: (active: boolean) => void;
    requestDeviceLocation?: (requestId: string, mode: 'region' | 'exact') => boolean;
    cancelDeviceLocation?: (requestId: string) => void;
    openAndroidSettings?: (target: 'location' | 'app_permissions') => boolean;
}

declare global {
    interface Window {
        HumocoAndroidBridge?: HumocoAndroidBridge;
    }
}

let activeSensitiveGuards = 0;
let beforeUnloadAttached = false;

function getAndroidBridge(): HumocoAndroidBridge | null {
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

function handleBeforeUnloadReset(): void {
    activeSensitiveGuards = 0;
    const bridge = getAndroidBridge();
    if (bridge && typeof bridge.setSensitiveScreenActive === 'function') {
        try {
            bridge.setSensitiveScreenActive(false);
        } catch {
            // Best-effort cleanup during WebView reload
        }
    }
}

function setBridgeSensitiveActive(active: boolean): void {
    const bridge = getAndroidBridge();
    if (!bridge || typeof bridge.setSensitiveScreenActive !== 'function') {
        return;
    }
    try {
        bridge.setSensitiveScreenActive(active);
    } catch {
        // Non-fatal: never crash sensitive recovery flows
    }
}

export function isAndroidScreenshotPolicySupported(): boolean {
    const bridge = getAndroidBridge();
    return Boolean(
        bridge &&
            typeof bridge.isScreenshotProtectionEnabled === 'function' &&
            typeof bridge.setScreenshotProtectionEnabled === 'function',
    );
}

export function getAndroidScreenshotProtectionEnabled(): boolean {
    const bridge = getAndroidBridge();
    if (!bridge || typeof bridge.isScreenshotProtectionEnabled !== 'function') {
        return false;
    }
    try {
        return Boolean(bridge.isScreenshotProtectionEnabled());
    } catch {
        return false;
    }
}

export function setAndroidScreenshotProtectionEnabled(enabled: boolean): boolean {
    const bridge = getAndroidBridge();
    if (!bridge || typeof bridge.setScreenshotProtectionEnabled !== 'function') {
        return false;
    }
    try {
        return Boolean(bridge.setScreenshotProtectionEnabled(enabled));
    } catch {
        return false;
    }
}

/**
 * Ref-counted Android FLAG_SECURE guard for sensitive views/modals.
 * Returns an idempotent release function. No-op on non-Android platforms.
 */
export function acquireSensitiveScreenGuard(): () => void {
    activeSensitiveGuards += 1;
    if (activeSensitiveGuards === 1) {
        if (typeof window !== 'undefined' && !beforeUnloadAttached) {
            window.addEventListener('beforeunload', handleBeforeUnloadReset);
            beforeUnloadAttached = true;
        }
        setBridgeSensitiveActive(true);
    }

    let released = false;
    return () => {
        if (released) return;
        released = true;
        activeSensitiveGuards = Math.max(0, activeSensitiveGuards - 1);
        if (activeSensitiveGuards === 0) {
            if (typeof window !== 'undefined' && beforeUnloadAttached) {
                window.removeEventListener('beforeunload', handleBeforeUnloadReset);
                beforeUnloadAttached = false;
            }
            setBridgeSensitiveActive(false);
        }
    };
}

export function getActiveSensitiveScreenGuardCountForTest(): number {
    return activeSensitiveGuards;
}

export function resetSensitiveScreenGuardForTest(): void {
    activeSensitiveGuards = 0;
    if (typeof window !== 'undefined' && beforeUnloadAttached) {
        window.removeEventListener('beforeunload', handleBeforeUnloadReset);
        beforeUnloadAttached = false;
    }
}
