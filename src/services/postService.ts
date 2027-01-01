// src/services/postService.ts

import { invoke } from "@tauri-apps/api/core";
import {
    FrontendMessageThread,
    FrontendPostDepositResult,
    FrontendPostInboxSummary,
    FrontendPostSyncResult,
    FrontendRotatePostOpenTokenResult,
    FrontendSyncDescriptor,
    ReceiveSuccessPayload,
    ThreadContext,
} from "../types";
import type { RejectDelayedBundleResult } from "./transferService";
import { afterWalletMutation, triggerAutoBackup, triggerDeferredBackup } from "../sync/syncBridge";
import { APP_EVENTS, emitAppEvent } from "../utils/appEvents";
import { detectIsWifiConnection } from "../utils/networkStatus";
import { dispatchPostSyncEvents, notifyAppNoticesUpdated } from "../utils/syncEvents";

export function notifyPostInboxUpdated(): void {
    emitAppEvent(APP_EVENTS.POST_INBOX_UPDATED);
}

export const postService = {
    depositTransferToPost: async (
        bundleId: string,
        password?: string,
        options?: {
            recipientOpenTokenB64?: string;
            recipientSyncs?: FrontendSyncDescriptor[];
        }
    ): Promise<FrontendPostDepositResult> => {
        const res = await invoke<FrontendPostDepositResult>("deposit_transfer_to_post", {
            bundleId,
            recipientOpenTokenB64: options?.recipientOpenTokenB64 ?? undefined,
            recipientSyncs: options?.recipientSyncs?.length ? options.recipientSyncs : undefined,
            password: password || undefined,
        });
        notifyPostInboxUpdated();
        return res;
    },

    confirmOutgoingPaymentOfflineReceived: async (
        bundleId: string,
        password?: string
    ): Promise<number> => {
        const confirmedAt = await invoke<number>("confirm_outgoing_payment_offline_received", {
            bundleId,
            password: password || undefined,
        });
        notifyPostInboxUpdated();
        notifyAppNoticesUpdated();
        return confirmedAt;
    },

    sendSigningRequestViaPost: async (
        recipientDid: string,
        containerBytes: number[] | Uint8Array,
        password?: string,
        voucherId?: string
    ): Promise<FrontendPostDepositResult> => {
        const bytes = Array.isArray(containerBytes) ? containerBytes : Array.from(containerBytes);
        const res = await invoke<FrontendPostDepositResult>("send_signing_request_via_post", {
            recipientDid,
            containerBytes: bytes,
            voucherId: voucherId || undefined,
            password: password || undefined,
        });
        notifyPostInboxUpdated();
        return res;
    },

    getSentSignRequests: async (
        voucherId: string
    ): Promise<Array<{ recipientDid: string; sentAt: number; channel: 'postbox' | 'file' }>> => {
        if (!voucherId) return [];
        const res = await invoke<Array<{ recipientDid: string; sentAt: number; channel: 'postbox' | 'file' }>>(
            "get_sent_sign_requests",
            { voucherId },
        );
        return Array.isArray(res) ? res : [];
    },

    getAllOpenSentSignRequests: async (): Promise<
        Array<{
            voucherId: string;
            localInstanceId: string;
            recipientDid: string;
            sentAt: number;
            channel: 'postbox' | 'file';
            nominalAmount: string;
            displayCurrency: string;
            displayStandardName: string;
            isTestVoucher: boolean;
        }>
    > => {
        const res = await invoke<
            Array<{
                voucherId: string;
                localInstanceId: string;
                recipientDid: string;
                sentAt: number;
                channel: 'postbox' | 'file';
                nominalAmount: string;
                displayCurrency: string;
                displayStandardName: string;
                isTestVoucher: boolean;
            }>
        >("get_all_open_sent_sign_requests");
        return Array.isArray(res) ? res : [];
    },

    recordSentSignRequest: async (
        voucherId: string,
        recipientDid: string,
        channel: 'postbox' | 'file',
        password?: string
    ): Promise<void> => {
        if (!voucherId || !recipientDid) return;
        await invoke<void>("record_sent_sign_request", {
            voucherId,
            recipientDid,
            channel,
            password: password || undefined,
        });
        notifyPostInboxUpdated();
    },

    deleteSentSignRequest: async (
        voucherId: string,
        recipientDid: string,
        password?: string
    ): Promise<void> => {
        if (!voucherId || !recipientDid) return;
        await invoke<void>("delete_sent_sign_request", {
            voucherId,
            recipientDid,
            password: password || undefined,
        });
        notifyPostInboxUpdated();
    },

    replyDetachedSignatureViaPost: async (
        requestMsgId: string | null | undefined,
        recipientDid: string,
        containerBytes: number[] | Uint8Array,
        password?: string
    ): Promise<FrontendPostDepositResult> => {
        const bytes = Array.isArray(containerBytes) ? containerBytes : Array.from(containerBytes);
        const res = await invoke<FrontendPostDepositResult>("reply_detached_signature_via_post", {
            requestMsgId: requestMsgId || undefined,
            recipientDid,
            containerBytes: bytes,
            password: password || undefined,
        });
        notifyPostInboxUpdated();
        notifyAppNoticesUpdated();
        return res;
    },

    acceptWotHandshake: async (
        msgId: string,
        trustLevel: number,
        sendReturnHandshake: boolean = true,
        password?: string
    ): Promise<FrontendPostDepositResult> => {
        const res = await invoke<FrontendPostDepositResult>("accept_wot_handshake", {
            msgId,
            trustLevel,
            sendReturnHandshake,
            password: password || undefined,
        });
        afterWalletMutation(password, {
            post: true,
            syncMembers: true,
            scheduleMarket: trustLevel >= 1,
            contactsUpdated: true,
            wotUpdated: true,
            deferredBackup: true,
        });
        notifyPostInboxUpdated();
        notifyAppNoticesUpdated();
        return res;
    },

    startMessageThreadViaPost: async (
        recipientDid: string,
        context: ThreadContext,
        text: string,
        recipientSyncs: FrontendSyncDescriptor[],
        password?: string
    ): Promise<FrontendMessageThread> => {
        const res = await invoke<FrontendMessageThread>("start_message_thread_via_post", {
            recipientDid,
            context,
            text,
            recipientSyncs,
            password: password || undefined,
        });
        notifyPostInboxUpdated();
        return res;
    },

    sendThreadReplyViaPost: async (
        threadId: string,
        text: string,
        password?: string
    ): Promise<FrontendMessageThread> => {
        const res = await invoke<FrontendMessageThread>("send_thread_reply_via_post", {
            threadId,
            text,
            password: password || undefined,
        });
        notifyPostInboxUpdated();
        notifyAppNoticesUpdated();
        return res;
    },

    markMessageThreadRead: async (
        threadId: string,
        password?: string
    ): Promise<void> => {
        await invoke<void>("mark_message_thread_read", {
            threadId,
            password: password || undefined,
        });
        notifyPostInboxUpdated();
        notifyAppNoticesUpdated();
    },

    dismissMessageThread: async (
        threadId: string,
        password?: string
    ): Promise<void> => {
        await invoke<void>("dismiss_message_thread", {
            threadId,
            password: password || undefined,
        });
        notifyPostInboxUpdated();
        notifyAppNoticesUpdated();
    },

    dismissPendingPostItem: async (
        itemKind: 'sign_request' | 'wot_handshake' | 'unsupported' | 'tolerance_payment' | 'payment_request',
        id: string,
        password?: string
    ): Promise<void> => {
        await invoke<void>("dismiss_pending_post_item", {
            itemKind,
            id,
            password: password || undefined,
        });
        notifyPostInboxUpdated();
        notifyAppNoticesUpdated();
    },

    sendPaymentRequestViaPost: async (args: {
        recipientDid: string;
        standardUuid?: string | null;
        standardName?: string | null;
        unit?: string | null;
        amount?: string | null;
        note?: string | null;
        isTest?: boolean | null;
        includeGeo: boolean;
        includeOwnWotList: boolean;
        recipientSyncs?: FrontendSyncDescriptor[];
        password?: string;
    }): Promise<FrontendPostDepositResult> => {
        const res = await invoke<FrontendPostDepositResult>("send_payment_request_via_post", {
            recipientDid: args.recipientDid,
            standardUuid: args.standardUuid ?? null,
            standardName: args.standardName ?? null,
            unit: args.unit ?? null,
            amount: args.amount ?? null,
            note: args.note ?? null,
            isTest: args.isTest ?? null,
            includeGeo: args.includeGeo,
            includeOwnWotList: args.includeOwnWotList,
            recipientSyncs: args.recipientSyncs ?? [],
            password: args.password || undefined,
        });
        notifyPostInboxUpdated();
        return res;
    },

    confirmPendingPostPayment: async (
        msgId: string,
        password?: string
    ): Promise<ReceiveSuccessPayload> => {
        const res = await invoke<ReceiveSuccessPayload>("confirm_pending_post_payment", {
            msgId,
            password: password || undefined,
        });
        if (res?.newlyCommitted !== false) {
            afterWalletMutation(password);
        }
        notifyPostInboxUpdated();
        return res;
    },

    getPostInboxSummary: async (
        password?: string
    ): Promise<FrontendPostInboxSummary> => {
        return await invoke<FrontendPostInboxSummary>("get_post_inbox_summary", password ? { password } : {});
    },

    acceptPendingNonContactPayment: async (
        msgId: string,
        senderDid: string,
        saveAsContact: boolean,
        password?: string
    ): Promise<ReceiveSuccessPayload> => {
        const res = await invoke<ReceiveSuccessPayload>("accept_pending_non_contact_payment", {
            msgId,
            senderDid,
            saveAsContact,
            password: password || undefined,
        });
        if (res?.newlyCommitted !== false) {
            afterWalletMutation(password, {
                contactsUpdated: saveAsContact,
            });
        }
        notifyPostInboxUpdated();
        notifyAppNoticesUpdated();
        return res;
    },

    dismissPendingNonContactPayment: async (
        msgId: string,
        senderDid: string,
        muteSender: boolean,
        password?: string
    ): Promise<void> => {
        await invoke<void>("dismiss_pending_non_contact_payment", {
            msgId,
            senderDid,
            muteSender,
            password: password || undefined,
        });
        notifyPostInboxUpdated();
        notifyAppNoticesUpdated();
    },

    returnPendingNonContactPayment: async (
        msgId: string,
        senderDid: string,
        password?: string
    ): Promise<RejectDelayedBundleResult> => {
        const res = await invoke<RejectDelayedBundleResult>("return_pending_non_contact_payment", {
            msgId,
            senderDid,
            password: password || undefined,
        });
        if (res?.returnBundle) {
            afterWalletMutation(password);
        }
        notifyPostInboxUpdated();
        notifyAppNoticesUpdated();
        return res;
    },

    unmutePostSender: async (
        senderDid: string,
        password?: string
    ): Promise<string[]> => {
        const res = await invoke<string[]>("unmute_post_sender", {
            senderDid,
            password: password || undefined,
        });
        notifyPostInboxUpdated();
        return res;
    },

    rotatePostOpenToken: async (
        password?: string
    ): Promise<FrontendRotatePostOpenTokenResult> => {
        const res = await invoke<FrontendRotatePostOpenTokenResult>("rotate_post_open_token", {
            password: password || undefined,
        });
        notifyPostInboxUpdated();
        triggerDeferredBackup();
        return res;
    },

    syncPostChannels: async (
        isWifi?: boolean,
        password?: string,
        options?: { respectCooldown?: boolean }
    ): Promise<FrontendPostSyncResult> => {
        const res = await invoke<FrontendPostSyncResult>("sync_post_channels", {
            isWifi: typeof isWifi === 'boolean' ? isWifi : detectIsWifiConnection(),
            respectCooldown: options?.respectCooldown,
            password: password || undefined,
        });
        if (!res) {
            return res;
        }
        const { hasBackupChanges, hasCriticalBackupChanges } = dispatchPostSyncEvents(res);
        if (hasCriticalBackupChanges) {
            triggerAutoBackup();
        } else if (hasBackupChanges) {
            triggerDeferredBackup();
        }
        return res;
    },
};
