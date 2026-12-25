import type { TFunction } from 'i18next';
import {
    BackupInspectionDto,
    LocalProfileCollisionDto,
} from '../../../types';
import {
    normalizeSyncUrlInput,
    parseContactCard,
    parseSyncUri,
} from '../../../utils/humocoUri';
import { SeedPhraseValue } from '../SeedPhraseInput';

const HUMOCO_CONTACT_OR_SYNC_URI_RE =
    /(?<![A-Za-z0-9/._-])humoco:\/\/(?:contact|sync)\?[^\s<>"'`„“”‚‘’«»‹›#]+/gi;
const EMBEDDED_HTTP_URL_RE = /https?:\/\/[^\s<>"'`„“”‚‘’«»‹›]+/gi;
const TRAILING_PUNCT_RE = /[.,;:!?)\]"'>`„“”‚‘’«»‹›]+$/;

export interface ParsedSyncInputsResult {
    inputs: string[];
    linkWithoutSync: boolean;
}

export type TopMethod = 'choose' | 'social' | 'words_or_sheet' | 'file_or_folder' | 'completed';
export type WordsSubPhase =
    | 'input'
    | 'direct_setup'
    | 'sync_found'
    | 'sync_not_found'
    | 'sync_unreachable';

export interface RestoreFeedback {
    type: 'error' | 'success';
    message: string;
}

export const EMPTY_SEED_STATE: SeedPhraseValue = {
    mnemonic: '',
    wordCount: 12,
    language: 'english',
    passphrase: '',
    isValid: false,
    detectedKit: null,
};

export function resolveDefaultCollisionChoice(
    coll: LocalProfileCollisionDto,
    insp: BackupInspectionDto
): 'reset_pw' | 'replace' {
    if (coll.isLockedOrConflicted) {
        return 'replace';
    }
    if (coll.localEpoch == null || coll.localTxNonce == null) {
        return 'reset_pw';
    }
    const localNewerOrEqual =
        coll.localEpoch > insp.epoch ||
        (coll.localEpoch === insp.epoch && coll.localTxNonce >= insp.txNonce);
    return localNewerOrEqual ? 'reset_pw' : 'replace';
}

function pushUniqueNormalizedUrl(out: string[], seen: Set<string>, raw: string) {
    const normalized = normalizeSyncUrlInput(raw);
    if (!normalized) return;
    const key = normalized.toLowerCase();
    if (seen.has(key)) return;
    seen.add(key);
    out.push(normalized);
}

/**
 * Parses restore postbox input text into deduplicated backend probe entries.
 * Supports emergency kit descriptors, raw JSON descriptors, plain host/URL lists,
 * and pasted `humoco://contact?...` / `humoco://sync?url=...` links (even inside chat text).
 */
export function parseEffectiveSyncInputsDetailed(
    syncInput: string,
    syncEdited: boolean,
    detectedKit: SeedPhraseValue['detectedKit']
): ParsedSyncInputsResult {
    const trimmedSync = syncInput.trim();
    if (!trimmedSync) return { inputs: [], linkWithoutSync: false };
    if (
        !syncEdited &&
        detectedKit &&
        detectedKit.syncDescriptorsJson.length > 0 &&
        trimmedSync === detectedKit.syncUrls.join(', ')
    ) {
        return { inputs: detectedKit.syncDescriptorsJson, linkWithoutSync: false };
    }
    if (trimmedSync.startsWith('{')) {
        return { inputs: [trimmedSync], linkWithoutSync: false };
    }

    if (/humoco:\/\/(?:contact|sync)\?/i.test(trimmedSync)) {
        const inputs: string[] = [];
        const seen = new Set<string>();
        const uriMatches = trimmedSync.match(HUMOCO_CONTACT_OR_SYNC_URI_RE) ?? [];
        const hasSingleUri = uriMatches.length <= 1;

        if (hasSingleUri) {
            const parsedContact = parseContactCard(trimmedSync);
            for (const url of parsedContact?.syncUrls ?? []) {
                pushUniqueNormalizedUrl(inputs, seen, url);
            }
            const parsedSync = parseSyncUri(trimmedSync);
            if (parsedSync?.url) {
                pushUniqueNormalizedUrl(inputs, seen, parsedSync.url);
            }
        } else {
            for (const rawUri of uriMatches) {
                const cleaned = rawUri.replace(TRAILING_PUNCT_RE, '');
                if (/^humoco:\/\/contact\?/i.test(cleaned)) {
                    const parsedContact = parseContactCard(cleaned);
                    for (const url of parsedContact?.syncUrls ?? []) {
                        pushUniqueNormalizedUrl(inputs, seen, url);
                    }
                } else {
                    const parsedSync = parseSyncUri(cleaned);
                    if (parsedSync?.url) {
                        pushUniqueNormalizedUrl(inputs, seen, parsedSync.url);
                    }
                }
            }
        }

        const withoutHumocoUris = trimmedSync.replace(HUMOCO_CONTACT_OR_SYNC_URI_RE, ' ');
        for (const rawHttp of withoutHumocoUris.match(EMBEDDED_HTTP_URL_RE) ?? []) {
            pushUniqueNormalizedUrl(inputs, seen, rawHttp.replace(TRAILING_PUNCT_RE, ''));
        }

        return {
            inputs,
            linkWithoutSync: inputs.length === 0,
        };
    }

    const inputs = trimmedSync
        .split(/[\s,;\n]+/)
        .map((s) => s.trim())
        .filter(Boolean);
    return { inputs, linkWithoutSync: false };
}

export function parseEffectiveSyncInputs(
    syncInput: string,
    syncEdited: boolean,
    detectedKit: SeedPhraseValue['detectedKit']
): string[] {
    return parseEffectiveSyncInputsDetailed(syncInput, syncEdited, detectedKit).inputs;
}

export function validateDevicePasswordPair(
    newPassword: string,
    confirmNewPassword: string,
    t: TFunction
): string | null {
    if (newPassword.length < 8) {
        return t('profile.passwordMinLength');
    }
    if (newPassword !== confirmNewPassword) {
        return t('profile.passwordMismatch');
    }
    return null;
}

export function buildBackupCredentialArgs(
    credentialMode: 'password' | 'mnemonic',
    backupPassword: string,
    seed: SeedPhraseValue,
) {
    return {
        credentialMode,
        backupPassword: credentialMode === 'password' ? backupPassword : null,
        mnemonic: credentialMode === 'mnemonic' ? seed.mnemonic : null,
        passphrase: credentialMode === 'mnemonic' && seed.passphrase ? seed.passphrase : null,
        language: credentialMode === 'mnemonic' ? seed.language : null,
    };
}
