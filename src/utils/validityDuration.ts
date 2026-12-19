// src/utils/validityDuration.ts
import type { VoucherStandardDefinition } from '../types';

export type ValidityUnit = 'Y' | 'M' | 'D';

export interface ParsedIsoDuration {
    value: number;
    unit: ValidityUnit;
    raw: string;
}

export interface ValidityBounds {
    min: ParsedIsoDuration | null;
    max: ParsedIsoDuration | null;
    minExclusive?: boolean;
}

export type ValidityCheckResult =
    | { valid: true }
    | { valid: false; reason: 'too_short' | 'too_long' };

const MAX_VALIDITY_VALUE = 10_000;
const MS_PER_DAY = 86_400_000;

/**
 * Parses a single-unit ISO-8601 duration (`P<n><Y|M|D>` or `<n><Y|M|D>`).
 */
export function parseIsoDuration(raw?: string | null): ParsedIsoDuration | null {
    if (!raw) return null;
    const trimmed = raw.trim();
    const match = /^P?(\d+)([YMD])$/i.exec(trimmed);
    if (!match) return null;
    const value = Number.parseInt(match[1], 10);
    if (!Number.isInteger(value) || value <= 0 || value > MAX_VALIDITY_VALUE) {
        return null;
    }
    const unit = match[2].toUpperCase() as ValidityUnit;
    return { value, unit, raw: `P${value}${unit}` };
}

function daysInUtcMonth(year: number, monthIndex: number): number {
    return new Date(Date.UTC(year, monthIndex + 1, 0)).getUTCDate();
}

/**
 * Adds a single-unit ISO-8601 duration to a UTC `Date`, clamping end-of-month
 * days for years/months and adding exact 86,400s days (matching core).
 */
export function addIsoDurationUtc(base: Date, duration: ParsedIsoDuration): Date {
    if (duration.unit === 'D') {
        return new Date(base.getTime() + duration.value * MS_PER_DAY);
    }
    const baseYear = base.getUTCFullYear();
    const baseMonth = base.getUTCMonth();
    const baseDay = base.getUTCDate();
    const totalMonths =
        duration.unit === 'Y'
            ? baseMonth + duration.value * 12
            : baseMonth + duration.value;
    const targetYear = baseYear + Math.floor(totalMonths / 12);
    const targetMonth = ((totalMonths % 12) + 12) % 12;
    const clampedDay = Math.min(baseDay, daysInUtcMonth(targetYear, targetMonth));
    return new Date(
        Date.UTC(
            targetYear,
            targetMonth,
            clampedDay,
            base.getUTCHours(),
            base.getUTCMinutes(),
            base.getUTCSeconds(),
            base.getUTCMilliseconds(),
        ),
    );
}

/**
 * Derives effective inclusive `[min, max]` validity bounds from a parsed standard.
 */
export function getValidityDurationBounds(
    parsedStandard?: VoucherStandardDefinition | null,
    now: Date = new Date(),
): ValidityBounds {
    const issuance = parsedStandard?.immutable?.issuance;
    if (!issuance) {
        return { min: null, max: null };
    }
    const range = issuance.validityDurationRange ?? [];
    const minIssuance = parseIsoDuration(issuance.issuanceMinimumValidityDuration);
    const minRange = parseIsoDuration(range[0]);
    const max = parseIsoDuration(range[1]);

    const hasRounding = Boolean(issuance.roundUpValidityTo);
    let min: ParsedIsoDuration | null = null;
    let minExclusive = false;
    if (minIssuance && minRange) {
        const minIssuanceMs = addIsoDurationUtc(now, minIssuance).getTime();
        const minRangeMs = addIsoDurationUtc(now, minRange).getTime();
        if (minIssuanceMs >= minRangeMs) {
            min = minIssuance;
            minExclusive = !hasRounding;
        } else {
            min = minRange;
        }
    } else if (minIssuance) {
        min = minIssuance;
        minExclusive = !hasRounding;
    } else {
        min = minRange;
    }

    return { min, max, minExclusive };
}

/**
 * Checks whether `(value, unit)` satisfies the standard's inclusive validity bounds.
 */
