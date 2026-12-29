// src/services/marketService.ts

import { invoke } from "@tauri-apps/api/core";
import {
    FrontendMarketSnapshot,
    FrontendMyMarketProfile,
    FrontendSaveMyMarketProfileRequest,
    FrontendAdInput,
    FrontendForwardCardExport,
    FrontendImportCardResult,
    FrontendKnownCardSummary,
    FrontendResolvedCardRecipient,
    FrontendMemberPolicyDto,
    FrontendSyncSetupDraft,
    FrontendSyncAdminStatus,
    FrontendSyncRelocationResult,
    FrontendSyncAdminUpdateRequest,
    FrontendSyncConnectionTestResult,
    FrontendDiscoveredSync,
    FrontendSyncDescriptor,
    FrontendMarketSyncResult,
    FrontendTrustChangeImpact,
    FrontendPublicSyncInfo,
    FrontendSyncOverviewStatus,
    FrontendAppNoticesResponse,
} from "../types";
import { APP_EVENTS, emitAppEvent } from "../utils/appEvents";
import { detectIsWifiConnection } from "../utils/networkStatus";
import { dispatchMarketSyncEvents, notifyAppNoticesUpdated, notifyMyProfileUpdated } from "../utils/syncEvents";

export const marketService = {
    getMyMarketProfile: async (password?: string): Promise<FrontendMyMarketProfile> => {
        return await invoke<FrontendMyMarketProfile>("get_my_market_profile", password ? { password } : {});
    },

    saveMyMarketProfile: async (
        request: FrontendSaveMyMarketProfileRequest,
        password?: string
    ): Promise<FrontendMyMarketProfile> => {
        const res = await invoke<FrontendMyMarketProfile>("save_my_market_profile", {
            request,
            password: password || undefined,
        });
        notifyMyProfileUpdated(res);
        emitAppEvent(APP_EVENTS.MARKET_CARD_UPDATED);
        return res;
    },

    setCardPublished: async (
        published: boolean,
        password?: string
    ): Promise<FrontendMyMarketProfile> => {
        const res = await invoke<FrontendMyMarketProfile>("set_card_published", {
            published,
            password: password || undefined,
        });
        notifyMyProfileUpdated(res);
        emitAppEvent(APP_EVENTS.MARKET_CARD_UPDATED);
        return res;
    },

    setCardMaxHops: async (maxHops: number, password?: string): Promise<number> => {
        const res = await invoke<number>("set_card_max_hops", {
            maxHops,
            password: password || undefined,
        });
        emitAppEvent(APP_EVENTS.MARKET_CARD_UPDATED);
        return res;
    },

    upsertAd: async (ad: FrontendAdInput, password?: string): Promise<FrontendMyMarketProfile> => {
        const res = await invoke<FrontendMyMarketProfile>("upsert_ad", {
            ad,
            password: password || undefined,
        });
        emitAppEvent(APP_EVENTS.MARKET_CARD_UPDATED);
        return res;
    },

    setAdPublished: async (
        id: string,
        published: boolean,
        password?: string,
        alsoPublishCard?: boolean
    ): Promise<FrontendMyMarketProfile> => {
        const res = await invoke<FrontendMyMarketProfile>("set_ad_published", {
            id,
            published,
            password: password || undefined,
            ...(alsoPublishCard !== undefined ? { alsoPublishCard } : {}),
        });
        notifyMyProfileUpdated(res);
        emitAppEvent(APP_EVENTS.MARKET_CARD_UPDATED);
        return res;
    },

    renewAd: async (id: string, durationDays: number, password?: string): Promise<FrontendMyMarketProfile> => {
        const res = await invoke<FrontendMyMarketProfile>("renew_ad", {
            id,
            durationDays,
            password: password || undefined,
        });
        emitAppEvent(APP_EVENTS.MARKET_CARD_UPDATED);
        return res;
    },

    deleteAd: async (id: string, password?: string): Promise<FrontendMyMarketProfile> => {
        const res = await invoke<FrontendMyMarketProfile>("delete_ad", {
            id,
            password: password || undefined,
        });
        emitAppEvent(APP_EVENTS.MARKET_CARD_UPDATED);
        return res;
    },

    getMarketView: async (password?: string): Promise<FrontendMarketSnapshot> => {
        return await invoke<FrontendMarketSnapshot>("get_market_view", password ? { password } : {});
    },

    getKnownCardNames: async (password?: string): Promise<FrontendKnownCardSummary[]> => {
        return await invoke<FrontendKnownCardSummary[]>("get_known_card_names", password ? { password } : {});
    },

    exportForwardCard: async (did: string, password?: string): Promise<FrontendForwardCardExport> => {
        return await invoke<FrontendForwardCardExport>("export_forward_card", { did, password: password || undefined });
    },

    resolveCardRecipient: async (payload: string): Promise<FrontendResolvedCardRecipient> => {
        return await invoke<FrontendResolvedCardRecipient>("resolve_card_recipient", { payload });
    },

    importContactCard: async (payload: string, password?: string): Promise<FrontendImportCardResult> => {
        const res = await invoke<FrontendImportCardResult>("import_contact_card", { payload, password: password || undefined });
        if (res?.status === 'accepted') {
            emitAppEvent(APP_EVENTS.MARKET_CARD_UPDATED);
            emitAppEvent(APP_EVENTS.CONTACTS_UPDATED);
        }
        return res;
    },

    getAdImage: async (ownerDid: string, imageToken: string, password?: string): Promise<string | null> => {
        return await invoke<string | null>("get_ad_image", { ownerDid, imageToken, password: password || undefined });
    },

    // --- Sync Service Management ---

    prepareSyncSetup: async (
        args?: {
            policy?: FrontendMemberPolicyDto;
            maxMembers?: number;
            maxTotalStorageMb?: number;
            maxUserStorageMb?: number;
            syncIndex?: number;
            publicBaseUrl?: string;
        },
        password?: string
    ): Promise<FrontendSyncSetupDraft> => {
        return await invoke<FrontendSyncSetupDraft>("prepare_sync_setup", {
            policy: args?.policy,
            maxMembers: args?.maxMembers,
            maxTotalStorageMb: args?.maxTotalStorageMb,
            maxUserStorageMb: args?.maxUserStorageMb,
            syncIndex: args?.syncIndex,
            publicBaseUrl: args?.publicBaseUrl || undefined,
            password: password || undefined,
        });
    },

    finalizeSyncSetup: async (
        baseUrl: string,
        password?: string,
        takeoverAdmin?: boolean
    ): Promise<FrontendSyncAdminStatus> => {
        return await invoke<FrontendSyncAdminStatus>("finalize_sync_setup", {
            baseUrl,
            takeoverAdmin,
            password: password || undefined,
        });
    },

    testSyncConnection: async (baseUrl: string, password?: string): Promise<FrontendSyncConnectionTestResult> => {
        return await invoke<FrontendSyncConnectionTestResult>("test_sync_connection", {
            baseUrl,
            password: password || undefined,
        });
    },

    getSyncAdminStatus: async (password?: string): Promise<FrontendSyncAdminStatus | null> => {
        return await invoke<FrontendSyncAdminStatus | null>("get_sync_admin_status", password ? { password } : {});
    },

    updateSyncAdminConfig: async (
        update: FrontendSyncAdminUpdateRequest,
        pushNow: boolean = false,
        password?: string
    ): Promise<FrontendSyncAdminStatus> => {
        return await invoke<FrontendSyncAdminStatus>("update_sync_admin_config", {
            update,
            pushNow,
            password: password || undefined,
        });
    },

    probePublicSync: async (url: string, password?: string): Promise<FrontendPublicSyncInfo> => {
        return await invoke<FrontendPublicSyncInfo>("probe_public_sync", {
            url,
            password: password || undefined,
        });
    },

    probeSyncOrList: async (url: string, password?: string): Promise<import('../types/market').FrontendProbeSyncOrListResult> => {
        return await invoke("probe_sync_or_list", {
            url,
            password: password || undefined,
        });
    },

    probeSyncConnectCandidate: async (
        listUrl?: string | null,
        excludeUrls?: string[],
        password?: string
    ): Promise<import('../types/market').FrontendSyncConnectCandidate> => {
        return await invoke("probe_sync_connect_candidate", {
            listUrl: listUrl || undefined,
            excludeUrls: excludeUrls && excludeUrls.length > 0 ? excludeUrls : undefined,
            password: password || undefined,
        });
    },

    startBackgroundPowConnect: async (
        urls: string[],
        isStarterSync: boolean,
        password?: string
    ): Promise<import('../types/market').FrontendSyncConnectStatus> => {
        return await invoke("start_background_pow_connect", {
            urls,
            isStarterSync,
            password: password || undefined,
        });
    },

    getSyncConnectStatus: async (): Promise<import('../types/market').FrontendSyncConnectStatus> => {
        return await invoke("get_sync_connect_status");
    },

    recheckPendingPublicSyncs: async (): Promise<FrontendPublicSyncInfo[]> => {
        return await invoke<FrontendPublicSyncInfo[]>("recheck_pending_public_syncs");
    },

    cancelSyncConnect: async (): Promise<void> => {
        return await invoke<void>("cancel_sync_connect");
    },

    savePublicSync: async (
        params: {
            writeUrl: string;
            readUrl: string;
            dropPub: string;
            registerUrl?: string | null;
            enabled: boolean;
            isStarterSync?: boolean;
            registrationMode?: string | null;
        },
        password?: string
    ): Promise<FrontendPublicSyncInfo> => {
        return await invoke<FrontendPublicSyncInfo>("save_public_sync", {
            writeUrl: params.writeUrl,
            readUrl: params.readUrl,
            dropPub: params.dropPub,
            registerUrl: params.registerUrl || undefined,
            enabled: params.enabled,
            isStarterSync: params.isStarterSync,
            registrationMode: params.registrationMode || undefined,
            password: password || undefined,
        });
    },

    removePublicSync: async (
        writeUrl: string,
        deleteRemoteSlots: boolean = false,
        password?: string
    ): Promise<void> => {
        return await invoke<void>("remove_public_sync", {
            writeUrl,
            deleteRemoteSlots,
            password: password || undefined,
        });
    },

    deletePublicSyncAccount: async (writeUrl: string, password?: string): Promise<void> => {
        return await invoke<void>("delete_public_sync_account", {
            writeUrl,
            password: password || undefined,
        });
    },

    getSyncOverviewStatus: async (password?: string): Promise<FrontendSyncOverviewStatus> => {
        return await invoke<FrontendSyncOverviewStatus>("get_sync_overview_status", password ? { password } : {});
    },

    deleteSyncAdmin: async (password?: string): Promise<void> => {
        return await invoke<void>("delete_sync_admin", password ? { password } : {});
    },

    revokeOwnSyncServer: async (
        effectiveAt: number | null,
        reason?: string,
        replacementWriteUrl?: string,
        password?: string
    ): Promise<FrontendSyncAdminStatus | null> => {
        return await invoke<FrontendSyncAdminStatus | null>("revoke_own_sync_server", {
            effectiveAt,
            reason: reason || undefined,
            replacementWriteUrl: replacementWriteUrl || undefined,
            password: password || undefined,
        });
    },

    completeOwnSyncRelocation: async (
        newWriteUrl: string,
        password?: string
    ): Promise<FrontendSyncRelocationResult> => {
        return await invoke<FrontendSyncRelocationResult>("complete_own_sync_relocation", {
            newWriteUrl,
            password: password || undefined,
        });
    },

    discoverAvailableSyncs: async (password?: string): Promise<FrontendDiscoveredSync[]> => {
        return await invoke<FrontendDiscoveredSync[]>("discover_available_syncs", password ? { password } : {});
    },

    probeContactSyncs: async (force: boolean = false, password?: string): Promise<FrontendSyncDescriptor[]> => {
        return await invoke<FrontendSyncDescriptor[]>("probe_contact_syncs", {
            force,
            password: password || undefined,
        });
    },

    setSelectedUploadSyncs: async (
        syncs: FrontendSyncDescriptor[],
        password?: string,
        options?: { priorityUrls?: string[]; disabledUrls?: string[] }
    ): Promise<FrontendSyncDescriptor[]> => {
        return await invoke<FrontendSyncDescriptor[]>("set_selected_upload_syncs", {
            syncs,
            priorityUrls: options?.priorityUrls,
            disabledUrls: options?.disabledUrls,
            password: password || undefined,
        });
    },

    syncMarketChannels: async (
        args?: { isWifi?: boolean; forceUpload?: boolean; background?: boolean },
        password?: string
    ): Promise<FrontendMarketSyncResult> => {
        const payload: Record<string, unknown> = {
            isWifi: args?.isWifi !== undefined ? args.isWifi : detectIsWifiConnection(),
        };
        if (args?.forceUpload !== undefined) payload.forceUpload = args.forceUpload;
        if (args?.background) payload.respectCooldown = true;
        if (password) payload.password = password;
        const res = await invoke<FrontendMarketSyncResult>("sync_market_channels", payload);
        dispatchMarketSyncEvents(res);
        return res;
    },

    getAppNotices: async (password?: string): Promise<FrontendAppNoticesResponse> => {
        return await invoke<FrontendAppNoticesResponse>("get_app_notices", password ? { password } : {});
    },

    markAppNoticesRead: async (
        noticeId?: string | null,
        password?: string
    ): Promise<FrontendAppNoticesResponse> => {
        const res = await invoke<FrontendAppNoticesResponse>("mark_app_notices_read", {
            noticeId: noticeId || undefined,
            password: password || undefined,
        });
        notifyAppNoticesUpdated(res);
        return res;
    },

    clearAppNotices: async (password?: string): Promise<FrontendAppNoticesResponse> => {
        const res = await invoke<FrontendAppNoticesResponse>("clear_app_notices", password ? { password } : {});
        notifyAppNoticesUpdated(res);
        return res;
    },

    markMarketAdsSeen: async (adIds: string[], password?: string): Promise<void> => {
        if (adIds.length === 0) return;
        await invoke<void>("mark_market_ads_seen", {
            adIds,
            ...(password ? { password } : {}),
        });
    },

    previewContactTrustChange: async (
        did: string,
        newLevel: number,
        password?: string
    ): Promise<FrontendTrustChangeImpact> => {
        return await invoke<FrontendTrustChangeImpact>("preview_contact_trust_change", {
            did,
            newLevel,
            password: password || undefined,
        });
    },

    exportSyncUpdateZip: async (): Promise<number[]> => {
        return await invoke<number[]>("export_sync_update_zip");
    },
};
