/**
 * Cleans a BIP-39 mnemonic phrase or word input by:
 * - Converting all characters to lowercase
 * - Replacing common delimiters, numbers, and punctuation with spaces
 * - Replacing tabs, carriage returns, and newlines with spaces
 * - Collapsing multiple consecutive spaces into a single space
 * - Trimming leading and trailing spaces
 */
export const cleanSeedText = (text: string): string => {
    return text
        .toLowerCase()
        .replace(/[0-9.,\-:]/g, ' ') // Remove digits and punctuation
        .replace(/[\r\n\t]/g, ' ')      // Replace tabs and newlines with space
        .replace(/\s+/g, ' ')          // Collapse multiple spaces
        .trim();
};

/**
 * Picks 3 strictly ascending, 0-based control word indices stratified across
 * start, middle, and end buckets while excluding fixed edge words (0 and
 * wordCount - 1) so column-vs-row transposition mistakes cannot pass unnoticed.
 */
export const pickControlWordIndices = (wordCount: number): [number, number, number] => {
    const count = Math.max(6, Math.floor(wordCount));
    const third = Math.floor(count / 3);

    const bucket1Start = 1;
    const bucket1End = Math.max(bucket1Start, third - 1);

    const bucket2Start = Math.max(bucket1End + 1, third);
    const bucket2End = Math.max(bucket2Start, 2 * third - 1);

    const bucket3Start = Math.max(bucket2End + 1, 2 * third);
    const bucket3End = Math.max(bucket3Start, count - 2);

    const pickFromRange = (start: number, end: number): number => {
        const span = end - start + 1;
        return start + Math.floor(Math.random() * span);
    };

    return [
        pickFromRange(bucket1Start, bucket1End),
        pickFromRange(bucket2Start, bucket2End),
        pickFromRange(bucket3Start, bucket3End),
    ];
};

/**
 * Splits a seed word list into two vertical top-to-bottom columns
 * (1..half in `left`, half+1..N in `right`), preserving original 0-based indices.
 */
export const splitSeedColumns = <T>(
    items: readonly T[]
): {
    left: Array<{ item: T; index: number }>;
    right: Array<{ item: T; index: number }>;
} => {
    const half = Math.ceil(items.length / 2);
    return {
        left: items.slice(0, half).map((item, idx) => ({ item, index: idx })),
        right: items.slice(half).map((item, idx) => ({ item, index: half + idx })),
    };
};
