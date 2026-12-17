import { invoke } from '@tauri-apps/api/core';

export interface LocalPeerSyncOptions {
    shareCards: boolean;
    shareWot: boolean;
}

export interface LocalPeerSyncSummary {
    peerDid: string;
    peerTrustLevel: number;
    sentOwnCard: boolean;
    sentCardsCount: number;
    sentWotEntries: number;
    cardsImported: number;
    wotListsImported: number;
    wotEntriesUpdated: number;
    warnings: string[];
}

export interface LocalPeerTransferItem {
    filename: string;
    kind: string;
    bytes: number[];
}

export interface ReceivedLocalPeerExchange {
    peerDid: string;
    peerLabel: string;
    sasCode: string;
    remoteAddr: string;
    receivedAtUnix: number;
    items: LocalPeerTransferItem[];
    syncSummary?: LocalPeerSyncSummary | null;
}

export interface LocalPeerHostSession {
    active: boolean;
    sessionId: string;
    connectUri: string;
    localIps: string[];
    port: number;
    expiresAtUnix: number;
    receivedExchanges: ReceivedLocalPeerExchange[];
}

export interface DiscoveredLocalPeer {
    sessionId: string;
    label: string;
    ip: string;
    port: number;
    epk: string;
}

export interface LocalPeerExchangeResult {
    peerDid: string;
    peerLabel: string;
    sasCode: string;
    remoteAddr: string;
    rttMs: number;
    sentCount: number;
    receivedItems: LocalPeerTransferItem[];
}

export interface LocalPeerSyncExchangeResult {
    exchange: LocalPeerExchangeResult;
    syncSummary: LocalPeerSyncSummary;
}

export const localPeerService = {
    async startSession(options?: {
        label?: string;
        syncOptions?: LocalPeerSyncOptions;
        password?: string;
    }): Promise<LocalPeerHostSession> {
        return await invoke<LocalPeerHostSession>('start_local_peer_session', {
            replyItems: null,
            label: options?.label ?? null,
            syncOptions: options?.syncOptions ?? null,
            password: options?.password ?? null,
        });
    },

    async stopSession(): Promise<void> {
        await invoke<void>('stop_local_peer_session');
    },

    async getSessionStatus(): Promise<LocalPeerHostSession | null> {
        return await invoke<LocalPeerHostSession | null>('get_local_peer_session_status');
    },

    async discoverPeers(timeoutMs?: number): Promise<DiscoveredLocalPeer[]> {
        return await invoke<DiscoveredLocalPeer[]>('discover_local_peers', {
            timeoutMs: timeoutMs ?? null,
        });
    },

    async syncWithPeer(
        connectUri: string,
        options?: { syncOptions?: LocalPeerSyncOptions; password?: string },
    ): Promise<LocalPeerSyncExchangeResult> {
        return await invoke<LocalPeerSyncExchangeResult>('sync_with_local_peer', {
            connectUri,
            syncOptions: options?.syncOptions ?? null,
            password: options?.password ?? null,
        });
    },
};
