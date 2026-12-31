import { invoke } from "@tauri-apps/api/core";
import { afterWalletMutation } from "../sync/syncBridge";
import { Contact } from "../types";

export const contactService = {
    getContacts: async () => {
        return await invoke<Contact[]>("get_contacts");
    },

    saveContact: async (
        contact: Contact,
        password?: string,
        options?: { preserveManualCard?: boolean },
    ) => {
        const result = await invoke<void>("save_contact", {
            contact,
            password,
            preserveManualCard: options?.preserveManualCard ?? false,
        });
        afterWalletMutation(password, {
            post: true,
            syncMembers: true,
            scheduleMarket: (contact.trustLevel ?? 0) >= 1,
            contactsUpdated: true,
            deferredBackup: true,
        });
        return result;
    },

    deleteContact: async (
        did: string,
        password?: string,
        options?: { preserveManualCard?: boolean },
    ) => {
        const result = await invoke<void>("delete_contact", {
            did,
            password,
            preserveManualCard: options?.preserveManualCard ?? false,
        });
        afterWalletMutation(password, {
            syncMembers: true,
            contactsUpdated: true,
            deferredBackup: true,
        });
        return result;
    },

    linkContactsToGroup: async (params: {
        sourceDid: string;
        targetDid: string;
        groupName?: string;
        sourceLabel?: string;
        targetLabel?: string;
        copyTrustFromTarget?: boolean;
        password?: string;
    }) => {
        const groupId = await invoke<string>("link_contacts_to_group", {
            sourceDid: params.sourceDid,
            targetDid: params.targetDid,
            groupName: params.groupName,
            sourceLabel: params.sourceLabel,
            targetLabel: params.targetLabel,
            copyTrustFromTarget: params.copyTrustFromTarget ?? false,
            password: params.password,
        });
        afterWalletMutation(params.password, {
            post: Boolean(params.copyTrustFromTarget),
            syncMembers: Boolean(params.copyTrustFromTarget),
            scheduleMarket: Boolean(params.copyTrustFromTarget),
            contactsUpdated: true,
            deferredBackup: true,
        });
        return groupId;
    },

    unlinkContactFromGroup: async (did: string, password?: string) => {
        await invoke<void>("unlink_contact_from_group", { did, password });
        afterWalletMutation(password, {
            contactsUpdated: true,
            deferredBackup: true,
        });
    },

    renameContactGroup: async (groupId: string, groupName: string, password?: string) => {
        await invoke<void>("rename_contact_group", { groupId, groupName, password });
        afterWalletMutation(password, {
            contactsUpdated: true,
            deferredBackup: true,
        });
    },
};
