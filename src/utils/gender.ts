import type { TFunction } from 'i18next';

export type ProfileIsoGender = '' | '1' | '2' | '9';

/**
 * Normalizes a stored or user-supplied gender value for the profile selector.
 * Keeps valid non-empty ISO/IEC 5218 codes (`"1"`, `"2"`, `"9"`) and maps
 * `"0"`, empty values, or legacy free-text entries to `""` (not specified).
 */
export function normalizeProfileGender(value?: string | null): ProfileIsoGender {
    const trimmed = value?.trim();
    if (trimmed === '1' || trimmed === '2' || trimmed === '9') {
        return trimmed;
    }
    return '';
}

/**
 * Returns true when `value` is a binary ISO/IEC 5218 code (`"1"` = male, `"2"` = female),
 * which is required by binary parity rules (e.g., Minuto guarantors).
 */
export function isBinaryIsoGender(value?: string | null): value is '1' | '2' {
    return value === '1' || value === '2';
}

/**
 * Returns true when `value` is a specified ISO/IEC 5218 code (`"1"`, `"2"`, or `"9"`).
 */
export function isSpecifiedIsoGender(value?: string | null): value is '1' | '2' | '9' {
    return value === '1' || value === '2' || value === '9';
}

/**
 * Formats an ISO/IEC 5218 gender code into a localized human-readable label.
 */
export function formatIsoGender(value: string | undefined | null, t: TFunction): string | null {
    switch (value) {
        case '1':
            return t('gender.male', 'Männlich');
        case '2':
            return t('gender.female', 'Weiblich');
        case '9':
            return t('gender.notApplicable', 'Nicht zutreffend');
        case '0':
            return t('gender.notKnown', 'Nicht bekannt');
        default:
            return null;
    }
}
