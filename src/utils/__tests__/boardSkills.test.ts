import { describe, it, expect, beforeEach, vi } from 'vitest';
import {
    SHOW_PERMANENT_OFFERS_STORAGE_KEY,
    buildPermanentOfferItems,
    filterPermanentOffers,
    readShowPermanentOffers,
    writeShowPermanentOffers,
} from '../boardSkills';
import type { FrontendMarketPerson, FrontendMyMarketProfile } from '../../types';

const nowSecs = Math.floor(Date.now() / 1000);

function makePerson(overrides: Partial<FrontendMarketPerson> = {}): FrontendMarketPerson {
    return {
        did: 'did:key:z6MkuAlice',
        profile: {
            id: 'did:key:z6MkuAlice',
            firstName: 'Alice',
            lastName: 'Bauer',
            address: { city: 'Freiburg' },
            coordinates: '47.999,7.842',
        },
        skills: [
            {
                title: 'Fahrradreparatur',
                text: 'Bremsen und Schaltung',
                pricing: 'Free',
                isRemote: false,
                origin: 'card',
            },
        ],
        activeAds: [],
        adsPending: 0,
        allowInquiries: true,
        sources: [{ kind: 'card', hops: 1 }],
        asOf: nowSecs,
        standards: [],
        trust: 'trusted',
        canForward: false,
        cardSyncs: [],
        ...overrides,
    };
}

function makeMyProfile(overrides: Partial<FrontendMyMarketProfile> = {}): FrontendMyMarketProfile {
    return {
        profile: {
            id: 'did:key:z6MkuMe',
            firstName: 'Ich',
            lastName: 'Selbst',
            address: { city: 'Freiburg' },
            coordinates: '47.999,7.842',
        },
        visibility: {
            name: 'everyone',
            organization: 'everyone',
            community: 'everyone',
            city: 'everyone',
            url: 'everyone',
            picture: 'everyone',
            street: 'contacts',
            email: 'contacts',
            phone: 'contacts',
            coordinates: 'everyone',
            gender: 'nobody',
        },
        skills: [
            {
                title: 'Gartenhilfe',
                text: 'Hochbeete anlegen',
                pricing: '20 Minuto',
                isRemote: false,
            },
        ],
        ads: [],
        maxHops: 2,
        allowInquiries: true,
        published: true,
        qrIsPartial: false,
        ...overrides,
    };
}

describe('boardSkills', () => {
    beforeEach(() => {
        localStorage.clear();
        vi.restoreAllMocks();
    });

    it('includes own skills only when myProfile.published is true and deduplicates ownDid from people', () => {
        const people = [
            makePerson(),
            makePerson({ did: 'did:key:z6MkuMe', profile: { id: 'did:key:z6MkuMe', firstName: 'Dup' } }),
        ];

        const unpublishedItems = buildPermanentOfferItems(
            people,
            makeMyProfile({ published: false }),
            'Unbekannt',
        );
        expect(unpublishedItems).toHaveLength(1);
        expect(unpublishedItems[0].skill.title).toBe('Fahrradreparatur');
        expect(unpublishedItems[0].isOwn).toBe(false);

        const publishedItems = buildPermanentOfferItems(
            people,
            makeMyProfile({ published: true }),
            'Unbekannt',
        );
        expect(publishedItems).toHaveLength(2);
        expect(publishedItems[0].skill.title).toBe('Gartenhilfe');
        expect(publishedItems[0].isOwn).toBe(true);
        expect(publishedItems[1].skill.title).toBe('Fahrradreparatur');
        expect(publishedItems[1].ownerCoordinates).toBe('47.999,7.842');
    });

    it('filters by kind, category, search query, and distance while keeping own and remote skills', () => {
        const aliceFar = makePerson({
            did: 'did:key:z6MkuFar',
            profile: {
                id: 'did:key:z6MkuFar',
                firstName: 'Clara',
                address: { city: 'Hamburg' },
                coordinates: '53.551,9.993',
            },
            skills: [
                { title: 'Holzarbeit', isRemote: false, origin: 'card' },
                { title: 'Übersetzungen', isRemote: true, origin: 'voucher' },
            ],
        });
        const bobNoCoords = makePerson({
            did: 'did:key:z6MkuNoCoords',
            profile: { id: 'did:key:z6MkuNoCoords', firstName: 'Bob', address: { city: 'Offenburg' } },
            skills: [{ title: 'Kochen', isRemote: false, origin: 'card' }],
        });
        const items = buildPermanentOfferItems([aliceFar, bobNoCoords], makeMyProfile(), 'Unbekannt');

        const base = {
            filterKind: 'all' as const,
            filterCategory: 'all' as const,
            searchQuery: '',
            maxDistanceKm: null,
            myCoordinates: '47.999,7.842',
            hasCoords: true,
        };

        // Only all & offer show permanent offers
        expect(filterPermanentOffers(items, { ...base, filterKind: 'offer' })).toHaveLength(4);
        expect(filterPermanentOffers(items, { ...base, filterKind: 'request' })).toEqual([]);
        expect(filterPermanentOffers(items, { ...base, filterKind: 'event' })).toEqual([]);

        // Concrete category hides skills (no silent miscategorization)
        expect(filterPermanentOffers(items, { ...base, filterCategory: 'crafts' })).toEqual([]);

        // Search matches owner city & skill title
        expect(
            filterPermanentOffers(items, { ...base, searchQuery: 'offenburg' }).map((i) => i.skill.title),
        ).toEqual(['Kochen']);

        // Distance filter keeps own + remote, excludes far and missing coordinates
        expect(
            filterPermanentOffers(items, { ...base, maxDistanceKm: 50 }).map((i) => i.skill.title),
        ).toEqual(['Gartenhilfe', 'Übersetzungen']);
    });

    it('reads and writes showPermanentOffers preference and defaults to true on storage errors', () => {
        expect(readShowPermanentOffers()).toBe(true);

        writeShowPermanentOffers(false);
        expect(localStorage.getItem(SHOW_PERMANENT_OFFERS_STORAGE_KEY)).toBe('false');
        expect(readShowPermanentOffers()).toBe(false);

        writeShowPermanentOffers(true);
        expect(readShowPermanentOffers()).toBe(true);

        vi.spyOn(Storage.prototype, 'getItem').mockImplementation(() => {
            throw new Error('blocked');
        });
        expect(readShowPermanentOffers()).toBe(true);

        const setItemSpy = vi.spyOn(Storage.prototype, 'setItem').mockImplementation(() => {
            throw new Error('quota');
        });
        expect(writeShowPermanentOffers(false)).toBeUndefined();
        expect(setItemSpy).toHaveBeenCalledWith(SHOW_PERMANENT_OFFERS_STORAGE_KEY, 'false');
    });
});