export function validateValidityDuration(
    value: number,
    unit: ValidityUnit,
    bounds: ValidityBounds,
    now: Date = new Date(),
): ValidityCheckResult {
    if (!Number.isInteger(value) || value < 1) {
        return { valid: false, reason: 'too_short' };
    }
    if (value > MAX_VALIDITY_VALUE) {
        return { valid: false, reason: 'too_long' };
    }
    const candidateMs = addIsoDurationUtc(now, {
        value,
        unit,
        raw: `P${value}${unit}`,
    }).getTime();
    if (bounds.min) {
        const minMs = addIsoDurationUtc(now, bounds.min).getTime();
        if (bounds.minExclusive ? candidateMs <= minMs : candidateMs < minMs) {
            return { valid: false, reason: 'too_short' };
        }
    }
    if (bounds.max && candidateMs > addIsoDurationUtc(now, bounds.max).getTime()) {
        return { valid: false, reason: 'too_long' };
    }
    return { valid: true };
}

function approxDays(duration: ParsedIsoDuration): number {
    if (duration.unit === 'Y') return duration.value * 365.25;
    if (duration.unit === 'M') return duration.value * 30.4375;
    return duration.value;
}

function unitDays(unit: ValidityUnit): number {
    if (unit === 'Y') return 365.25;
    if (unit === 'M') return 30.4375;
    return 1;
}

/**
 * Returns HTML number-input `{ min, max }` expressed in `unit`.
 * Omits `max` when the maximum duration is smaller than 1 `unit` (never returns `max < min`).
 */
export function getUnitInputBounds(
    unit: ValidityUnit,
    bounds: ValidityBounds,
    now: Date = new Date(),
): { min: number; max?: number } {
    let min = 1;
    if (bounds.min) {
        if (bounds.min.unit === unit) {
            min = bounds.minExclusive ? bounds.min.value + 1 : bounds.min.value;
        } else {
            const targetMs = addIsoDurationUtc(now, bounds.min).getTime();
            let est = Math.max(1, Math.floor(approxDays(bounds.min) / unitDays(unit)) - 2);
            while (est < MAX_VALIDITY_VALUE) {
                const candidateMs = addIsoDurationUtc(now, {
                    value: est,
                    unit,
                    raw: `P${est}${unit}`,
                }).getTime();
                if (bounds.minExclusive ? candidateMs > targetMs : candidateMs >= targetMs) {
                    break;
                }
                est += 1;
            }
            min = est;
        }
    }

    let max: number | undefined;
    if (bounds.max) {
        if (bounds.max.unit === unit) {
            max = bounds.max.value >= min ? bounds.max.value : undefined;
        } else {
            const targetMs = addIsoDurationUtc(now, bounds.max).getTime();
            let est = Math.max(0, Math.ceil(approxDays(bounds.max) / unitDays(unit)) + 2);
            while (
                est > 0 &&
                addIsoDurationUtc(now, { value: est, unit, raw: `P${est}${unit}` }).getTime() >
                    targetMs
            ) {
                est -= 1;
            }
            max = est >= min ? est : undefined;
        }
    }

    return { min, max };
}

/**
 * Resolves the initial validity duration when switching to `parsedStandard`,
 * clamping out-of-range defaults into the standard's allowed bounds.
 */
export function resolveDefaultValidityForStandard(
    parsedStandard: VoucherStandardDefinition,
    fallbackValue: number,
    fallbackUnit: ValidityUnit,
    now: Date = new Date(),
): { value: number; unit: ValidityUnit } {
    const parsedDefault = parseIsoDuration(
        parsedStandard.mutable?.appConfig?.defaultValidityDuration,
    );
    const candidate: { value: number; unit: ValidityUnit } = parsedDefault
        ? { value: parsedDefault.value, unit: parsedDefault.unit }
        : {
              value: Number.isInteger(fallbackValue) && fallbackValue >= 1 ? fallbackValue : 1,
              unit: fallbackUnit,
          };

    const bounds = getValidityDurationBounds(parsedStandard, now);
    const check = validateValidityDuration(candidate.value, candidate.unit, bounds, now);
    if (check.valid) {
        return candidate;
    }
    if (check.reason === 'too_short' && bounds.min) {
        const bumped = bounds.minExclusive ? bounds.min.value + 1 : bounds.min.value;
        const bumpedCheck = validateValidityDuration(bumped, bounds.min.unit, bounds, now);
        if (bumpedCheck.valid) {
            return { value: bumped, unit: bounds.min.unit };
        }
        // Fallback to days if bumping by 1 year/month overshoots max
        const dayBounds = getUnitInputBounds('D', bounds, now);
        return { value: dayBounds.min, unit: 'D' };
    }
    if (check.reason === 'too_long' && bounds.max) {
        return { value: bounds.max.value, unit: bounds.max.unit };
    }
    return candidate;
}
