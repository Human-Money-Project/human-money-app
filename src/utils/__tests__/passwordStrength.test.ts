import { describe, expect, it } from 'vitest';
import { evaluatePasswordStrength } from '../passwordStrength';

describe('evaluatePasswordStrength', () => {
    it('classifies empty and under-8 passwords accurately', () => {
        expect(evaluatePasswordStrength('')).toEqual({
            level: 'empty',
            score: 0,
            isPinLike: false,
            tips: [],
        });
        expect(evaluatePasswordStrength('abc12')).toEqual({
            level: 'too_short',
            score: 0,
            isPinLike: false,
            tips: ['addLength'],
        });
        expect(evaluatePasswordStrength('123456')).toEqual({
            level: 'too_short',
            score: 0,
            isPinLike: true,
            tips: ['avoidPhoneCode', 'usePassphrase'],
        });
    });

    it('flags pure digit codes and trivial sequences as weak with phone-code warning', () => {
        const digits = evaluatePasswordStrength('19842026');
        expect(digits.level).toBe('weak');
        expect(digits.isPinLike).toBe(true);
        expect(digits.tips).toContain('avoidPhoneCode');

        expect(evaluatePasswordStrength('aaaaaaaa').level).toBe('weak');
        expect(evaluatePasswordStrength('abcdefgh').level).toBe('weak');
    });

    it('rewards simple 3-4 word passphrases without requiring special characters', () => {
        const threeWords = evaluatePasswordStrength('sonne berg kaffee');
        expect(threeWords.score).toBeGreaterThanOrEqual(3);
        expect(threeWords.isPinLike).toBe(false);

        const fourWords = evaluatePasswordStrength('sonne-berg-kaffee-fluss');
        expect(fourWords.level).toBe('very_strong');
        expect(fourWords.score).toBe(4);
        expect(fourWords.tips).toEqual([]);
    });
});
