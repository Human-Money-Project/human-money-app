export type PasswordStrengthLevel =
    | 'empty'
    | 'too_short'
    | 'weak'
    | 'fair'
    | 'strong'
    | 'very_strong';

export type PasswordStrengthTip = 'usePassphrase' | 'avoidPhoneCode' | 'addLength';

export interface PasswordStrengthResult {
    level: PasswordStrengthLevel;
    score: 0 | 1 | 2 | 3 | 4;
    isPinLike: boolean;
    tips: PasswordStrengthTip[];
}

function isSimpleSequence(value: string): boolean {
    if (value.length < 4) return false;
    let ascending = true;
    let descending = true;
    for (let i = 1; i < value.length; i += 1) {
        const diff = value.charCodeAt(i) - value.charCodeAt(i - 1);
        if (diff !== 1) ascending = false;
        if (diff !== -1) descending = false;
    }
    return ascending || descending;
}

/**
 * Lightweight, offline-only password strength evaluator.
 * Purely motivational: never blocks passwords of 8+ characters and never requires special symbols.
 */
export function evaluatePasswordStrength(password: string): PasswordStrengthResult {
    if (!password) {
        return { level: 'empty', score: 0, isPinLike: false, tips: [] };
    }

    const isPinLike = /^\d+$/.test(password);
    if (password.length < 8) {
        return {
            level: 'too_short',
            score: 0,
            isPinLike,
            tips: isPinLike ? ['avoidPhoneCode', 'usePassphrase'] : ['addLength'],
        };
    }

    const allSame = /^(.)\1+$/.test(password);
    if (isPinLike || allSame || isSimpleSequence(password)) {
        return {
            level: 'weak',
            score: 1,
            isPinLike,
            tips: isPinLike ? ['avoidPhoneCode', 'usePassphrase'] : ['usePassphrase'],
        };
    }

    let points = 0;
    if (password.length >= 10) points += 1;
    if (password.length >= 14) points += 1;
    if (password.length >= 18) points += 1;
    if (password.length >= 24) points += 1;

    const hasLower = /[a-zäöüß]/.test(password);
    const hasUpper = /[A-ZÄÖÜ]/.test(password);
    const hasDigit = /\d/.test(password);
    const hasSymbolOrSpace = /[^a-zA-ZäöüßÄÖÜ0-9]/.test(password);
    const variety = [hasLower, hasUpper, hasDigit, hasSymbolOrSpace].filter(Boolean).length;
    if (variety >= 2) points += 1;
    if (variety >= 3) points += 1;

    const wordCount = password
        .trim()
        .split(/[\s\-_.,;:]+/)
        .filter((w) => w.length >= 2).length;
    if (wordCount >= 3) points += 1;
    if (wordCount >= 4) points += 1;

    if (points <= 1) {
        return { level: 'weak', score: 1, isPinLike: false, tips: ['usePassphrase'] };
    }
    if (points <= 3) {
        return { level: 'fair', score: 2, isPinLike: false, tips: ['usePassphrase'] };
    }
    if (points <= 5) {
        return { level: 'strong', score: 3, isPinLike: false, tips: [] };
    }
    return { level: 'very_strong', score: 4, isPinLike: false, tips: [] };
}
