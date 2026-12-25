import { afterEach, describe, expect, it, vi } from 'vitest';
import { formatSummary, formatUtcCalendarDate } from '../format';

describe('formatUtcCalendarDate', () => {
  afterEach(() => {
    vi.restoreAllMocks();
  });

  it('passes timeZone=UTC to Intl.DateTimeFormat for both Unix seconds and Date objects across UTC day boundaries', () => {
    const RealDateTimeFormat = Intl.DateTimeFormat;
    const observedOptions: Array<Intl.DateTimeFormatOptions | undefined> = [];
    vi.spyOn(Intl, 'DateTimeFormat').mockImplementation((...args) => {
      observedOptions.push(args[1]);
      return new RealDateTimeFormat(...args);
    });

    const lateUnix = Math.floor(Date.UTC(2026, 11, 31, 23, 59, 59) / 1000);
    const earlyDate = new Date(Date.UTC(2027, 0, 1, 0, 0, 1));

    const formattedUnix = formatUtcCalendarDate(lateUnix);
    const formattedDate = formatUtcCalendarDate(earlyDate);

    expect(observedOptions).toEqual([{ timeZone: 'UTC' }, { timeZone: 'UTC' }]);
    expect(formattedUnix).toBe(new RealDateTimeFormat(undefined, { timeZone: 'UTC' }).format(new Date(Date.UTC(2026, 11, 31))));
    expect(formattedDate).toBe(new RealDateTimeFormat(undefined, { timeZone: 'UTC' }).format(new Date(Date.UTC(2027, 0, 1))));
  });

  it('returns Invalid Date for NaN numbers and invalid Date instances', () => {
    expect(formatUtcCalendarDate(Number.NaN)).toBe('Invalid Date');
    expect(formatUtcCalendarDate(new Date(Number.NaN))).toBe('Invalid Date');
  });
});

describe('formatSummary', () => {
  it('preserves exact unit label without hardcoded English plural suffix', () => {
    expect(formatSummary(undefined, { Stunde: 3 })).toBe('3 Stunde');
    expect(formatSummary(undefined, { Gutschein: 1 })).toBe('1 Gutschein');
  });

  it('delegates unit pluralization to optional formatUnit callback with exact amount', () => {
    const mockFormatUnit = vi.fn((unit: string, amount: string | number) =>
      Number(amount) === 1 ? unit : `${unit}e`,
    );
    expect(formatSummary({ 'TEST-Talent': '25.00' }, undefined, mockFormatUnit)).toMatch(
      /25[.,]00 TEST-Talente/,
    );
    expect(mockFormatUnit).toHaveBeenCalledWith('TEST-Talent', '25.00');
  });
});
