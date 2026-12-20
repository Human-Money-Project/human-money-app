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
    roundUpValidityTo?: string;
    defaultDuration?: string;
}): VoucherStandardDefinition {
    return {
        immutable: {
            identity: { uuid: 'std-1', name: 'TestStd', issuerId: '0:is@did:key:zTest' },
            blueprint: { unit: 'Taler', abbreviation: 'T', collateralType: 'personal_guarantee' },
            features: {
                allowPartialTransfers: true,
                balancesAreSummable: true,
                testOnly: false,
                amountDecimalPlaces: 2,
                privacyMode: 'public',
                allowedTTypes: [],
            },
            issuance: {
                validityDurationRange: overrides.range ?? [],
                issuanceMinimumValidityDuration: overrides.minIssuance ?? '',
                roundUpValidityTo: overrides.roundUpValidityTo,
                additionalSignaturesRange: [],
                allowedSignatureRoles: [],
            },
            customRules: {},
        },
        mutable: {
            revision: 1,
            metadata: { issuerName: 'Test', keywords: [] },
            appConfig: { defaultValidityDuration: overrides.defaultDuration },
            i18n: {},
        },
    };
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

    it('enforces strict greater-than on issuanceMinimumValidityDuration when roundUpValidityTo is unset, and inclusive when set', () => {
        const strictBounds = getValidityDurationBounds(
            makeStandard({ range: ['P6M', 'P3Y'], minIssuance: 'P1Y' }),
            fixedNow,
        );
        expect(strictBounds.min).toEqual({ value: 1, unit: 'Y', raw: 'P1Y' });
        expect(strictBounds.minExclusive).toBe(true);
        expect(strictBounds.max).toEqual({ value: 3, unit: 'Y', raw: 'P3Y' });

        // Without rounding, core rejects exact P1Y / P12M (must be strictly > minIssuance)
        expect(validateValidityDuration(1, 'Y', strictBounds, fixedNow)).toEqual({
            valid: false,
            reason: 'too_short',
        });
        expect(validateValidityDuration(12, 'M', strictBounds, fixedNow)).toEqual({
            valid: false,
            reason: 'too_short',
        });
        expect(validateValidityDuration(13, 'M', strictBounds, fixedNow)).toEqual({ valid: true });
        expect(validateValidityDuration(2, 'Y', strictBounds, fixedNow)).toEqual({ valid: true });
        expect(validateValidityDuration(3, 'Y', strictBounds, fixedNow)).toEqual({ valid: true });
        expect(validateValidityDuration(37, 'M', strictBounds, fixedNow)).toEqual({
            valid: false,
            reason: 'too_long',
        });

        // With roundUpValidityTo set, exact min is accepted by the UI bound
        const roundedBounds = getValidityDurationBounds(
            makeStandard({ range: ['P6M', 'P3Y'], minIssuance: 'P1Y', roundUpValidityTo: 'P1Y' }),
            fixedNow,
        );
        expect(roundedBounds.minExclusive).toBe(false);
        expect(validateValidityDuration(1, 'Y', roundedBounds, fixedNow)).toEqual({ valid: true });
    });

    it('never returns max < min on cross-unit input bounds', () => {
        const shortBounds = getValidityDurationBounds(makeStandard({ range: ['P1M', 'P6M'] }), fixedNow);
        expect(getUnitInputBounds('M', shortBounds, fixedNow)).toEqual({ min: 1, max: 6 });
        expect(getUnitInputBounds('Y', shortBounds, fixedNow)).toEqual({ min: 1, max: undefined });

        // Cross-unit trap: min=P14M -> 2Y, max=P20M -> 1Y; must omit max instead of returning { min: 2, max: 1 }
        const crossBounds = getValidityDurationBounds(makeStandard({ range: ['P14M', 'P20M'] }), fixedNow);
        expect(getUnitInputBounds('Y', crossBounds, fixedNow)).toEqual({ min: 2, max: undefined });
        expect(getUnitInputBounds('M', crossBounds, fixedNow)).toEqual({ min: 14, max: 20 });
    });

    it('parses mutable.appConfig.defaultValidityDuration and clamps out-of-range defaults strictly into bounds', () => {
        // Distinct fallback (3, 'Y') proves mutable.appConfig.defaultValidityDuration ('P1M') is actually parsed
        const tooShortWithRounding = makeStandard({
            range: ['P1Y', 'P5Y'],
            roundUpValidityTo: 'P1Y',
            defaultDuration: 'P1M',
        });
        expect(resolveDefaultValidityForStandard(tooShortWithRounding, 3, 'Y', fixedNow)).toEqual({
            value: 1,
            unit: 'Y',
        });

        // Without rounding, clamping against issuanceMinimumValidityDuration bumps strictly past P1Y -> P2Y
        const tooShortStrict = makeStandard({
            range: ['P6M', 'P5Y'],
            minIssuance: 'P1Y',
            defaultDuration: 'P1M',
        });
        expect(resolveDefaultValidityForStandard(tooShortStrict, 3, 'Y', fixedNow)).toEqual({
            value: 2,
            unit: 'Y',
        });

        // Distinct fallback (2, 'M') proves defaultDuration ('P2Y') is parsed and clamped down to P6M
        const tooLongStd = makeStandard({ range: ['P1M', 'P6M'], defaultDuration: 'P2Y' });
        expect(resolveDefaultValidityForStandard(tooLongStd, 2, 'M', fixedNow)).toEqual({
            value: 6,
            unit: 'M',
        });

        // Day-unit fallback and invalid default string stay inside strict bounds
        const dayBoundsStd = makeStandard({ range: ['P10D', 'P30D'], defaultDuration: 'invalid' });
        expect(resolveDefaultValidityForStandard(dayBoundsStd, 5, 'D', fixedNow)).toEqual({
            value: 10,
            unit: 'D',
        });
        expect(resolveDefaultValidityForStandard(dayBoundsStd, 45, 'D', fixedNow)).toEqual({
            value: 30,
            unit: 'D',
        });
    });

    it('rejects malformed or out-of-range ISO duration strings and zero/negative values', () => {
        expect(parseIsoDuration('')).toBeNull();
        expect(parseIsoDuration('P0Y')).toBeNull();
        expect(parseIsoDuration('P-1M')).toBeNull();
        expect(parseIsoDuration('P1Y2M')).toBeNull();
        expect(parseIsoDuration('P10001D')).toBeNull();
        const bounds = getValidityDurationBounds(makeStandard({ range: ['P1M', 'P1Y'] }), fixedNow);
        expect(validateValidityDuration(0, 'M', bounds, fixedNow)).toEqual({
            valid: false,
            reason: 'too_short',
        });
        expect(validateValidityDuration(10001, 'D', bounds, fixedNow)).toEqual({
            valid: false,
            reason: 'too_long',
        });
    });
});
