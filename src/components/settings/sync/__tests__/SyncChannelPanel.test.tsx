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
        rotatePostOpenToken: vi.fn(),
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
        const fortyDaysAgo = Math.floor(Date.now() / 1000) - 40 * 86400;
        vi.mocked(postService.getPostInboxSummary).mockResolvedValue({
            pendingSignRequests: [],
            pendingWotHandshakes: [],
            messageThreads: [],
            unacknowledgedPayments: [],
            mutedPostSenders: ['did:key:z6MkMutedSender1111111111111111111111111111111'],
            postOpenTokenCreatedAt: fortyDaysAgo,
            postOpenTokenLastRotatedAt: null,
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
        vi.mocked(postService.rotatePostOpenToken).mockResolvedValue({
            openTokenB64: 'NewOpenTokenB6422CharsX',
            updatedAt: Math.floor(Date.now() / 1000),
            aclSynced: true,
        });
    });

    it('keeps intake policy, muted senders, and emergency QR reset hidden in simple mode', () => {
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

    it('keeps emergency QR reset collapsed without legacy salt/grace controls and requires modal confirmation', async () => {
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

        // Legacy controls must be gone and emergency section starts collapsed.
        expect(screen.queryByTestId('rotate-post-salt-btn')).not.toBeInTheDocument();
        expect(screen.queryByTestId('drop-previous-open-token-checkbox')).not.toBeInTheDocument();
        expect(screen.queryByTestId('open-emergency-qr-reset-modal-btn')).not.toBeInTheDocument();

        // Expand emergency disclosure and verify active-since date is shown.
        fireEvent.click(screen.getByTestId('emergency-qr-reset-toggle'));
        expect(await screen.findByTestId('emergency-qr-active-since')).toBeInTheDocument();
        expect(screen.queryByTestId('emergency-qr-recent-warning')).not.toBeInTheDocument();

        // Opening the modal must NOT invoke backend; cancelling must NOT invoke backend.
        fireEvent.click(screen.getByTestId('open-emergency-qr-reset-modal-btn'));
        expect(postService.rotatePostOpenToken).not.toHaveBeenCalled();
        fireEvent.click(screen.getByRole('button', { name: /abbrechen|cancel/i }));
        expect(postService.rotatePostOpenToken).not.toHaveBeenCalled();

        // Confirming calls rotatePostOpenToken exactly once and shows synced notice.
        fireEvent.click(screen.getByTestId('open-emergency-qr-reset-modal-btn'));
        fireEvent.click(
            screen.getByRole('button', { name: /jetzt sperren & erneuern|revoke & renew now/i }),
        );
        await waitFor(() => {
            expect(postService.rotatePostOpenToken).toHaveBeenCalledTimes(1);
            expect(postService.rotatePostOpenToken).toHaveBeenCalledWith(undefined);
        });
        expect(await screen.findByTestId('post-mailbox-expert-notice')).toHaveTextContent(
            /sofort gesperrt|revoked immediately/i,
        );
        // After rotating, cooldown is active and button becomes disabled.
        expect(screen.getByTestId('open-emergency-qr-reset-modal-btn')).toBeDisabled();
        expect(screen.getByTestId('emergency-qr-cooldown-notice')).toBeInTheDocument();
    });

    it('shows honest offline notice when aclSynced is false', async () => {
        vi.mocked(postService.rotatePostOpenToken).mockResolvedValue({
            openTokenB64: 'NewOpenTokenB6422CharsX',
            updatedAt: Math.floor(Date.now() / 1000),
            aclSynced: false,
        });

        render(
            <UiModeProvider initialMode="expert">
                <SyncChannelPanel
                    channelSettings={defaultChannels}
                    onChannelSettingChange={vi.fn()}
                />
            </UiModeProvider>,
        );

        fireEvent.click(await screen.findByTestId('emergency-qr-reset-toggle'));
        fireEvent.click(await screen.findByTestId('open-emergency-qr-reset-modal-btn'));
        fireEvent.click(
            screen.getByRole('button', { name: /jetzt sperren & erneuern|revoke & renew now/i }),
        );

        expect(await screen.findByTestId('post-mailbox-expert-notice')).toHaveTextContent(
            /nicht erreichbar|could not be reached/i,
        );
    });

    it('disables button and shows remaining minutes during 10-minute cooldown', async () => {
        const twoMinsAgo = Math.floor(Date.now() / 1000) - 120;
        vi.mocked(postService.getPostInboxSummary).mockResolvedValue({
            pendingSignRequests: [],
            pendingWotHandshakes: [],
            messageThreads: [],
            unacknowledgedPayments: [],
            mutedPostSenders: [],
            postOpenTokenCreatedAt: twoMinsAgo,
            postOpenTokenLastRotatedAt: twoMinsAgo,
        });

        render(
            <UiModeProvider initialMode="expert">
                <SyncChannelPanel
                    channelSettings={defaultChannels}
                    onChannelSettingChange={vi.fn()}
                />
            </UiModeProvider>,
        );

        fireEvent.click(await screen.findByTestId('emergency-qr-reset-toggle'));
        const actionBtn = await screen.findByTestId('open-emergency-qr-reset-modal-btn');
        expect(actionBtn).toBeDisabled();
        expect(screen.getByTestId('emergency-qr-cooldown-notice')).toHaveTextContent(/8/);
    });

    it('warns with exact date when rotated within 30 days (including 1 day ago) and still allows emergency reset', async () => {
        const oneDayAgo = Math.floor(Date.now() / 1000) - 86400;
        const expectedDate = new Intl.DateTimeFormat('en', { dateStyle: 'medium' }).format(
            new Date(oneDayAgo * 1000),
        );
        vi.mocked(postService.getPostInboxSummary).mockResolvedValue({
            pendingSignRequests: [],
            pendingWotHandshakes: [],
            messageThreads: [],
            unacknowledgedPayments: [],
            mutedPostSenders: [],
            postOpenTokenCreatedAt: oneDayAgo,
            postOpenTokenLastRotatedAt: oneDayAgo,
        });

        render(
            <UiModeProvider initialMode="expert">
                <SyncChannelPanel
                    channelSettings={defaultChannels}
                    onChannelSettingChange={vi.fn()}
                />
            </UiModeProvider>,
        );

        fireEvent.click(await screen.findByTestId('emergency-qr-reset-toggle'));
        const panelWarn = await screen.findByTestId('emergency-qr-recent-warning');
        expect(panelWarn).toHaveTextContent(expectedDate);
        expect(panelWarn.textContent).not.toMatch(/\b1\s+(Tagen|days)\b/i);
        const actionBtn = screen.getByTestId('open-emergency-qr-reset-modal-btn');
        expect(actionBtn).not.toBeDisabled();

        fireEvent.click(actionBtn);
        expect(await screen.findByTestId('emergency-qr-modal-recent-warning')).toHaveTextContent(
            expectedDate,
        );
        fireEvent.click(
            screen.getByRole('button', { name: /jetzt sperren & erneuern|revoke & renew now/i }),
        );
        await waitFor(() => {
            expect(postService.rotatePostOpenToken).toHaveBeenCalledTimes(1);
        });
    });

    it('immediately disables button and shows countdown when backend returns cooldown error', async () => {
        vi.mocked(postService.rotatePostOpenToken).mockRejectedValue(
            new Error('POST_OPEN_TOKEN_COOLDOWN:240'),
        );

        render(
            <UiModeProvider initialMode="expert">
                <SyncChannelPanel
                    channelSettings={defaultChannels}
                    onChannelSettingChange={vi.fn()}
                />
            </UiModeProvider>,
        );

        fireEvent.click(await screen.findByTestId('emergency-qr-reset-toggle'));
        const actionBtn = await screen.findByTestId('open-emergency-qr-reset-modal-btn');
        expect(actionBtn).not.toBeDisabled();

        fireEvent.click(actionBtn);
        fireEvent.click(
            screen.getByRole('button', { name: /jetzt sperren & erneuern|revoke & renew now/i }),
        );

        expect(await screen.findByTestId('post-mailbox-expert-notice')).toHaveTextContent(/4/);
        expect(screen.getByTestId('open-emergency-qr-reset-modal-btn')).toBeDisabled();
        expect(screen.getByTestId('emergency-qr-cooldown-notice')).toHaveTextContent(/4/);
    });
});
