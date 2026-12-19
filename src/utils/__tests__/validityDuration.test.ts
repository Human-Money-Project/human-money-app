import { describe, it, expect } from 'vitest';
import {
    addIsoDurationUtc,
    getUnitInputBounds,
    getValidityDurationBounds,
    parseIsoDuration,
    resolveDefaultValidityForStandard,
    validateValidityDuration,
} from '../validityDuration';
import type { VoucherStandardDefinition } from '../../types';

function makeStandard(overrides: {
    range?: string[];
    minIssuance?: string;
    defaultDuration?: string;
}): VoucherStandardDefinition {
    return {
        immutable: {
            identity: { uuid: 'std-1', name: 'TestStd' },
            issuance: {
                validityDurationRange: overrides.range,
                issuanceMinimumValidityDuration: overrides.minIssuance,
                defaultValidityDuration: overrides.defaultDuration,
            },
        },
    } as unknown as VoucherStandardDefinition;
}

describe('validityDuration helpers', () => {
    const fixedNow = new Date('2026-01-31T12:00:00.000Z');

    it('parses valid single-unit ISO durations and rejects invalid or out-of-range values', () => {
        expect(parseIsoDuration('P1Y')).toEqual({ value: 1, unit: 'Y', raw: 'P1Y' });
        expect(parseIsoDuration(' 12m ')).toEqual({ value: 12, unit: 'M', raw: 'P12M' });
        expect(parseIsoDuration('P30D')).toEqual({ value: 30, unit: 'D', raw: 'P30D' });
        expect(parseIsoDuration('P0D')).toBeNull();
        expect(parseIsoDuration('P1Y2M')).toBeNull();
        expect(parseIsoDuration('P10001D')).toBeNull();
        expect(parseIsoDuration('')).toBeNull();
    });

    it('clamps end-of-month dates in UTC for months/years and handles leap years', () => {
        const plusOneMonth = addIsoDurationUtc(fixedNow, { value: 1, unit: 'M', raw: 'P1M' });
        expect(plusOneMonth.toISOString()).toBe('2026-02-28T12:00:00.000Z');

        const leapNow = new Date('2024-02-29T08:00:00.000Z');
        const plusOneYear = addIsoDurationUtc(leapNow, { value: 1, unit: 'Y', raw: 'P1Y' });
        expect(plusOneYear.toISOString()).toBe('2025-02-28T08:00:00.000Z');

        const plusOneDay = addIsoDurationUtc(fixedNow, { value: 1, unit: 'D', raw: 'P1D' });
        expect(plusOneDay.toISOString()).toBe('2026-02-01T12:00:00.000Z');
    });

    it('validates exact inclusive min/max boundaries and rejects <= 0', () => {
        const bounds = getValidityDurationBounds(
            makeStandard({ range: ['P6M', 'P3Y'], minIssuance: 'P1Y' }),
            fixedNow,
        );
        expect(bounds.min).toEqual({ value: 1, unit: 'Y', raw: 'P1Y' });
        expect(bounds.max).toEqual({ value: 3, unit: 'Y', raw: 'P3Y' });

        expect(validateValidityDuration(0, 'M', bounds, fixedNow)).toEqual({
            valid: false,
            reason: 'too_short',
        });
        expect(validateValidityDuration(11, 'M', bounds, fixedNow)).toEqual({
            valid: false,
            reason: 'too_short',
        });
        expect(validateValidityDuration(1, 'Y', bounds, fixedNow)).toEqual({ valid: true });
        expect(validateValidityDuration(12, 'M', bounds, fixedNow)).toEqual({ valid: true });
        expect(validateValidityDuration(3, 'Y', bounds, fixedNow)).toEqual({ valid: true });
        expect(validateValidityDuration(37, 'M', bounds, fixedNow)).toEqual({
            valid: false,
            reason: 'too_long',
        });
    });

    it('computes unit input bounds without returning max < min', () => {
        const shortBounds = getValidityDurationBounds(makeStandard({ range: ['P1M', 'P6M'] }), fixedNow);
        expect(getUnitInputBounds('M', shortBounds, fixedNow)).toEqual({ min: 1, max: 6 });
        expect(getUnitInputBounds('Y', shortBounds, fixedNow)).toEqual({ min: 1, max: undefined });
    });

    it('clamps out-of-range standard defaults into allowed bounds', () => {
        const std = makeStandard({ range: ['P1Y', 'P5Y'], defaultDuration: 'P1M' });
        expect(resolveDefaultValidityForStandard(std, 1, 'M', fixedNow)).toEqual({
            value: 1,
            unit: 'Y',
        });
        const tooLongStd = makeStandard({ range: ['P1M', 'P6M'], defaultDuration: 'P2Y' });
        expect(resolveDefaultValidityForStandard(tooLongStd, 2, 'Y', fixedNow)).toEqual({
            value: 6,
            unit: 'M',
        });
    });
});
