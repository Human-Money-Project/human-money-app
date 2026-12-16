import { describe, expect, it } from 'vitest';
import { formatUtcCalendarDate } from '../format';

describe('formatUtcCalendarDate', () => {
  it('formats late-evening UTC timestamps using their UTC calendar date', () => {
    // 2026-12-31T23:59:59Z should format as Dec 31, 2026 even in UTC+1/+12 timezones
    const unixSecs = Math.floor(Date.UTC(2026, 11, 31, 23, 59, 59) / 1000);
    const formatted = formatUtcCalendarDate(unixSecs);
    const expectedUtc = new Intl.DateTimeFormat(undefined, { timeZone: 'UTC' }).format(
      new Date(Date.UTC(2026, 11, 31)),
    );
    expect(formatted).toBe(expectedUtc);
  });

  it('returns Invalid Date for NaN inputs', () => {
    expect(formatUtcCalendarDate(Number.NaN)).toBe('Invalid Date');
  });
});
