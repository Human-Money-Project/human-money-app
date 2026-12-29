import { describe, it, expect, vi, beforeEach } from 'vitest';
import type { TFunction } from 'i18next';
import { runManualSyncChannelsWithFeedback } from '../manualSyncToast';
import type { FrontendMarketSyncResult, FrontendPostSyncResult } from '../../../types';

const mockSyncMarketChannels = vi.fn<() => Promise<FrontendMarketSyncResult>>();
const mockSyncPostChannels = vi.fn<() => Promise<FrontendPostSyncResult>>();
const mockShowTransientSyncToast = vi.fn();

vi.mock('../../../services/marketService', () => ({
    marketService: {
        syncMarketChannels: () => mockSyncMarketChannels(),
    },
}));

vi.mock('../../../services/postService', () => ({
    postService: {
        syncPostChannels: () => mockSyncPostChannels(),
    },
}));

vi.mock('../../../utils/syncEvents', async (importOriginal) => {
    const actual = await importOriginal<typeof import('../../../utils/syncEvents')>();
    return {
        ...actual,
        showTransientSyncToast: (payload: unknown) => mockShowTransientSyncToast(payload),
    };
});

const t = ((key: string, fallback?: string) => fallback ?? key) as unknown as TFunction;

function makeMarketResult(
    overrides: Partial<FrontendMarketSyncResult> = {},
): FrontendMarketSyncResult {
    return {
        status: 'completed',
        polledSyncs: 1,
        uploadedTo: 0,
        decryptedSlots: 0,
        importedCards: 0,
        newAds: 0,
        importedWotLists: 0,
        errors: [],
        ...overrides,
    };
}

function makePostResult(
    overrides: Partial<FrontendPostSyncResult> = {},
): FrontendPostSyncResult {
    return {
        uploadedTo: 0,
        polledSyncs: 1,
        importedPayments: 0,
        importedReceipts: 0,
        importedSignatures: 0,
        newSignRequests: 0,
        newWotHandshakes: 0,
        newMessageThreads: 0,
        newThreadMessages: 0,
        prunedBoxes: 0,
        errors: [],
        ...overrides,
    };
}

describe('runManualSyncChannelsWithFeedback', () => {
    beforeEach(() => {
        vi.clearAllMocks();
        mockSyncMarketChannels.mockResolvedValue(makeMarketResult());
        mockSyncPostChannels.mockResolvedValue(makePostResult());
    });

    it('shows up-to-date toast when no updates, skips, or errors occurred', async () => {
        await runManualSyncChannelsWithFeedback(t);
        expect(mockShowTransientSyncToast).toHaveBeenCalledTimes(1);
        expect(mockShowTransientSyncToast).toHaveBeenCalledWith({
            message: 'Alles aktuell – keine neuen Einträge.',
            variant: 'info',
        });
    });

    it.each([
        ['newNonContactPayments', { newNonContactPayments: 1 }],
        ['newTolerancePayments', { newTolerancePayments: 1 }],
        ['newPaymentRequests', { newPaymentRequests: 1 }],
        ['newUnsupportedMessages', { newUnsupportedMessages: 1 }],
    ])('does not show up-to-date toast when %s > 0', async (_label, overrides) => {
        mockSyncPostChannels.mockResolvedValue(makePostResult(overrides));
        await runManualSyncChannelsWithFeedback(t);
        expect(mockShowTransientSyncToast).not.toHaveBeenCalled();
    });

    it('does not show up-to-date toast when market importedWotLists > 0', async () => {
        mockSyncMarketChannels.mockResolvedValue(makeMarketResult({ importedWotLists: 1 }));
        await runManualSyncChannelsWithFeedback(t);
        expect(mockShowTransientSyncToast).not.toHaveBeenCalled();
    });

    it('shows wifi-only skip toast when post sync returns skippedWifiOnly', async () => {
        mockSyncPostChannels.mockResolvedValue(makePostResult({ skippedWifiOnly: true }));
        await runManualSyncChannelsWithFeedback(t);
        expect(mockShowTransientSyncToast).toHaveBeenCalledTimes(1);
        expect(mockShowTransientSyncToast).toHaveBeenCalledWith({
            message: 'Synchronisation übersprungen (nur im WLAN aktiv)',
            variant: 'info',
        });
    });

    it('shows error toast on partial sync errors and quota toast on HTTP 507', async () => {
        mockSyncPostChannels.mockResolvedValue(
            makePostResult({ errors: ['GET ?post_inbox failed: timeout'] }),
        );
        await runManualSyncChannelsWithFeedback(t);
        expect(mockShowTransientSyncToast).toHaveBeenCalledWith({
            message: 'Abruf fehlgeschlagen – offline oder Online-Postfach nicht erreichbar.',
            variant: 'error',
        });

        vi.clearAllMocks();
        mockSyncPostChannels.mockResolvedValue(
            makePostResult({ errors: ['HTTP 507 Insufficient Storage'] }),
        );
        await runManualSyncChannelsWithFeedback(t);
        expect(mockShowTransientSyncToast).toHaveBeenCalledWith({
            message: 'Sync-Speicher voll – bitte weiteren Gemeinschaftsserver einrichten.',
            variant: 'error',
        });
    });

    it('shows up-to-date toast when market importedCards > 0 without visible newAds', async () => {
        mockSyncMarketChannels.mockResolvedValue(
            makeMarketResult({ importedCards: 1, appliedTombstones: 1, newAds: 0 }),
        );
        await runManualSyncChannelsWithFeedback(t);
        expect(mockShowTransientSyncToast).toHaveBeenCalledTimes(1);
        expect(mockShowTransientSyncToast).toHaveBeenCalledWith({
            message: 'Alles aktuell – keine neuen Einträge.',
            variant: 'info',
        });
    });
});
