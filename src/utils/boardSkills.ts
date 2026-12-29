// src/utils/boardSkills.ts
import type {
    AdCategory,
    FrontendEntrySource,
    FrontendMarketPerson,
    FrontendMarketSkill,
    FrontendMyMarketProfile,
    FrontendTrustTier,
    VoucherTrustDto,
} from '../types';
import { calculateDistanceKm } from './geoUtils';
import { isExactSameUserId } from './userIdHelper';

function getAuthorMinHops(sources?: FrontendEntrySource[]): number {
    if (!sources || sources.length === 0) return 99;
    return Math.min(...sources.map((s) => (s.kind === 'card' ? s.hops : 1)));
}

export const SHOW_PERMANENT_OFFERS_STORAGE_KEY = 'humoco.marketplace.showPermanentOffers';

export interface PermanentOfferItem {
    id: string;
    ownerDid: string;
    ownerName: string;
    ownerPictureUrl?: string | null;
    ownerCity?: string | null;
    ownerCoordinates?: string | null;
    trust?: FrontendTrustTier;
    wotTrust?: VoucherTrustDto | null;
    authorHops: number;
    isOwn: boolean;
    skill: FrontendMarketSkill;
}

export interface PermanentOfferFilterParams {
    filterKind: 'all' | 'offer' | 'request' | 'event';
    filterCategory: 'all' | AdCategory;
    searchQuery: string;
    maxDistanceKm: number | null;
    myCoordinates?: string | null;
    hasCoords: boolean;
}

export function resolveMarketPersonName(
    profile: { firstName?: string | null; lastName?: string | null; organization?: string | null; community?: string | null },
    unknownLabel: string,
): string {
    const nameParts = [profile.firstName, profile.lastName].filter(Boolean);
    if (nameParts.length > 0) {
        return nameParts.join(' ');
    }
    return profile.organization || profile.community || unknownLabel;
}

export function readShowPermanentOffers(): boolean {
    try {
        if (typeof window === 'undefined' || !window.localStorage) {
            return true;
        }
        const stored = window.localStorage.getItem(SHOW_PERMANENT_OFFERS_STORAGE_KEY);
        if (stored === 'false') return false;
        return true;
    } catch {
        return true;
    }
}

export function writeShowPermanentOffers(value: boolean): void {
    try {
        if (typeof window === 'undefined' || !window.localStorage) {
            return;
        }
        window.localStorage.setItem(SHOW_PERMANENT_OFFERS_STORAGE_KEY, value ? 'true' : 'false');
    } catch {
        // Ignore storage quota/privacy mode failures; toggle still works for the current session.
    }
}

/**
 * Builds permanent offer items derived from business-card skills across known people
 * and (when published) the user's own profile.
 */
export function buildPermanentOfferItems(
    people: FrontendMarketPerson[] | undefined,
    myProfile: FrontendMyMarketProfile | undefined,
    unknownLabel: string,
): PermanentOfferItem[] {
    const items: PermanentOfferItem[] = [];
    const ownDid = myProfile?.profile?.id?.trim() || '';

    if (myProfile?.published && myProfile.skills.length > 0 && ownDid) {
        const ownName = resolveMarketPersonName(myProfile.profile, unknownLabel);
        const ownCity = myProfile.profile.address?.city?.trim() || null;
        const ownCoordinates = myProfile.profile.coordinates || null;
        const ownPictureUrl = myProfile.profile.pictureUrl || null;

        myProfile.skills.forEach((skill, idx) => {
            const title = skill.title.trim();
            if (!title) return;
            items.push({
                id: `${ownDid}:${idx}:${title}`,
                ownerDid: ownDid,
                ownerName: ownName,
                ownerPictureUrl: ownPictureUrl,
                ownerCity: ownCity,
                ownerCoordinates: ownCoordinates,
                authorHops: 0,
                isOwn: true,
                skill: {
                    title: skill.title,
                    text: skill.text ?? null,
                    pricing: skill.pricing ?? null,
                    isRemote: Boolean(skill.isRemote),
                    origin: 'card',
                },
            });
        });
    }

    if (people && people.length > 0) {
        for (const person of people) {
            if (ownDid && isExactSameUserId(person.did, ownDid)) {
                continue;
            }
            if (!person.skills || person.skills.length === 0) {
                continue;
            }
            const ownerName = resolveMarketPersonName(person.profile, unknownLabel);
            const ownerCity = person.profile.address?.city?.trim() || null;
            const ownerCoordinates = person.profile.coordinates || null;
            const authorHops = getAuthorMinHops(person.sources);

            person.skills.forEach((skill, idx) => {
                const title = skill.title.trim();
                if (!title) return;
                items.push({
                    id: `${person.did}:${idx}:${title}`,
                    ownerDid: person.did,
                    ownerName,
                    ownerPictureUrl: person.profile.pictureUrl || null,
                    ownerCity,
                    ownerCoordinates,
                    trust: person.trust,
                    wotTrust: person.wotTrust,
                    authorHops,
                    isOwn: false,
                    skill,
                });
            });
        }
    }

    return items;
}

export function filterPermanentOffers(
    items: PermanentOfferItem[],
    params: PermanentOfferFilterParams,
): PermanentOfferItem[] {
    if (params.filterKind === 'request' || params.filterKind === 'event') {
        return [];
    }
    if (params.filterCategory !== 'all') {
        return [];
    }

    const query = params.searchQuery.trim().toLowerCase();

    return items.filter((item) => {
        if (query) {
            const titleMatch = item.skill.title.toLowerCase().includes(query);
            const textMatch = item.skill.text ? item.skill.text.toLowerCase().includes(query) : false;
            const ownerMatch = item.ownerName.toLowerCase().includes(query);
            const cityMatch = item.ownerCity ? item.ownerCity.toLowerCase().includes(query) : false;
            if (!titleMatch && !textMatch && !ownerMatch && !cityMatch) {
                return false;
            }
        }

        if (params.maxDistanceKm !== null && params.maxDistanceKm > 0 && params.hasCoords) {
            if (item.isOwn || item.skill.isRemote) {
                return true;
            }
            if (!item.ownerCoordinates) {
                return false;
            }
            const dist = calculateDistanceKm(params.myCoordinates ?? null, item.ownerCoordinates);
            if (dist === null || dist > params.maxDistanceKm) {
                return false;
            }
        }

        return true;
    });
}
