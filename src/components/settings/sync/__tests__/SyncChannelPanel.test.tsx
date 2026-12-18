import { describe, it, expect, vi, beforeEach } from 'vitest';
import { render, screen, fireEvent, waitFor } from '@testing-library/react';
import { UiModeProvider } from '../../../../context/UiModeContext';
import { SyncChannelPanel } from '../SyncChannelPanel';
import { settingsService } from '../../../../services/settingsService';
import { postService } from '../../../../services/postService';

vi.mock('../../../../services/settingsService', () => ({
    settingsService: {
        getConfig: vi.fn(),
        patchUiPreferences: vi.fn(),
    },
}));

vi.mock('../../../../services/postService', () => ({
    postService: {
        getPostInboxSummary: vi.fn(),
        unmutePostSender: vi.fn(),
        rotatePostInboxKeys: vi.fn(),
    },
}));

const defaultChannels = {
    postAcceptFromContacts: true,
    marketSyncEnabled: true,
    wotShareViaSync: true,
    shareMinLevel: 1,
    marketPollWifiOnly: false,
};

describe('SyncChannelPanel (§6.2 Simple vs Expert Mailbox Controls)', () => {
    beforeEach(() => {
        vi.clearAllMocks();
        vi.mocked(settingsService.getConfig).mockResolvedValue({
            uiPreferences: {
                uiMode: 'expert',
                balanceViewMode: 'spendable',
                marketShowUnknown: false,
                maxStoredCards: 200,
                marketSendCardOnPayment: false,
                marketSyncEnabled: true,
                shareMinLevel: 1,
                marketPollWifiOnly: false,
                wotShareViaSync: true,
                postAcceptFromContacts: true,
                mediaAutoLoadMaxHops: 1,
                postPaymentIntakePolicy: 'standard',
            },
            securityPolicy: {
                sessionTimeoutSeconds: 900,
                privacyDefault: 'ask',
                devModeUnlocked: false,
                autoBackupEnabled: false,
                syncBackupEnabled: true,
                marketSelectedSyncs: [],
                publicSyncs: [],
            },
            lifecycle: {
                pendingRestoreL2Reconciliation: false,
                backupDirty: false,
            },
        });
        vi.mocked(postService.getPostInboxSummary).mockResolvedValue({
            pendingSignRequests: [],
            pendingWotHandshakes: [],
            messageThreads: [],
            unacknowledgedPayments: [],
            mutedPostSenders: ['did:key:z6MkMutedSender1111111111111111111111111111111'],
        });
        vi.mocked(settingsService.patchUiPreferences).mockImplementation(async (patch) => ({
            uiMode: 'expert',
            balanceViewMode: 'spendable',
            marketShowUnknown: false,
            maxStoredCards: 200,
            marketSendCardOnPayment: false,
            marketSyncEnabled: true,
            shareMinLevel: 1,
            marketPollWifiOnly: false,
            wotShareViaSync: true,
            postAcceptFromContacts: true,
            mediaAutoLoadMaxHops: 1,
            postPaymentIntakePolicy: patch.postPaymentIntakePolicy ?? 'standard',
        }));
        vi.mocked(postService.unmutePostSender).mockResolvedValue([]);
        vi.mocked(postService.rotatePostInboxKeys).mockResolvedValue('NewOpenTokenB6422CharsX');
    });

    it('keeps intake policy, muted senders, and key rotation hidden in simple mode', () => {
        render(
            <UiModeProvider initialMode="simple">
                <SyncChannelPanel
                    channelSettings={defaultChannels}
                    onChannelSettingChange={vi.fn()}
                />
            </UiModeProvider>,
        );
        expect(screen.queryByTestId('sync-channel-expert-mailbox')).not.toBeInTheDocument();
    });

    it('exposes intake policy toggle, unmute, and salt/token key rotation in expert mode', async () => {
        render(
            <UiModeProvider initialMode="expert">
                <SyncChannelPanel
                    channelSettings={defaultChannels}
                    onChannelSettingChange={vi.fn()}
                />
            </UiModeProvider>,
        );

        const toggle = (await screen.findByTestId('post-intake-policy-toggle')) as HTMLInputElement;
        expect(toggle.checked).toBe(true);
        fireEvent.click(toggle);
        await waitFor(() => {
            expect(settingsService.patchUiPreferences).toHaveBeenCalledWith(
                { postPaymentIntakePolicy: 'strict' },
                undefined,
            );
        });

        const unmuteBtn = await screen.findByTestId(
            'unmute-post-sender-did:key:z6MkMutedSender1111111111111111111111111111111',
        );
        fireEvent.click(unmuteBtn);
        await waitFor(() => {
            expect(postService.unmutePostSender).toHaveBeenCalledWith(
                'did:key:z6MkMutedSender1111111111111111111111111111111',
                undefined,
            );
        });

        fireEvent.click(screen.getByTestId('rotate-post-salt-btn'));
        await waitFor(() => {
            expect(postService.rotatePostInboxKeys).toHaveBeenCalledWith(
                true,
                false,
                false,
                undefined,
            );
        });

        fireEvent.click(screen.getByTestId('drop-previous-open-token-checkbox'));
        fireEvent.click(screen.getByTestId('rotate-post-token-btn'));
        await waitFor(() => {
            expect(postService.rotatePostInboxKeys).toHaveBeenCalledWith(
                false,
                true,
                true,
                undefined,
            );
        });
    });
});
