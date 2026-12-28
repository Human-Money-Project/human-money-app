import { describe, it, expect } from 'vitest';
import type { TFunction } from 'i18next';
import {
    buildSuggestedContactTags,
    extractUsedContactTags,
    filterSuggestedContactTags,
    isContactTagSelected,
    resolveContactTagInput,
} from '../contactTagUtils';

const germanMap: Record<string, string> = {
    'contacts.tagFriends': 'Freunde',
    'contacts.tagBusiness': 'Geschäftlich',
    'contacts.tagFavorites': 'Favoriten',
};

const mockT = ((key: string, fallback?: string) =>
    germanMap[key] ?? (typeof fallback === 'string' ? fallback : key)) as unknown as TFunction;

describe('contactTagUtils', () => {
    it('extracts unique trimmed non-empty tags across contacts case-insensitively and canonicalizes predefined tags', () => {
        const result = extractUsedContactTags([
            { tags: ['Nachbarschaft', '  ', '', 'friends'] },
            { tags: ['nachbarschaft', ' Verein ', 'Friends'] },
            { tags: ['verein', 'business', 'Garten'] },
            {},
        ]);

        expect(result).toEqual(['Nachbarschaft', 'Friends', 'Verein', 'Business', 'Garten']);
    });

    it('orders suggested tags as predefined first, then used, then selected without case duplicates', () => {
        const result = buildSuggestedContactTags(
            ['Nachbarschaft', 'friends', 'Verein'],
            ['nachbarschaft', 'Sport', 'BUSINESS'],
        );

        expect(result).toEqual([
            'Friends',
            'Business',
            'Favorites',
            'Nachbarschaft',
            'Verein',
            'Sport',
        ]);
    });

    it('matches selected tags case-insensitively and ignores empty candidates', () => {
        expect(isContactTagSelected(['Nachbarschaft', 'friends'], 'nachbarschaft')).toBe(true);
        expect(isContactTagSelected(['Nachbarschaft', 'friends'], 'Friends')).toBe(true);
        expect(isContactTagSelected(['Nachbarschaft'], 'Verein')).toBe(false);
        expect(isContactTagSelected(['Nachbarschaft'], '   ')).toBe(false);
    });

    it('resolves localized predefined labels and existing casing variants to canonical tags', () => {
        expect(resolveContactTagInput('  freunde  ', ['Nachbarschaft'], mockT)).toBe('Friends');
        expect(resolveContactTagInput('geschäftlich', ['Nachbarschaft'], mockT)).toBe('Business');
        expect(resolveContactTagInput('nachbarschaft', ['Nachbarschaft'], mockT)).toBe('Nachbarschaft');
        expect(resolveContactTagInput('  Tauschkreis ', ['Nachbarschaft'], mockT)).toBe('Tauschkreis');
        expect(resolveContactTagInput('   ', ['Nachbarschaft'], mockT)).toBeNull();
    });

    it('filters suggested tags by both canonical key and localized display label', () => {
        const suggestions = ['Friends', 'Business', 'Favorites', 'Nachbarschaft', 'Verein'];

        expect(filterSuggestedContactTags(suggestions, '', mockT)).toEqual(suggestions);
        expect(filterSuggestedContactTags(suggestions, 'nachb', mockT)).toEqual(['Nachbarschaft']);
        expect(filterSuggestedContactTags(suggestions, 'freu', mockT)).toEqual(['Friends']);
        expect(filterSuggestedContactTags(suggestions, 'frie', mockT)).toEqual(['Friends']);
        expect(filterSuggestedContactTags(suggestions, 'unbekannt', mockT)).toEqual([]);
    });
});
