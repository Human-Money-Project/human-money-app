// src/utils/contactGrouping.ts
import type { Contact } from '../types';

export type AddressBookDisplayRow =
    | { kind: 'single'; contact: Contact }
    | {
          kind: 'group';
          groupId: string;
          groupName: string;
          allMembers: Contact[];
          visibleMembers: Contact[];
      };

export interface DuplicateGuardianGroup {
    groupId: string;
    groupName: string;
    members: Contact[];
}

export function shortDidSuffix(did: string): string {
    const trimmed = (did || '').trim();
    if (trimmed.length <= 4) return trimmed;
    return `…${trimmed.slice(-4)}`;
}

export function getBaseContactName(contact: Pick<Contact, 'profile'>): string {
    const firstLast = `${contact.profile?.firstName || ''} ${contact.profile?.lastName || ''}`.trim();
    if (firstLast) return firstLast;
    const org = (contact.profile?.organization || '').trim();
    if (org) return org;
    const community = (contact.profile?.community || '').trim();
    if (community) return community;
    return '';
}

function getNormalizedGroupId(contact: Pick<Contact, 'groupId'>): string | null {
    const gid = contact.groupId?.trim();
    return gid ? gid : null;
}

export function getContactGroupMembers(
    contacts: readonly Contact[],
    groupId?: string | null,
): Contact[] {
    const gid = groupId?.trim();
    if (!gid) return [];
    return contacts
        .filter((c) => getNormalizedGroupId(c) === gid)
        .slice()
        .sort((a, b) => {
            const addedCmp = (a.addedAt || '').localeCompare(b.addedAt || '');
            if (addedCmp !== 0) return addedCmp;
            return a.did.localeCompare(b.did);
        });
}

export function getGroupDisplayName(members: readonly Contact[]): string {
    const explicit = members.find((m) => m.groupName?.trim())?.groupName?.trim();
    if (explicit) return explicit;
    for (const m of members) {
        const base = getBaseContactName(m);
        if (base) return base;
    }
    return members[0] ? shortDidSuffix(members[0].did) : '';
}

function getRawAccountSuffix(contact: Contact, groupName: string): string {
    const label = contact.accountLabel?.trim();
    if (label) return label;
    const base = getBaseContactName(contact);
    if (base && base.toLowerCase() !== groupName.toLowerCase()) {
        return base;
    }
    return shortDidSuffix(contact.did);
}

/**
 * Resolves a unique display suffix for an account inside a 2..N local group:
 * 1. User-supplied `accountLabel` (e.g. "Handy", "Tresor")
 * 2. Contact's own name when different from the group name
 * 3. Short DID tail (`…ab12`) when empty or equal to group name
 * If two members in the same group resolve to the same suffix, appends ` (…ab12)`.
 */
export function resolveContactAccountSuffix(
    contact: Contact,
    groupMembers: readonly Contact[],
    groupNameOverride?: string,
): string {
    const groupName = groupNameOverride ?? getGroupDisplayName(groupMembers);
    const mine = getRawAccountSuffix(contact, groupName);
    const mineLower = mine.toLowerCase();
    const isDuplicate = groupMembers.some(
        (m) => m.did !== contact.did && getRawAccountSuffix(m, groupName).toLowerCase() === mineLower,
    );
    return isDuplicate ? `${mine} (${shortDidSuffix(contact.did)})` : mine;
}

/**
 * Formats a contact name consistently across the app:
 * - For contacts in a 2..N local group: `<groupName> · <suffix>`
 * - For standalone contacts: base name (or fallback / short DID tail)
 */
export function formatGroupedContactName(
    contact: Contact,
    allContacts: readonly Contact[],
    unnamedFallback?: string,
): string {
    const gid = getNormalizedGroupId(contact);
    if (gid) {
        const members = getContactGroupMembers(allContacts, gid);
        if (members.length >= 2) {
            const groupName = getGroupDisplayName(members);
            const suffix = resolveContactAccountSuffix(contact, members, groupName);
            return `${groupName} · ${suffix}`;
        }
    }
    const base = getBaseContactName(contact);
    if (base) return base;
    const label = contact.accountLabel?.trim();
    if (label) return label;
    return unnamedFallback || shortDidSuffix(contact.did);
}

export function contactMatchesQuery(contact: Contact, rawQuery: string): boolean {
    const q = rawQuery.trim().toLowerCase();
    if (!q) return true;
    return (
        contact.did.toLowerCase().includes(q) ||
        (contact.profile?.firstName || '').toLowerCase().includes(q) ||
        (contact.profile?.lastName || '').toLowerCase().includes(q) ||
        (contact.profile?.organization || '').toLowerCase().includes(q) ||
        (contact.profile?.community || '').toLowerCase().includes(q) ||
        (contact.accountLabel || '').toLowerCase().includes(q) ||
        (contact.groupName || '').toLowerCase().includes(q)
    );
}

/**
 * Groups filtered contacts into display rows using `allContacts` as the canonical source
 * for group membership so partial filter matches still show honest "X of Y accounts" context.
 */
export function groupContactsForDisplay(
    filteredContacts: readonly Contact[],
    allContacts: readonly Contact[],
): AddressBookDisplayRow[] {
    const allByGroup = new Map<string, Contact[]>();
    for (const c of allContacts) {
        const gid = getNormalizedGroupId(c);
        if (!gid) continue;
        const list = allByGroup.get(gid) ?? [];
        list.push(c);
        allByGroup.set(gid, list);
    }

    const visibleByGroup = new Map<string, Contact[]>();
    for (const c of filteredContacts) {
        const gid = getNormalizedGroupId(c);
        if (!gid) continue;
        const list = visibleByGroup.get(gid) ?? [];
        list.push(c);
        visibleByGroup.set(gid, list);
    }

    const emittedGroups = new Set<string>();
    const rows: AddressBookDisplayRow[] = [];

    for (const c of filteredContacts) {
        const gid = getNormalizedGroupId(c);
        const allMembers = gid ? allByGroup.get(gid) ?? [] : [];
        if (!gid || allMembers.length < 2) {
            rows.push({ kind: 'single', contact: c });
            continue;
        }
        if (emittedGroups.has(gid)) continue;
        emittedGroups.add(gid);

        const sortedAll = getContactGroupMembers(allContacts, gid);
        const visibleSet = new Set((visibleByGroup.get(gid) ?? []).map((m) => m.did));
        const visibleMembers = sortedAll.filter((m) => visibleSet.has(m.did));
        rows.push({
            kind: 'group',
            groupId: gid,
            groupName: getGroupDisplayName(sortedAll),
            allMembers: sortedAll,
            visibleMembers,
        });
    }

    return rows;
}

/**
 * Detects any local group represented by 2+ contacts among selected recovery guardians.
 */
export function findDuplicateGuardianGroups(
    selectedContacts: readonly Contact[],
): DuplicateGuardianGroup[] {
    const byGroup = new Map<string, Contact[]>();
    for (const c of selectedContacts) {
        const gid = getNormalizedGroupId(c);
        if (!gid) continue;
        const list = byGroup.get(gid) ?? [];
        list.push(c);
        byGroup.set(gid, list);
    }
    const duplicates: DuplicateGuardianGroup[] = [];
    for (const [groupId, members] of byGroup.entries()) {
        if (members.length >= 2) {
            duplicates.push({
                groupId,
                groupName: getGroupDisplayName(members),
                members,
            });
        }
    }
    return duplicates;
}
