import { describe, it, expect, vi } from 'vitest';
import { cleanSeedText, pickControlWordIndices, splitSeedColumns } from '../seedUtils';

describe('seedUtils - cleanSeedText', () => {
    it('converts letters to lowercase', () => {
        expect(cleanSeedText('APPLE BANANA CHERRY')).toBe('apple banana cherry');
    });

    it('removes numbers and numbered prefixes', () => {
        expect(cleanSeedText('1. apple 2. banana 3. cherry')).toBe('apple banana cherry');
        expect(cleanSeedText('12: apple 24: banana')).toBe('apple banana');
        expect(cleanSeedText('1-apple 2-banana')).toBe('apple banana');
    });

    it('removes punctuation like commas, dots, colons, and dashes', () => {
        expect(cleanSeedText('apple, banana, cherry.')).toBe('apple banana cherry');
        expect(cleanSeedText('apple-banana-cherry')).toBe('apple banana cherry');
        expect(cleanSeedText('apple:banana:cherry')).toBe('apple banana cherry');
    });

    it('replaces tabs, newlines and carriage returns with spaces', () => {
        expect(cleanSeedText('apple\tbanana\ncherry\rdate')).toBe('apple banana cherry date');
    });

    it('collapses multiple consecutive spaces and trims leading/trailing spaces', () => {
        expect(cleanSeedText('   apple    banana   ')).toBe('apple banana');
    });

    it('returns empty string for empty or punctuation/digit-only input and normalizes numbered multiline seed pastes', () => {
        expect(cleanSeedText('')).toBe('');
        expect(cleanSeedText('1. 2: 3-\r\n\t')).toBe('');
        expect(cleanSeedText('1. Abandon\n2: ABILITY\t3-able,')).toBe('abandon ability able');
    });
});

describe('seedUtils - pickControlWordIndices', () => {
    it('picks 3 strictly ascending stratified indices for 12-word seeds without edge positions 0 or 11', () => {
        const randomSpy = vi.spyOn(Math, 'random');
        try {
            randomSpy.mockReturnValue(0);
            expect(pickControlWordIndices(12)).toEqual([1, 4, 8]);

            randomSpy.mockReturnValue(0.5);
            expect(pickControlWordIndices(12)).toEqual([2, 6, 9]);

            randomSpy.mockReturnValue(0.9999);
            expect(pickControlWordIndices(12)).toEqual([3, 7, 10]);
        } finally {
            randomSpy.mockRestore();
        }
    });

    it('picks 3 strictly ascending stratified indices for 24-word seeds without edge positions 0 or 23', () => {
        const randomSpy = vi.spyOn(Math, 'random');
        try {
            randomSpy.mockReturnValue(0);
            expect(pickControlWordIndices(24)).toEqual([1, 8, 16]);

            randomSpy.mockReturnValue(0.5);
            expect(pickControlWordIndices(24)).toEqual([4, 12, 19]);

            randomSpy.mockReturnValue(0.9999);
            expect(pickControlWordIndices(24)).toEqual([7, 15, 22]);
        } finally {
            randomSpy.mockRestore();
        }
    });
});

describe('seedUtils - splitSeedColumns', () => {
    it('splits 12 words into top-to-bottom columns 0..5 and 6..11', () => {
        const words = Array.from({ length: 12 }, (_, i) => `w${i + 1}`);
        const { left, right } = splitSeedColumns(words);

        expect(left.map((e) => e.index)).toEqual([0, 1, 2, 3, 4, 5]);
        expect(left.map((e) => e.item)).toEqual(['w1', 'w2', 'w3', 'w4', 'w5', 'w6']);
        expect(right.map((e) => e.index)).toEqual([6, 7, 8, 9, 10, 11]);
        expect(right.map((e) => e.item)).toEqual(['w7', 'w8', 'w9', 'w10', 'w11', 'w12']);
    });

    it('splits 24 words into top-to-bottom columns 0..11 and 12..23', () => {
        const words = Array.from({ length: 24 }, (_, i) => `w${i + 1}`);
        const { left, right } = splitSeedColumns(words);

        expect(left).toHaveLength(12);
        expect(left[0]).toEqual({ item: 'w1', index: 0 });
        expect(left[11]).toEqual({ item: 'w12', index: 11 });
        expect(right).toHaveLength(12);
        expect(right[0]).toEqual({ item: 'w13', index: 12 });
        expect(right[11]).toEqual({ item: 'w24', index: 23 });
    });
});
