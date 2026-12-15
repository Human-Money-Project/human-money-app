let activeDialogCount = 0;
let suppressNextHideOnce = false;

/**
 * Temporarily suppresses `autoLogoutOnHide` while an OS/native modal dialog
 * (file picker, save sheet, camera permission prompt) temporarily hides the app.
 * Does NOT affect the inactivity timer.
 */
export async function withBackgroundLogoutSuppressed<T>(fn: () => Promise<T>): Promise<T> {
    activeDialogCount += 1;
    try {
        return await fn();
    } finally {
        activeDialogCount = Math.max(0, activeDialogCount - 1);
    }
}

/**
 * Marks that an `<input type="file">` picker is about to open so the upcoming
 * `visibilityState === 'hidden'` transition does not trigger background auto-logout.
 */
export function markFileInputPickerOpening(): void {
    suppressNextHideOnce = true;
}

/**
 * Consumes a pending hide suppression if a native file/camera dialog is active.
 */
export function consumeHideSuppression(): boolean {
    if (activeDialogCount > 0) {
        return true;
    }
    if (suppressNextHideOnce) {
        suppressNextHideOnce = false;
        return true;
    }
    return false;
}

/**
 * Clears any unconsumed one-shot file-input suppression (e.g. on return to foreground or logout).
 */
export function clearPendingHideSuppression(): void {
    suppressNextHideOnce = false;
}

export function resetBackgroundLogoutGuardForTest(): void {
    activeDialogCount = 0;
    suppressNextHideOnce = false;
}
