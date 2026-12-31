import { describe, expect, it } from 'vitest';
import type { Contact } from '../../types';
import {
    contactMatchesQuery,
    findDuplicateGuardianGroups,
    formatGroupedContactName,
    groupContactsForDisplay,
    resolveContactAccountSuffix,
} from '../contactGrouping';

function makeContact(overrides: Partial<Contact> & { did: string }): Contact {
    return {
        profile: { id: overrides.did, firstName: 'Bob', lastName: 'Muster' },
        tags: [],
        addedAt: '2026-01-01T00:00:00Z',
        ...overrides,
    };
}

describe('contactGrouping', () => {
    it('resolves suffix order: accountLabel -> distinct name -> short DID tail, disambiguating duplicates', () => {
        const cPhone = makeContact({
            did: 'did:key:z6MkPhone111111ab12',
            groupId: 'g1',
            groupName: 'Bob Muster',
            accountLabel: 'Handy',
        });
        const cBakery = makeContact({
            did: 'did:key:z6MkBakery22222cd34',
            profile: { id: 'did:key:z6MkBakery22222cd34', organization: 'Bäckerei Müller' },
            groupId: 'g1',
            groupName: 'Bob Muster',
        });
        const cSameName = makeContact({
            did: 'did:key:z6MkSame3333333ef56',
            profile: { id: 'did:key:z6MkSame3333333ef56', firstName: 'Bob', lastName: 'Muster' },
            groupId: 'g1',
            groupName: 'Bob Muster',
        });
        const all = [cPhone, cBakery, cSameName];

        expect(formatGroupedContactName(cPhone, all)).toBe('Bob Muster · Handy');
        expect(formatGroupedContactName(cBakery, all)).toBe('Bob Muster · Bäckerei Müller');
        expect(formatGroupedContactName(cSameName, all)).toBe('Bob Muster · …ef56');

        // Duplicate manual labels inside the same group get short DID tails.
        const dupA = makeContact({
            did: 'did:key:z6MkDupA111111aa11',
            groupId: 'g2',
            groupName: 'Anna',
            accountLabel: 'Handy',
        });
        const dupB = makeContact({
            did: 'did:key:z6MkDupB222222bb22',
            groupId: 'g2',
            groupName: 'Anna',
            accountLabel: 'Handy',
        });
        expect(resolveContactAccountSuffix(dupA, [dupA, dupB], 'Anna')).toBe('Handy (…aa11)');
        expect(resolveContactAccountSuffix(dupB, [dupA, dupB], 'Anna')).toBe('Handy (…bb22)');
    });

    it('renders singleton groupId contacts as normal standalone entries and reports partial filter matches', () => {
        const orphan = makeContact({
            did: 'did:key:z6MkOrphan11111111',
            profile: { id: 'did:key:z6MkOrphan11111111', firstName: 'Clara' },
            groupId: 'stale-single',
            groupName: 'Stale Group',
        });
        const bob1 = makeContact({
            did: 'did:key:z6MkBob11111111111',
            groupId: 'g-bob',
            groupName: 'Bob Muster',
            accountLabel: 'Handy',
            addedAt: '2026-01-01T00:00:00Z',
        });
        const bob2 = makeContact({
            did: 'did:key:z6MkBob22222222222',
            groupId: 'g-bob',
            groupName: 'Bob Muster',
            accountLabel: 'Tresor',
            addedAt: '2026-01-02T00:00:00Z',
        });
        const all = [orphan, bob1, bob2];

        const filteredRows = groupContactsForDisplay([orphan, bob2], all);
        expect(filteredRows).toHaveLength(2);
        expect(filteredRows[0]).toEqual({ kind: 'single', contact: orphan });
        expect(filteredRows[1]).toEqual({
            kind: 'group',
            groupId: 'g-bob',
            groupName: 'Bob Muster',
            allMembers: [bob1, bob2],
            visibleMembers: [bob2],
        });

        expect(contactMatchesQuery(bob2, 'tresor')).toBe(true);
        expect(contactMatchesQuery(bob2, 'bob muster')).toBe(true);
        expect(contactMatchesQuery(bob2, 'handy')).toBe(false);
    });

    it('detects duplicate guardian groups only when 2+ members of the same group are selected', () => {
        const bob1 = makeContact({
            did: 'did:key:z6MkBob11111111111',
            groupId: 'g-bob',
            groupName: 'Bob Muster',
            accountLabel: 'Handy',
        });
        const bob2 = makeContact({
            did: 'did:key:z6MkBob22222222222',
            groupId: 'g-bob',
            groupName: 'Bob Muster',
            accountLabel: 'Tresor',
        });
        const maria = makeContact({
            did: 'did:key:z6MkMaria333333333',
            profile: { id: 'did:key:z6MkMaria333333333', firstName: 'Maria' },
        });

        expect(findDuplicateGuardianGroups([bob1, maria])).toEqual([]);
        const dups = findDuplicateGuardianGroups([bob1, bob2, maria]);
        expect(dups).toHaveLength(1);
        expect(dups[0].groupName).toBe('Bob Muster');
        expect(dups[0].members.map((m) => m.did)).toEqual([bob1.did, bob2.did]);
    });
});
