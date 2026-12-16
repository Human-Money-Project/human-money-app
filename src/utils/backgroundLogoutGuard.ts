const FILE_INPUT_HIDE_SUPPRESSION_MS = 3000;

let activeDialogCount = 0;
let suppressHideUntilMs = 0;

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
 * Marks that an `<input type="file">` picker is about to open so an immediate
 * `visibilityState === 'hidden'` transition (within 3s) does not trigger background auto-logout.
 * Bounded by a short TTL so desktop modal pickers (which never hide the main window) cannot leak suppression.
 */
export function markFileInputPickerOpening(): void {
    suppressHideUntilMs = Date.now() + FILE_INPUT_HIDE_SUPPRESSION_MS;
}

/**
 * Consumes a pending hide suppression if a native file/camera dialog is active.
 */
export function consumeHideSuppression(): boolean {
    if (activeDialogCount > 0) {
        return true;
    }
    if (suppressHideUntilMs > 0) {
        const withinWindow = Date.now() <= suppressHideUntilMs;
        suppressHideUntilMs = 0;
        return withinWindow;
    }
    return false;
}

/**
 * Clears any unconsumed one-shot file-input suppression (e.g. on return to foreground or logout).
 */
export function clearPendingHideSuppression(): void {
    suppressHideUntilMs = 0;
}

export function resetBackgroundLogoutGuardForTest(): void {
    activeDialogCount = 0;
    suppressHideUntilMs = 0;
}
