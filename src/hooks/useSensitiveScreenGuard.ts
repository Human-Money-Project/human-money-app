// src/hooks/useSensitiveScreenGuard.ts
import { useLayoutEffect } from 'react';
import { acquireSensitiveScreenGuard } from '../utils/androidScreenshotGuard';

/**
 * Enables Android FLAG_SECURE before paint while a sensitive view/modal
 * (recovery words or emergency sheet) is active, using ref-counting so
 * overlapping views never clear protection prematurely.
 */
export function useSensitiveScreenGuard(active = true): void {
    useLayoutEffect(() => {
        if (!active) return;
        return acquireSensitiveScreenGuard();
    }, [active]);
}
