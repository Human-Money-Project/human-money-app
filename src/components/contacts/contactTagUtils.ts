import type { TFunction } from 'i18next';

export const PREDEFINED_CONTACT_TAGS = ['Friends', 'Business', 'Favorites'] as const;

const PREDEFINED_CONTACT_TAG_KEYS: Record<string, string> = {
    Friends: 'contacts.tagFriends',
    Business: 'contacts.tagBusiness',
    Favorites: 'contacts.tagFavorites',
};

const PREDEFINED_CONTACT_TAG_FALLBACKS: Record<string, string> = {
    Friends: 'Freunde',
    Business: 'Geschäftlich',
    Favorites: 'Favoriten',
};

/**
 * Localizes predefined contact tags for UI display while keeping stored
 * canonical keys backwards-compatible across saved contacts.
 */
export function localizeContactTag(tag: string, t: TFunction): string {
    const key = PREDEFINED_CONTACT_TAG_KEYS[tag];
    if (!key) return tag;
    return t(key, PREDEFINED_CONTACT_TAG_FALLBACKS[tag] || tag);
}

/**
 * Normalizes a tag key for case-insensitive matching.
 */
export function normalizeContactTagKey(tag: string): string {
    return tag.trim().toLocaleLowerCase();
}

const PREDEFINED_CONTACT_TAG_CANONICAL_BY_KEY = new Map<string, string>(
    PREDEFINED_CONTACT_TAGS.map((tag) => [normalizeContactTagKey(tag), tag]),
);

/**
 * Extracts unique, non-empty tags actually used across the given contacts.
 * Deduplicates case-insensitively while canonicalizing predefined tag keys
 * and preserving the first seen casing for custom tags.
 */
export function extractUsedContactTags(
    contacts: ReadonlyArray<{ tags?: readonly string[] | null }>,
): string[] {
    const seen = new Set<string>();
    const result: string[] = [];
    for (const contact of contacts) {
        for (const raw of contact.tags || []) {
            const trimmed = raw.trim();
            if (!trimmed) continue;
            const key = normalizeContactTagKey(trimmed);
            if (seen.has(key)) continue;
            seen.add(key);
            result.push(PREDEFINED_CONTACT_TAG_CANONICAL_BY_KEY.get(key) ?? trimmed);
        }
    }
    return result;
}

/**
 * Builds the ordered list of suggested tag chips for the contact dialog:
 * predefined tags first, then previously used tags, then currently selected tags.
 * Deduplicates case-insensitively while keeping the earliest casing.
 */
export function buildSuggestedContactTags(
    usedTags: readonly string[],
    selectedTags: readonly string[],
): string[] {
    const seen = new Set<string>();
    const result: string[] = [];
    for (const group of [PREDEFINED_CONTACT_TAGS, usedTags, selectedTags]) {
        for (const raw of group) {
            const trimmed = raw.trim();
            if (!trimmed) continue;
            const key = normalizeContactTagKey(trimmed);
            if (seen.has(key)) continue;
            seen.add(key);
            result.push(trimmed);
        }
    }
    return result;
}

/**
 * Checks whether a tag is active in a contact's tag list (case-insensitive).
 */
export function isContactTagSelected(selectedTags: readonly string[], candidate: string): boolean {
    const targetKey = normalizeContactTagKey(candidate);
    if (!targetKey) return false;
    return selectedTags.some((tag) => normalizeContactTagKey(tag) === targetKey);
}

/**
 * Resolves user-typed tag input against predefined tags (key and localized label)
 * and existing tags so casing variants or localized defaults never create duplicates.
 */
export function resolveContactTagInput(
    raw: string,
    existingTags: readonly string[],
    t: TFunction,
): string | null {
    const trimmed = raw.trim();
    if (!trimmed) return null;
    const key = normalizeContactTagKey(trimmed);

    for (const predefined of PREDEFINED_CONTACT_TAGS) {
        if (
            normalizeContactTagKey(predefined) === key ||
            normalizeContactTagKey(localizeContactTag(predefined, t)) === key
        ) {
            return predefined;
        }
    }

    for (const existing of existingTags) {
        const cleanExisting = existing.trim();
        if (cleanExisting && normalizeContactTagKey(cleanExisting) === key) {
            return cleanExisting;
        }
    }

    return trimmed;
}

/**
 * Filters suggested tag chips by the current input query, matching both
 * canonical keys and localized display labels.
 */
export function filterSuggestedContactTags(
    suggestedTags: readonly string[],
    query: string,
    t: TFunction,
): string[] {
    const normalizedQuery = normalizeContactTagKey(query);
    if (!normalizedQuery) return [...suggestedTags];
    return suggestedTags.filter((tag) => {
        if (normalizeContactTagKey(tag).includes(normalizedQuery)) return true;
        return normalizeContactTagKey(localizeContactTag(tag, t)).includes(normalizedQuery);
    });
}
