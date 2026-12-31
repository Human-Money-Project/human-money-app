// src/types/wot.ts

import { PublicProfile } from './profile';

export interface VoucherTrustDto {
    score: number;
    trustPercent: number;
    isOwnVoucher: boolean;
    blockedByOffender: boolean;
    shortestHops?: number | null;
    primaryBridgeDid?: string | null;
    primaryBridgeName?: string | null;
    additionalPathsCount: number;
    viaGuarantor: boolean;
    primaryBridgeIsProvider?: boolean;
    bestPathNames: string[];
    isDirectVerifiedHuman?: boolean;
    targetNodeKey?: string | null;
}

export interface WotSummaryDto {
    ratedContactsCount: number;
    verifiedHumansCount: number;
    closeConfidantsCount: number;
    friendsCount?: number;
    acquaintancesCount?: number;
    extendedReachableCount?: number;
    friendsOfFriendsCount?: number;
    furtherReachableCount?: number;
    reachableNetworkCount?: number;
    importedPeerListsCount: number;
    ownListVersion?: number | null;
    ownListMaxHops?: number;
    providerFiltersCount?: number;
}

export interface WotImportResultDto {
    senderDid: string;
    senderProfile?: PublicProfile | null;
    imported: number;
    updated: number;
    merged: number;
    skippedUnchanged: number;
    rejectedSpam: number;
    isKnownContact: boolean;
    existingTrustLevel?: number | null;
    isProviderFilter?: boolean;
    providerName?: string | null;
    providerMemberCount?: number | null;
    providerDescription?: string | null;
    providerInfoUrl?: string | null;
}

export interface WotProviderDto {
    issuerDid: string;
    name: string;
    version: number;
    issuedAt: number;
    sourceUrl?: string | null;
    description?: string | null;
    infoUrl?: string | null;
    memberCount: number;
    trustLevel: number;
    importedAt: number;
    isStale: boolean;
}

export type WotNameSource = 'contact' | 'card';

export interface WotNetworkNodeDto {
    nodeKey: string;
    shortId: string;
    displayName?: string | null;
    isKnownContact: boolean;
    nameSource?: WotNameSource | null;
    distance: number;
    trustLevel: number;
}

export interface WotNetworkEdgeDto {
    fromIdx: number;
    toIdx: number;
    level: number;
    isTree: boolean;
}

export interface WotNetworkGraphDto {
    nodes: WotNetworkNodeDto[];
    edges: WotNetworkEdgeDto[];
    totalReachable: number;
    totalInDepth: number;
    truncated: boolean;
    appliedMaxDepth: number;
}

export interface WotPathStepDto {
    nodeKey: string;
    shortId: string;
    displayName?: string | null;
    isKnownContact: boolean;
    nameSource?: WotNameSource | null;
    distance: number;
    edgeLevel: number;
}

export interface WotMutualContactDto {
    nodeKey: string;
    shortId: string;
    displayName: string;
    nameSource?: WotNameSource | null;
    ownLevel: number;
    targetLevel: number;
    onShortestPath: boolean;
}

export interface WotNodeDetailsDto {
    nodeKey: string;
    shortId: string;
    displayName?: string | null;
    isKnownContact: boolean;
    nameSource?: WotNameSource | null;
    distance: number;
    trustLevel: number;
    path: WotPathStepDto[];
    mutualContacts: WotMutualContactDto[];
}

export interface WotPathMatchDto {
    nodeKey: string;
    shortId: string;
    displayName?: string | null;
    isKnownContact: boolean;
    nameSource?: WotNameSource | null;
    distance: number;
    trustLevel: number;
}
