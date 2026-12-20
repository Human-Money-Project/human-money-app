import { render, screen, waitFor, fireEvent } from '@testing-library/react';
import { describe, it, expect, beforeEach, vi } from 'vitest';
import { Dashboard } from '../Dashboard';
import { ActiveVouchersDisclosure } from '../dashboard/ActiveVouchersDisclosure';
import { UiModeProvider } from '../../../context/UiModeContext';
import { profileService } from '../../../services/profileService';
import { voucherService } from '../../../services/voucherService';
import { settingsService } from '../../../services/settingsService';
import { transferService } from '../../../services/transferService';
import { contactService } from '../../../services/contactService';
import { marketService } from '../../../services/marketService';
import { postService } from '../../../services/postService';
import { recoveryService } from '../../../services/recoveryService';
import { backupService } from '../../../services/backupService';
import { writeText } from '@tauri-apps/plugin-clipboard-manager';
import { AggregatedBalance, VoucherSummary, AppConfigDto, IntegrityReport } from '../../../types';

vi.mock('../../../services/profileService');
vi.mock('../../../services/voucherService');
vi.mock('../../../services/settingsService');
vi.mock('../../../services/transferService');
vi.mock('../../../services/contactService');
vi.mock('../../../services/marketService');
vi.mock('../../../services/postService');
vi.mock('../../../services/recoveryService');
vi.mock('../../../services/backupService');
vi.mock('@tauri-apps/plugin-clipboard-manager', () => ({
    writeText: vi.fn(),
}));

const mockNavigate = vi.fn();
const mockGoBack = vi.fn();

vi.mock('../../../context/NavigationContext', () => ({
    useNavigation: () => ({
        navigate: mockNavigate,
        goBack: mockGoBack,
        appState: { view: 'logged_in' },
    }),
}));

let mockIntegrityReport: IntegrityReport | null = null;

vi.mock('../../../context/SessionContext', () => ({
    useSession: () => ({
        isAuthenticated: true,
        hasCachedSession: true,
        profileName: 'Alice',
        integrityReport: mockIntegrityReport,
        protectAction: vi.fn((fn: (pwd: string | null) => unknown) => fn('pwd')),
        lockSession: vi.fn(),
    }),
    useOptionalSession: () => null,
}));

vi.mock('react-i18next', () => ({
    useTranslation: () => ({
        t: (key: string, defaultOrOptions?: string | Record<string, unknown>, options?: Record<string, unknown>) => {
            const opts = (typeof defaultOrOptions === 'object' ? defaultOrOptions : options) || {};
            if (opts.amount !== undefined) return `${key}:${String(opts.amount)}`;
            if (opts.count !== undefined) return `${key}:${String(opts.count)}`;
            if (typeof defaultOrOptions === 'string') return defaultOrOptions;
            return key;
        },
        i18n: { language: 'en' },
    }),
}));

const mockBalances: AggregatedBalance[] = [
    {
        standardName: 'Minuto Standard',
        standardUuid: 'uuid-minuto',
        unit: 'MIN',
        totalAmount: '700',
        displayCurrency: 'Minuto',
        displayStandardName: 'Minuto Standard',
        isTestVoucher: false,
        receivedAmount: '0',
        ownAvailableAmount: '700',
        ownCirculatingAmount: '300',
        netBalance: '-300',
    }
];

const mockVouchers: VoucherSummary[] = [
    {
        localInstanceId: 'inst-1',
        creatorId: 'did:key:own',
        currentAmount: '700',
        unit: 'MIN',
        displayCurrency: 'Minuto',
        displayStandardName: 'Minuto Standard',
        rawStandardName: 'Minuto Standard',
        voucherStandardUuid: 'uuid-minuto',
        status: 'active',
        isTestVoucher: false,
        validUntil: new Date(Date.now() + 15 * 24 * 60 * 60 * 1000).toISOString(), // 15 days -> expiring soon!
        description: 'Test voucher',
        transactionCount: 1,
        signaturesCount: 2,
        hasCollateral: false,
        allowPartialTransfers: true,
    }
];

const mockConfig: AppConfigDto = {
    uiPreferences: {
        uiMode: 'simple',
        lastUsedDirectory: null,
        balanceViewMode: 'spendable',
        marketShowUnknown: true,
        maxStoredCards: 2000,
        marketSendCardOnPayment: false,
        marketSyncEnabled: true,
        shareMinLevel: 1,
        marketPollWifiOnly: false,
        wotShareViaSync: true,
        postAcceptFromContacts: true,
        mediaAutoLoadMaxHops: 2,
    },
    securityPolicy: {
        sessionTimeoutSeconds: 600,
        privacyDefault: 'ask',
        devModeUnlocked: false,
        autoBackupEnabled: true,
        syncBackupEnabled: true,
        backupSyncFolder: null,
        backupProtectionMode: null,
        marketSelectedSyncs: [],
        publicSyncs: [],
    },
    lifecycle: {
        pendingRestoreL2Reconciliation: false,
        backupDirty: false,
        lastBackupAt: null,
        lastSyncBackupAt: null,
    },
};

describe('Dashboard Component', () => {
    beforeEach(() => {
        vi.clearAllMocks();
        localStorage.clear();
        mockIntegrityReport = null;
        vi.mocked(writeText).mockResolvedValue(undefined);
        vi.mocked(recoveryService.getRecoveryProtectionStatus).mockResolvedValue({
            hasVoucher: false,
            confirmedGuardiansCount: 0,
            requiredThreshold: 2,
            guardians: [],
            emergencySheetConfirmedAt: null,
            hasIdentityRecovery: false,
            syncBackupCount: 0,
            hasSyncBackup: false,
            hasLocalBackup: false,
            hasVoucherBackup: false,
            guardianWards: [],
        });
        vi.mocked(postService.getPostInboxSummary).mockResolvedValue({
            pendingSignRequests: [],
            pendingWotHandshakes: [],
            messageThreads: [],
            unacknowledgedPayments: [],
        });
        vi.mocked(postService.syncPostChannels).mockResolvedValue({
            uploadedTo: 0,
            polledSyncs: 0,
            importedPayments: 0,
            importedReceipts: 0,
            importedSignatures: 0,
            newSignRequests: 0,
            newWotHandshakes: 0,
            newMessageThreads: 0,
            newThreadMessages: 0,
            prunedBoxes: 0,
            errors: [],
        });
        vi.mocked(marketService.getSyncOverviewStatus).mockResolvedValue({
            connectedCount: 0,
            pendingCount: 0,
            friendSyncs: 0,
            publicSyncs: 0,
            hasOwnSync: false,
            lastSyncAt: null,
        });
        vi.mocked(profileService.getUserId).mockResolvedValue('did:key:own');
        vi.mocked(profileService.getProfile).mockResolvedValue({
            id: 'did:key:own',
            firstName: 'Alice',
            lastName: 'Tester',
        });
        vi.mocked(voucherService.getTotalBalanceByCurrency).mockResolvedValue(mockBalances);
        vi.mocked(voucherService.getSummaries).mockResolvedValue(mockVouchers);
        vi.mocked(settingsService.getConfig).mockResolvedValue(mockConfig);
        vi.mocked(settingsService.patchUiPreferences).mockResolvedValue(mockConfig.uiPreferences);
        vi.mocked(transferService.getHistory).mockResolvedValue([]);
        vi.mocked(transferService.getEventHistory).mockResolvedValue([]);
        vi.mocked(contactService.getContacts).mockResolvedValue([]);
    });

    it('renders spendable balance by default and toggles to net balance mode in expert mode', async () => {
        render(
            <UiModeProvider initialMode="expert">
                <Dashboard />
            </UiModeProvider>
        );

        await waitFor(() => {
            // Spendable mode shows totalAmount = 700.00 (or 700,00 depending on environment locale)
            expect(screen.getByText(/700[.,]00/)).toBeInTheDocument();
        });

        // Click Net Balance toggle button
        const netModeBtn = screen.getByText('dashboard.modeNet');
        fireEvent.click(netModeBtn);

        await waitFor(() => {
            // In net balance mode, it displays netBalance = -300.00
            expect(screen.getByText(/-300[.,]00/)).toBeInTheDocument();
            // And shows own available frame
            expect(screen.getByText(/dashboard\.ownFrameAvailable.*700[.,]00/i)).toBeInTheDocument();
        });

        // Preference change should persist via UI preferences instead of localStorage
        await waitFor(() => {
            expect(settingsService.patchUiPreferences).toHaveBeenCalledWith({ balanceViewMode: 'net' });
        });
    });

    it('hides net balance toggle and omits duplicate top identity header in simple mode', async () => {
        render(
            <UiModeProvider initialMode="simple">
                <Dashboard />
            </UiModeProvider>
        );

        await waitFor(() => {
            expect(screen.getByText(/700[.,]00/)).toBeInTheDocument();
        });

        expect(screen.queryByText('dashboard.modeNet')).not.toBeInTheDocument();
        expect(screen.queryByTestId('tech-id')).not.toBeInTheDocument();
        expect(screen.queryByText('Alice')).not.toBeInTheDocument();
    });

    it('shows balance breakdown popover only in expert mode and hides info button in simple mode', async () => {
        const simpleRender = render(
            <UiModeProvider initialMode="simple">
                <Dashboard />
            </UiModeProvider>
        );

        await waitFor(() => {
            expect(screen.getByText('Minuto Standard')).toBeInTheDocument();
        });
        expect(screen.queryByLabelText('dashboard.balanceDetailsTooltip')).not.toBeInTheDocument();
        simpleRender.unmount();

        render(
            <UiModeProvider initialMode="expert">
                <Dashboard />
            </UiModeProvider>
        );

        await waitFor(() => {
            expect(screen.getByText('Minuto Standard')).toBeInTheDocument();
        });

        const infoBtn = screen.getByLabelText('dashboard.balanceDetailsTooltip');
        fireEvent.click(infoBtn);

        await waitFor(() => {
            expect(screen.getByText('dashboard.balanceBreakdownTitle')).toBeInTheDocument();
            expect(screen.getByText(/dashboard\.breakdownReceived/i)).toBeInTheDocument();
            expect(screen.getByText(/dashboard\.breakdownOwnAvailable/i)).toBeInTheDocument();
            expect(screen.getByText(/dashboard\.breakdownOwnCirculating/i)).toBeInTheDocument();
            expect(screen.getByText(/\+0[.,]00/)).toBeInTheDocument();
            expect(screen.getByText(/\+700[.,]00/)).toBeInTheDocument();
            expect(screen.getAllByText(/-300[.,]00/)).toHaveLength(2);
        });
        expect(mockNavigate).not.toHaveBeenCalled();
    });

    it('displays expiring soon warning banner and navigates to wallet with filter', async () => {
        render(<Dashboard />);

        await waitFor(() => {
            expect(screen.getByText('dashboard.expiringSoonTitle:1')).toBeInTheDocument();
        });

        const bannerText = screen.getByText('dashboard.expiringSoonTitle:1');
        const bannerCard = bannerText.closest('.cursor-pointer');
        expect(bannerCard).not.toBeNull();
        fireEvent.click(bannerCard as HTMLElement);
        expect(mockNavigate).toHaveBeenCalledWith({
            view: 'wallet',
            initialStatusFilter: 'active',
            initialFilter: 'expiringSoon',
            initialExpiringDays: 180,
        });
    });

    it('dismisses expiring soon banner without navigating and persists snooze timestamp', async () => {
        const nowSec = Math.floor(Date.now() / 1000);
        vi.mocked(settingsService.patchUiPreferences).mockImplementation(async (patch) => ({
            ...mockConfig.uiPreferences,
            ...patch,
        }));

        render(<Dashboard />);
        const dismissBtn = await screen.findByTestId('dashboard-expiring-soon-dismiss-btn');
        fireEvent.click(dismissBtn);

        await waitFor(() => {
            expect(screen.queryByTestId('dashboard-expiring-soon-banner-btn')).not.toBeInTheDocument();
        });
        expect(mockNavigate).not.toHaveBeenCalled();
        const snoozeCall = vi.mocked(settingsService.patchUiPreferences).mock.calls[0][0];
        expect(snoozeCall.expiryWarningSnoozedUntilUnix).toBeGreaterThanOrEqual(nowSec + 30 * 86_400 - 5);
        expect(snoozeCall.expiryWarningSnoozedUntilUnix).toBeLessThanOrEqual(nowSec + 30 * 86_400 + 5);
    });

    it('keeps expiring soon banner visible when saving dismiss snooze fails', async () => {
        vi.mocked(settingsService.patchUiPreferences).mockRejectedValueOnce(new Error('save failed'));

        render(<Dashboard />);
        const dismissBtn = await screen.findByTestId('dashboard-expiring-soon-dismiss-btn');
        fireEvent.click(dismissBtn);

        await waitFor(() => {
            expect(settingsService.patchUiPreferences).toHaveBeenCalledTimes(1);
        });
        expect(screen.getByTestId('dashboard-expiring-soon-banner-btn')).toBeInTheDocument();
    });

    it('dismisses expiring soon banner even when initial getConfig fails and appConfig is null', async () => {
        const nowSec = Math.floor(Date.now() / 1000);
        vi.mocked(settingsService.getConfig).mockRejectedValueOnce(new Error('config unavailable'));
        vi.mocked(settingsService.patchUiPreferences).mockImplementationOnce(async (patch) => ({
            ...mockConfig.uiPreferences,
            ...patch,
        }));

        render(<Dashboard />);
        const dismissBtn = await screen.findByTestId('dashboard-expiring-soon-dismiss-btn');
        fireEvent.click(dismissBtn);

        await waitFor(() => {
            expect(screen.queryByTestId('dashboard-expiring-soon-banner-btn')).not.toBeInTheDocument();
        });
        expect(mockNavigate).not.toHaveBeenCalled();
        const snoozeCall = vi.mocked(settingsService.patchUiPreferences).mock.calls[0][0];
        expect(snoozeCall.expiryWarningSnoozedUntilUnix).toBeGreaterThanOrEqual(nowSec + 30 * 86_400 - 5);
        expect(snoozeCall.expiryWarningSnoozedUntilUnix).toBeLessThanOrEqual(nowSec + 30 * 86_400 + 5);
    });

    it('respects custom expiryWarningDays, disabled 0, and active snooze from uiPreferences', async () => {
        const dayMs = 24 * 60 * 60 * 1000;
        vi.mocked(voucherService.getSummaries).mockResolvedValue([
            {
                ...mockVouchers[0],
                localInstanceId: 'inst-30d',
                validUntil: new Date(Date.now() + 30 * dayMs).toISOString(),
            },
            {
                ...mockVouchers[0],
                localInstanceId: 'inst-120d',
                validUntil: new Date(Date.now() + 120 * dayMs).toISOString(),
            },
        ]);
        vi.mocked(settingsService.getConfig).mockResolvedValueOnce({
            ...mockConfig,
            uiPreferences: { ...mockConfig.uiPreferences, expiryWarningDays: 60 },
        });

        const { unmount } = render(<Dashboard />);
        await waitFor(() => {
            expect(screen.getByText('dashboard.expiringSoonTitle:1')).toBeInTheDocument();
        });
        fireEvent.click(screen.getByTestId('dashboard-expiring-soon-banner-btn'));
        expect(mockNavigate).toHaveBeenCalledWith({
            view: 'wallet',
            initialStatusFilter: 'active',
            initialFilter: 'expiringSoon',
            initialExpiringDays: 60,
        });
        unmount();

        // Disabled (0) hides banner even with expiring vouchers
        vi.mocked(settingsService.getConfig).mockResolvedValueOnce({
            ...mockConfig,
            uiPreferences: { ...mockConfig.uiPreferences, expiryWarningDays: 0 },
        });
        const { unmount: unmountDisabled } = render(<Dashboard />);
        await waitFor(() => {
            expect(screen.getByText(/700[.,]00/)).toBeInTheDocument();
        });
        expect(screen.queryByTestId('dashboard-expiring-soon-banner-btn')).not.toBeInTheDocument();
        unmountDisabled();

        // Active snooze hides banner
        const futureSnooze = Math.floor(Date.now() / 1000) + 10 * 86_400;
        vi.mocked(settingsService.getConfig).mockResolvedValueOnce({
            ...mockConfig,
            uiPreferences: {
                ...mockConfig.uiPreferences,
                expiryWarningDays: 180,
                expiryWarningSnoozeDays: 30,
                expiryWarningSnoozedUntilUnix: futureSnooze,
            },
        });
        render(<Dashboard />);
        await waitFor(() => {
            expect(screen.getByText(/700[.,]00/)).toBeInTheDocument();
        });
        expect(screen.queryByTestId('dashboard-expiring-soon-banner-btn')).not.toBeInTheDocument();
    });

    it('counts active vouchers expiring within 180 days (120d included, 200d excluded) in dashboard banner', async () => {
        const dayMs = 24 * 60 * 60 * 1000;
        vi.mocked(voucherService.getSummaries).mockResolvedValue([
            {
                ...mockVouchers[0],
                localInstanceId: 'inst-120d',
                validUntil: new Date(Date.now() + 120 * dayMs).toISOString(),
            },
            {
                ...mockVouchers[0],
                localInstanceId: 'inst-200d',
                validUntil: new Date(Date.now() + 200 * dayMs).toISOString(),
            },
        ]);

        render(<Dashboard />);

        await waitFor(() => {
            expect(screen.getByText('dashboard.expiringSoonTitle:1')).toBeInTheDocument();
        });
    });

    it('omits duplicate TechId and profile header pill even in expert mode because Sidebar shows identity', async () => {
        render(
            <UiModeProvider initialMode="expert">
                <Dashboard />
            </UiModeProvider>
        );
        await waitFor(() => {
            expect(screen.getByText(/700[.,]00/)).toBeInTheDocument();
        });

        expect(screen.queryByTestId('tech-id')).not.toBeInTheDocument();
        expect(screen.queryByText('Alice')).not.toBeInTheDocument();
    });

    it('renders primary action bar at the top with send, receive, and create buttons', async () => {
        render(<Dashboard />);

        await waitFor(() => {
            expect(screen.getByTestId('dashboard-primary-actions')).toBeInTheDocument();
        });

        const sendBtn = screen.getByTestId('dashboard-action-send');
        const receiveBtn = screen.getByTestId('dashboard-action-receive');
        const createBtn = screen.getByTestId('dashboard-action-create');

        expect(sendBtn).toBeInTheDocument();
        expect(receiveBtn).toBeInTheDocument();
        expect(createBtn).toBeInTheDocument();

        fireEvent.click(sendBtn);
        expect(mockNavigate).toHaveBeenCalledWith({ view: 'send_vouchers' });

        fireEvent.click(receiveBtn);
        expect(mockNavigate).toHaveBeenCalledWith({ view: 'receive_bundle' });

        fireEvent.click(createBtn);
        expect(mockNavigate).toHaveBeenCalledWith({ view: 'create_voucher', previousView: { view: 'logged_in' } });
    });

    it('displays concrete cause-based security warning with "Jetzt beheben" button and info hint', async () => {
        mockIntegrityReport = { type: 'manipulatedItems', items: ['item-1'] };
        render(<Dashboard />);

        await waitFor(() => {
            expect(screen.getByTestId('security-warning-card')).toBeInTheDocument();
        });

        expect(screen.getByText('Gutschein-Konflikt oder Datenabweichung erkannt')).toBeInTheDocument();
        expect(screen.getByTestId('fix-integrity-button')).toBeInTheDocument();

        // Clicking "Jetzt beheben" opens the integrity report modal
        fireEvent.click(screen.getByTestId('fix-integrity-button'));
        await waitFor(() => {
            expect(screen.getByText('integrity.manipulatedItemsTitle')).toBeInTheDocument();
        });
    });

    it('displays explanatory empty balance state with voucherBasics hint when balances are empty', async () => {
        vi.mocked(voucherService.getTotalBalanceByCurrency).mockResolvedValue([]);
        vi.mocked(voucherService.getSummaries).mockResolvedValue([]);

        render(<Dashboard />);

        await waitFor(() => {
            expect(screen.getByTestId('dashboard-empty-balances')).toBeInTheDocument();
        });

        expect(screen.getByText('Noch keine Gutscheine')).toBeInTheDocument();
        expect(screen.getByText(/Gutscheine sind Versprechen von Menschen/i)).toBeInTheDocument();

        // Check empty state buttons
        const createBtn = screen.getByTestId('empty-balance-create-btn');
        fireEvent.click(createBtn);
        expect(mockNavigate).toHaveBeenCalledWith({ view: 'create_voucher', previousView: { view: 'logged_in' } });
    });

    it('shows collapsible voucher overview with issuer and expiry, hiding full wallet button in simple mode and showing it in expert mode', async () => {
        const simpleRender = render(
            <UiModeProvider initialMode="simple">
                <Dashboard />
            </UiModeProvider>
        );

        const toggleBtn = await screen.findByTestId('dashboard-vouchers-toggle');
        expect(screen.queryByTestId('dashboard-vouchers-list')).not.toBeInTheDocument();

        fireEvent.click(toggleBtn);

        await waitFor(() => {
            expect(screen.getByTestId('dashboard-vouchers-list')).toBeInTheDocument();
        });

        const row = screen.getByTestId('dashboard-voucher-row');
        expect(row).toHaveTextContent(/700[.,]00 Minuto/);
        expect(row).toHaveTextContent('dashboard.voucherIssuedBy');
        expect(row).toHaveTextContent('dashboard.expiresInDays:15');
        expect(screen.queryByTestId('dashboard-open-wallet-btn')).not.toBeInTheDocument();

        fireEvent.click(row);
        expect(mockNavigate).toHaveBeenCalledWith({
            view: 'voucher_details',
            voucherId: 'inst-1',
            previousView: { view: 'logged_in' },
        });

        simpleRender.unmount();

        // Expert mode exposes button to open full voucher list with filters
        render(
            <UiModeProvider initialMode="expert">
                <Dashboard />
            </UiModeProvider>
        );

        fireEvent.click(await screen.findByTestId('dashboard-vouchers-toggle'));
        const openWalletBtn = await screen.findByTestId('dashboard-open-wallet-btn');
        fireEvent.click(openWalletBtn);
        expect(mockNavigate).toHaveBeenCalledWith({ view: 'wallet' });
    });

    it('hides security warning card when integrityReport is null and maps invalidSignature report', async () => {
        mockIntegrityReport = null;
        const firstRender = render(<Dashboard />);

        await waitFor(() => {
            expect(screen.getByText('Minuto Standard')).toBeInTheDocument();
        });
        expect(screen.queryByTestId('security-warning-card')).not.toBeInTheDocument();
        firstRender.unmount();

        mockIntegrityReport = { type: 'invalidSignature' };
        const sigRender = render(<Dashboard />);

        await waitFor(() => {
            expect(screen.getByTestId('security-warning-card')).toBeInTheDocument();
        });
        expect(screen.getByText('Ungültige Profil-Signatur erkannt')).toBeInTheDocument();
        sigRender.unmount();

        mockIntegrityReport = { type: 'missingIntegrityRecord' };
        render(<Dashboard />);

        await waitFor(() => {
            expect(screen.getByTestId('security-warning-card')).toBeInTheDocument();
        });
        expect(screen.getByText('Profil-Integrität muss aktualisiert werden')).toBeInTheDocument();
    });

    it('wires FirstStepsChecklist completion props and hides checklist when all setup steps are complete', async () => {
        const firstRender = render(<Dashboard />);

        expect(await screen.findByTestId('first-steps-checklist')).toBeInTheDocument();
        firstRender.unmount();

        vi.mocked(profileService.getProfile).mockResolvedValue({
            id: 'did:key:own',
            firstName: 'Alice',
            lastName: 'Tester',
            geo: ['48.13:11.58:20'],
        });
        vi.mocked(contactService.getContacts).mockResolvedValue([
            {
                did: 'did:key:contact1',
                profile: { id: 'did:key:contact1', firstName: 'Bob' },
                tags: [],
                addedAt: '2024-01-01T00:00:00Z',
                trustLevel: 1,
            },
        ]);
        vi.mocked(marketService.getSyncOverviewStatus).mockResolvedValue({
            connectedCount: 1,
            pendingCount: 0,
            friendSyncs: 1,
            publicSyncs: 0,
            hasOwnSync: false,
            lastSyncAt: 1700000000,
        });
        vi.mocked(recoveryService.getRecoveryProtectionStatus).mockResolvedValue({
            hasVoucher: true,
            confirmedGuardiansCount: 0,
            requiredThreshold: 0,
            guardians: [],
            emergencySheetConfirmedAt: 1700000000,
            hasIdentityRecovery: true,
            syncBackupCount: 1,
            hasSyncBackup: true,
            hasLocalBackup: true,
            hasVoucherBackup: true,
            guardianWards: [],
            rehearsalDue: false,
        });
        vi.mocked(settingsService.getConfig).mockResolvedValue({
            ...mockConfig,
            lifecycle: {
                ...mockConfig.lifecycle,
                lastBackupAt: '2026-01-01T00:00:00Z',
            },
        });

        render(<Dashboard />);

        await waitFor(() => {
            expect(screen.getByText('Minuto Standard')).toBeInTheDocument();
        });
        expect(screen.queryByTestId('first-steps-checklist')).not.toBeInTheDocument();
    });

    it('refreshes FirstStepsChecklist live when MY_PROFILE_UPDATED_EVENT fires', async () => {
        vi.mocked(marketService.getSyncOverviewStatus).mockResolvedValueOnce({
            connectedCount: 1,
            pendingCount: 0,
            failingCount: 0,
            friendSyncs: 1,
            publicSyncs: 0,
            hasOwnSync: false,
            lastSyncAt: 1700000000,
        });
        render(<Dashboard />);

        expect(await screen.findByTestId('first-steps-checklist')).toBeInTheDocument();
        expect(screen.getByTestId('checklist-step-profileCard')).toBeInTheDocument();

        vi.mocked(profileService.getProfile).mockResolvedValue({
            id: 'did:key:own',
            firstName: 'Alice',
            lastName: 'Tester',
            geo: ['48.13:11.58:20'],
        });

        fireEvent(window, new CustomEvent('humoco:my-profile-updated'));

        await waitFor(() => {
            expect(screen.queryByTestId('checklist-step-profileCard')).not.toBeInTheDocument();
        });
    });

    it('omits unread-messages-dashboard-card even when inbox has unread threads', async () => {
        vi.mocked(postService.getPostInboxSummary).mockResolvedValue({
            pendingSignRequests: [],
            pendingWotHandshakes: [],
            messageThreads: [
                {
                    threadId: 'thr-dash-1',
                    counterpartyDid: 'did:key:zBob',
                    counterpartyName: 'Bob',
                    context: { kind: 'direct' },
                    messages: [{ msgId: 'm1', sender: 'peer', text: 'Hi', createdAt: 1000 }],
                    createdAt: 1000,
                    updatedAt: 1000,
                    unread: true,
                    replySyncs: [],
                    isContact: true,
                },
            ],
            unacknowledgedPayments: [],
        });

        render(<Dashboard />);

        await waitFor(() => {
            expect(screen.getByText(/700[.,]00/)).toBeInTheDocument();
        });
        expect(screen.queryByTestId('unread-messages-dashboard-card')).not.toBeInTheDocument();
    });

    it('shows risk-based backup warning at zero balance when contacts exist, and omits it on zero-risk empty wallet', async () => {
        vi.mocked(voucherService.getTotalBalanceByCurrency).mockResolvedValue([]);
        vi.mocked(voucherService.getSummaries).mockResolvedValue([]);
        vi.mocked(contactService.getContacts).mockResolvedValue([]);

        const zeroRiskRender = render(<Dashboard />);
        await waitFor(() => {
            expect(screen.getByTestId('dashboard-empty-balances')).toBeInTheDocument();
        });
        expect(screen.queryByTestId('protection-warning-banner')).not.toBeInTheDocument();
        zeroRiskRender.unmount();

        vi.mocked(contactService.getContacts).mockResolvedValue([
            {
                did: 'did:key:alice',
                profile: { id: 'did:key:alice', firstName: 'Alice' },
                tags: [],
                addedAt: '2026-01-01T00:00:00Z',
            },
        ]);

        render(<Dashboard />);
        const banner = await screen.findByTestId('protection-warning-banner');
        expect(banner).toHaveTextContent('dashboard.protectionWarningBothProfileOnly');
        expect(banner).not.toHaveTextContent(/dashboard\.protectionWarningBoth(?!ProfileOnly)/);
        fireEvent.click(banner);
        expect(mockNavigate).toHaveBeenCalledWith({
            view: 'settings',
            initialSection: 'backup',
        });
    });

    it('routes protection-warning-banner to security when voucher backup is healthy and only identity recovery is missing', async () => {
        vi.mocked(recoveryService.getRecoveryProtectionStatus).mockResolvedValue({
            hasVoucher: true,
            confirmedGuardiansCount: 0,
            requiredThreshold: 0,
            guardians: [],
            emergencySheetConfirmedAt: null,
            hasIdentityRecovery: false,
            syncBackupCount: 1,
            hasSyncBackup: true,
            hasLocalBackup: true,
            hasVoucherBackup: true,
            guardianWards: [],
            rehearsalDue: false,
        });
        vi.mocked(settingsService.getConfig).mockResolvedValue({
            ...mockConfig,
            lifecycle: {
                ...mockConfig.lifecycle,
                lastBackupAt: new Date().toISOString(),
            },
        });

        render(<Dashboard />);
        const banner = await screen.findByTestId('protection-warning-banner');
        fireEvent.click(banner);
        expect(mockNavigate).toHaveBeenCalledWith({
            view: 'settings',
            initialSection: 'security',
        });
    });

    it('groups multiple pending sign requests into one expandable banner', async () => {
        vi.mocked(postService.getPostInboxSummary).mockResolvedValue({
            pendingSignRequests: [
                {
                    msgId: 'sig-1',
                    senderDid: 'did:key:z1',
                    senderName: 'Bob',
                    createdAt: 1000,
                    replySyncs: [],
                    containerBytes: [1, 2],
                },
                {
                    msgId: 'sig-2',
                    senderDid: 'did:key:z2',
                    senderName: 'Clara',
                    createdAt: 1001,
                    replySyncs: [],
                    containerBytes: [3, 4],
                },
            ],
            pendingWotHandshakes: [],
            messageThreads: [],
            unacknowledgedPayments: [],
        });

        render(<Dashboard />);

        const groupCard = await screen.findByTestId('pending-sign-requests-group-card');
        expect(groupCard).toHaveTextContent('dashboard.pendingSignRequestsGroupTitle:2');
        expect(screen.queryAllByTestId('pending-sign-request-card')).toHaveLength(0);

        fireEvent.click(screen.getByTestId('toggle-sign-requests-group-button'));
        expect(screen.getAllByTestId('pending-sign-request-card')).toHaveLength(2);
    });

    it('handleReconcileSyncAlert shows still-blocked feedback and keeps stale alert when pendingRestoreL2Reconciliation stays true', async () => {
        const staleConfig: AppConfigDto = {
            ...mockConfig,
            lifecycle: {
                ...mockConfig.lifecycle,
                pendingRestoreL2Reconciliation: true,
                walletSyncAlert: {
                    kind: 'stale_local_backup',
                    mirrorWriteUrl: 'https://sync.example/sync.php',
                    localEpoch: 1,
                    localTxNonce: 2,
                    remoteEpoch: 2,
                    remoteTxNonce: 5,
                    detectedAt: '2026-11-30T00:00:00Z',
                    hasSignedAckProof: false,
                },
            },
        };
        vi.mocked(settingsService.getConfig)
            .mockResolvedValueOnce(staleConfig)
            // Fallback branch test when refreshed getConfig fails while pending stays true
            .mockRejectedValueOnce(new Error('transient config error'))
            .mockResolvedValueOnce({
                ...mockConfig,
                lifecycle: {
                    ...mockConfig.lifecycle,
                    pendingRestoreL2Reconciliation: false,
                    walletSyncAlert: null,
                },
            });
        vi.mocked(backupService.reconcileRestoredWalletL2)
            .mockResolvedValueOnce({
                activeVoucherQueriesCount: 0,
                reconciledSpentCount: 0,
                l2ReconciliationStatus: 'reconciled',
                pendingRestoreL2Reconciliation: true,
            })
            .mockResolvedValueOnce({
                activeVoucherQueriesCount: 1,
                reconciledSpentCount: 0,
                l2ReconciliationStatus: 'reconciled',
                pendingRestoreL2Reconciliation: false,
            });

        render(<Dashboard />);

        const reconcileBtn = await screen.findByRole('button', {
            name: /Gutscheine jetzt abgleichen|dashboard\.syncAlertReconcileBtn/i,
        });
        fireEvent.click(reconcileBtn);

        await waitFor(() => {
            expect(
                screen.getByText(/Online-Sicherheitsabgleich ist noch nicht abgeschlossen/i)
            ).toBeInTheDocument();
        });
        expect(
            screen.getByRole('button', {
                name: /Gutscheine jetzt abgleichen|dashboard\.syncAlertReconcileBtn/i,
            })
        ).toBeInTheDocument();

        // Positive control: once pendingRestoreL2Reconciliation becomes false, alert clears
        fireEvent.click(reconcileBtn);
        await waitFor(() => {
            expect(
                screen.queryByRole('button', {
                    name: /Gutscheine jetzt abgleichen|dashboard\.syncAlertReconcileBtn/i,
                })
            ).not.toBeInTheDocument();
        });
    });

    it('shows sync as Phase 1 step 1 when 0 syncs exist, opens StarterSyncConfirmModal, and advances live on sync status update', async () => {
        vi.mocked(marketService.getSyncOverviewStatus).mockResolvedValueOnce({
            connectedCount: 0,
            pendingCount: 0,
            failingCount: 0,
            friendSyncs: 0,
            publicSyncs: 0,
            hasOwnSync: false,
            lastSyncAt: null,
        });

        render(<Dashboard />);

        const checklist = await screen.findByTestId('first-steps-checklist');
        expect(checklist).toHaveAttribute('data-phase', 'start');
        const syncStep = await screen.findByTestId('checklist-step-sync');
        expect(checklist).toContainElement(syncStep);

        // Clicking sync step opens StarterSyncConfirmModal
        fireEvent.click(syncStep);
        expect(await screen.findByRole('dialog')).toBeInTheDocument();

        // Live sync update event advances past step 1 without requiring full page reload
        vi.mocked(marketService.getSyncOverviewStatus).mockResolvedValueOnce({
            connectedCount: 1,
            pendingCount: 0,
            failingCount: 0,
            friendSyncs: 0,
            publicSyncs: 1,
            hasOwnSync: false,
            lastSyncAt: 1700000000,
        });
        window.dispatchEvent(new Event('humoco:sync-status-updated'));

        await waitFor(() => {
            expect(screen.queryByTestId('checklist-step-sync')).not.toBeInTheDocument();
        });
    });

    it('hides welcome banner once profile info, contact, or voucher exists or user dismisses it', async () => {
        vi.mocked(voucherService.getTotalBalanceByCurrency).mockResolvedValueOnce([]);
        vi.mocked(voucherService.getSummaries).mockResolvedValueOnce([]);
        vi.mocked(contactService.getContacts).mockResolvedValueOnce([]);
        vi.mocked(profileService.getProfile).mockResolvedValueOnce({ id: 'did:key:fresh' });

        const fresh = render(<Dashboard />);
        expect(await screen.findByTestId('dashboard-welcome-banner')).toBeInTheDocument();

        fireEvent.click(screen.getByTestId('dismiss-welcome-banner'));
        expect(screen.queryByTestId('dashboard-welcome-banner')).not.toBeInTheDocument();
        fresh.unmount();

        // Existing user with profile name never sees the welcome banner even without dismissing
        localStorage.clear();
        vi.mocked(voucherService.getTotalBalanceByCurrency).mockResolvedValueOnce([]);
        vi.mocked(voucherService.getSummaries).mockResolvedValueOnce([]);
        vi.mocked(contactService.getContacts).mockResolvedValueOnce([]);
        vi.mocked(profileService.getProfile).mockResolvedValueOnce({
            id: 'did:key:own',
            firstName: 'Alice',
        });

        render(<Dashboard />);
        await screen.findByTestId('first-steps-checklist');
        expect(screen.queryByTestId('dashboard-welcome-banner')).not.toBeInTheDocument();
    });

    it('routes pending or failing sync step to settings/sync instead of StarterSyncModal and advances when connected', async () => {
        // Connected -> advances past step 1 to profileCard
        vi.mocked(marketService.getSyncOverviewStatus).mockResolvedValueOnce({
            connectedCount: 1,
            pendingCount: 0,
            failingCount: 0,
            friendSyncs: 0,
            publicSyncs: 1,
            hasOwnSync: false,
            lastSyncAt: 1700000000,
        });
        const connected = render(<Dashboard />);
        await screen.findByTestId('first-steps-checklist');
        expect(screen.queryByTestId('checklist-step-sync')).not.toBeInTheDocument();
        expect(screen.getByTestId('checklist-step-profileCard')).toBeInTheDocument();
        connected.unmount();

        // Pending or failing with connectedCount === 0 -> routes to settings/sync, NOT StarterSyncModal
        const failingCases = [
            { connectedCount: 0, pendingCount: 1, failingCount: 0 },
            { connectedCount: 0, pendingCount: 0, failingCount: 1 },
        ];
        for (const syncCase of failingCases) {
            mockNavigate.mockClear();
            vi.mocked(marketService.getSyncOverviewStatus).mockResolvedValueOnce({
                ...syncCase,
                friendSyncs: 0,
                publicSyncs: 0,
                hasOwnSync: false,
                lastSyncAt: null,
            });

            const { unmount } = render(<Dashboard />);
            const syncStep = await screen.findByTestId('checklist-step-sync');
            fireEvent.click(syncStep);
            expect(mockNavigate).toHaveBeenCalledWith({ view: 'settings', initialSection: 'sync' });
            expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
            unmount();
        }
    });

    it('keeps newer SYNC_STATUS_UPDATED_EVENT syncOverview when an older in-flight fetchData resolves afterwards', async () => {
        let resolveSlowBalances!: (val: AggregatedBalance[]) => void;
        vi.mocked(voucherService.getTotalBalanceByCurrency).mockImplementationOnce(
            () =>
                new Promise((resolve) => {
                    resolveSlowBalances = resolve;
                }),
        );
        vi.mocked(marketService.getSyncOverviewStatus)
            // Initial fetchData resolves quickly with stale connectedCount: 0 while balances is still in flight
            .mockResolvedValueOnce({
                connectedCount: 0,
                pendingCount: 0,
                failingCount: 0,
                friendSyncs: 0,
                publicSyncs: 0,
                hasOwnSync: false,
                lastSyncAt: null,
            })
            // Live SYNC_STATUS_UPDATED_EVENT arrives with connectedCount: 1 before fetchData settles
            .mockResolvedValueOnce({
                connectedCount: 1,
                pendingCount: 0,
                failingCount: 0,
                friendSyncs: 0,
                publicSyncs: 1,
                hasOwnSync: false,
                lastSyncAt: 1700000100,
            });

        render(<Dashboard />);

        // Trigger the newer sync event while initial fetchData is still blocked on balances
        await waitFor(() => {
            expect(marketService.getSyncOverviewStatus).toHaveBeenCalledTimes(1);
        });
        window.dispatchEvent(new Event('humoco:sync-status-updated'));
        await waitFor(() => {
            expect(marketService.getSyncOverviewStatus).toHaveBeenCalledTimes(2);
        });

        // Now settle the older in-flight fetchData — it must NOT overwrite syncOverview back to 0
        resolveSlowBalances(mockBalances);

        await screen.findByTestId('first-steps-checklist');
        expect(screen.queryByTestId('checklist-step-sync')).not.toBeInTheDocument();
        expect(screen.getByTestId('checklist-step-profileCard')).toBeInTheDocument();
    });

    it('renders calm deprecating sync banner only when soleDeprecatingSunsetAt is set', async () => {
        const sunsetTs = 1_820_000_000;
        vi.mocked(marketService.getSyncOverviewStatus).mockResolvedValueOnce({
            connectedCount: 1,
            pendingCount: 0,
            failingCount: 0,
            friendSyncs: 0,
            publicSyncs: 1,
            hasOwnSync: false,
            lastSyncAt: 1700000100,
            soleDeprecatingSunsetAt: sunsetTs,
        });

        const first = render(<Dashboard />);
        const banner = await screen.findByTestId('dashboard-sole-deprecating-sync-banner');
        expect(banner).toHaveTextContent('Dein Online-Postfach läuft aus');
        expect(banner).toHaveTextContent('dashboard.soleDeprecatingSyncDesc');
        fireEvent.click(screen.getByTestId('dashboard-sole-deprecating-sync-btn'));
        expect(mockNavigate).toHaveBeenCalledWith({ view: 'settings', initialSection: 'sync' });
        first.unmount();

        vi.mocked(marketService.getSyncOverviewStatus).mockResolvedValueOnce({
            connectedCount: 1,
            pendingCount: 0,
            failingCount: 0,
            friendSyncs: 0,
            publicSyncs: 1,
            hasOwnSync: false,
            lastSyncAt: 1700000100,
            soleDeprecatingSunsetAt: null,
        });
        render(<Dashboard />);
        await screen.findByTestId('first-steps-checklist');
        expect(screen.queryByTestId('dashboard-sole-deprecating-sync-banner')).not.toBeInTheDocument();
    });

    it('renders multi-voucher payments once with aggregated total, relative time, and deep-expands history on click', async () => {
        const now = Date.now();
        const sentIso = new Date(now - 5 * 60_000).toISOString();
        const createdIso = new Date(now - 2 * 60 * 60_000).toISOString();
        vi.mocked(transferService.getHistory).mockResolvedValueOnce([
            {
                id: 'tx-multi-80',
                direction: 'sent',
                recipientId: 'did:key:bob',
                timestamp: sentIso,
                summableAmounts: { Taler: '80' },
                countableItems: {},
                involvedVouchers: ['v-50', 'v-30'],
                notes: 'Miete',
            },
        ]);
        vi.mocked(transferService.getEventHistory).mockResolvedValueOnce([
            {
                eventId: 'ev-s50',
                localInstanceId: 'v-50',
                voucherId: 'v-50',
                timestamp: sentIso,
                eventType: 'transferSent',
                bffData: { displayCurrency: 'Taler', amount: '50', isTestVoucher: false, counterpartyId: 'did:key:bob', counterpartyName: 'Bob' },
            },
            {
                eventId: 'ev-s30',
                localInstanceId: 'v-30',
                voucherId: 'v-30',
                timestamp: sentIso,
                eventType: 'transferSent',
                bffData: { displayCurrency: 'Taler', amount: '30', isTestVoucher: false, counterpartyId: 'did:key:bob', counterpartyName: 'Bob' },
            },
            {
                eventId: 'ev-create-1',
                localInstanceId: 'v-new',
                voucherId: 'v-new',
                timestamp: createdIso,
                eventType: 'voucherCreated',
                bffData: { displayCurrency: 'Taler', amount: '20', isTestVoucher: false },
            },
        ]);

        render(<Dashboard />);

        const txCard = await screen.findByTestId('recent-activity-tx-tx-multi-80');
        expect(txCard).toHaveTextContent(/-80[.,]00 Taler/);
        expect(txCard).toHaveTextContent('dashboard.timeMinutesAgo');
        expect(txCard).toHaveTextContent('Miete');
        expect(screen.queryByTestId('recent-activity-ev-ev-s50')).not.toBeInTheDocument();
        expect(screen.queryByTestId('recent-activity-ev-ev-s30')).not.toBeInTheDocument();

        const createdCard = screen.getByTestId('recent-activity-ev-ev-create-1');
        expect(createdCard).toHaveTextContent('dashboard.eventVoucherCreated');

        fireEvent.click(txCard);
        expect(mockNavigate).toHaveBeenCalledWith({
            view: 'transaction_history',
            initialExpandedId: 'tx-multi-80',
        });

        fireEvent.click(createdCard);
        expect(mockNavigate).toHaveBeenCalledWith({
            view: 'voucher_details',
            voucherId: 'v-new',
            previousView: { view: 'logged_in' },
        });
    });

    it('refreshes relative timestamp clock when a live payment arrives while Dashboard stays mounted', async () => {
        const baseNow = new Date(2026, 11, 18, 12, 0, 0).getTime();
        const dateNowSpy = vi.spyOn(Date, 'now').mockReturnValue(baseNow);
        try {
            vi.mocked(transferService.getHistory).mockResolvedValueOnce([]);
            render(<Dashboard />);
            await screen.findByTestId('first-steps-checklist');

            // 10 minutes later, a live payment arrives via POST_INBOX_UPDATED
            const liveNow = baseNow + 10 * 60_000;
            dateNowSpy.mockReturnValue(liveNow);
            vi.mocked(transferService.getHistory).mockResolvedValueOnce([
                {
                    id: 'tx-live-1',
                    direction: 'received',
                    senderId: 'did:key:alice',
                    timestamp: new Date(liveNow - 5_000).toISOString(),
                    summableAmounts: { Taler: '15' },
                    countableItems: {},
                    involvedVouchers: ['v-live-1'],
                },
            ]);
            window.dispatchEvent(new Event('humoco:post-inbox-updated'));

            const txCard = await screen.findByTestId('recent-activity-tx-tx-live-1');
            expect(txCard).toHaveTextContent('dashboard.timeJustNow');
            expect(txCard).not.toHaveTextContent('dashboard.timeTodayAt');
        } finally {
            dateNowSpy.mockRestore();
        }
    });

    it('PLAN-10 Option 2.1: shows calm Postbox tip for fresh manual backup and warning once unsaved changes exist', async () => {
        const { backupService } = await import('../../../services/backupService');
        vi.mocked(recoveryService.getRecoveryProtectionStatus).mockResolvedValue({
            hasVoucher: true,
            confirmedGuardiansCount: 0,
            requiredThreshold: 0,
            guardians: [],
            emergencySheetConfirmedAt: Math.floor(Date.now() / 1000),
            hasIdentityRecovery: true,
            syncBackupCount: 0,
            hasSyncBackup: false,
            hasLocalBackup: false,
            hasVoucherBackup: false,
            guardianWards: [],
            rehearsalDue: false,
        });
        const statusSpy = vi.spyOn(backupService, 'getBackupStatus').mockResolvedValue({
            status: 'ok',
            backupMode: 'manualOnly',
            hasUnsavedChanges: false,
            lastBackupAt: new Date().toISOString(),
            backupDirty: false,
            syncFolder: null,
            changedBlobs: null,
            syncBackupEnabled: false,
            lastSyncBackupAt: null,
            hasAuthorizedSyncBackupTarget: false,
        });
        try {
            const first = render(<Dashboard />);
            expect(await screen.findByTestId('manual-backup-postbox-tip-banner')).toBeInTheDocument();
            expect(screen.queryByTestId('protection-warning-banner')).not.toBeInTheDocument();
            first.unmount();

            statusSpy.mockResolvedValue({
                status: 'pending',
                backupMode: 'manualOnly',
                hasUnsavedChanges: true,
                lastBackupAt: new Date().toISOString(),
                backupDirty: true,
                syncFolder: null,
                changedBlobs: null,
                syncBackupEnabled: false,
                lastSyncBackupAt: null,
                hasAuthorizedSyncBackupTarget: false,
            });
            render(<Dashboard />);
            expect(await screen.findByTestId('protection-warning-banner')).toBeInTheDocument();
        } finally {
            statusSpy.mockRestore();
        }
    });

    it('renders compact protection badges in ActiveVouchersDisclosure for online, offline, and notary vouchers, and hides them on test vouchers', () => {
        const makeRow = (id: string, overrides: Partial<VoucherSummary>): VoucherSummary => ({
            localInstanceId: id,
            status: 'active',
            validUntil: '2028-01-01T00:00:00Z',
            creatorId: 'did:key:zAlice',
            description: '',
            currentAmount: '10',
            unit: 'Taler',
            rawStandardName: 'FreeTaler',
            voucherStandardUuid: 'std-1',
            transactionCount: 0,
            signaturesCount: 0,
            hasCollateral: false,
            isTestVoucher: false,
            displayCurrency: 'Taler',
            displayStandardName: 'FreeTaler',
            allowPartialTransfers: true,
            ...overrides,
        });

        render(
            <UiModeProvider initialMode="simple">
                <ActiveVouchersDisclosure
                    activeVouchers={[
                        makeRow('v-on', { hasLayer2Anchor: true, l2BackendKind: 'sync_lock' }),
                        makeRow('v-off', { hasLayer2Anchor: false, l2BackendKind: 'none' }),
                        makeRow('v-hmnn', { hasLayer2Anchor: true, l2BackendKind: 'hmnn' }),
                        makeRow('v-test', { isTestVoucher: true, hasLayer2Anchor: false, l2BackendKind: 'none' }),
                        makeRow('v-expired', {
                            isTestVoucher: true,
                            hasLayer2Anchor: true,
                            l2BackendKind: 'sync_lock',
                            pastL2Retention: true,
                        }),
                    ]}
                    resolveIdentity={() => 'Alice'}
                    onNavigate={mockNavigate}
                />
            </UiModeProvider>,
        );

        fireEvent.click(screen.getByTestId('dashboard-vouchers-toggle'));
        const rows = screen.getAllByTestId('dashboard-voucher-row');
        expect(rows).toHaveLength(5);
        expect(rows[0].querySelector('[data-testid="dashboard-voucher-protection-badge"]')).toHaveAttribute(
            'data-protection-kind',
            'online_postbox',
        );
        expect(rows[1].querySelector('[data-testid="dashboard-voucher-protection-badge"]')).toHaveAttribute(
            'data-protection-kind',
            'offline_only',
        );
        expect(rows[2].querySelector('[data-testid="dashboard-voucher-protection-badge"]')).toHaveAttribute(
            'data-protection-kind',
            'notary_cell',
        );
        expect(rows[3].querySelector('[data-testid="dashboard-voucher-protection-badge"]')).toHaveAttribute(
            'data-protection-kind',
            'offline_only',
        );
        expect(rows[4].querySelector('[data-testid="dashboard-voucher-protection-badge"]')).toHaveAttribute(
            'data-protection-kind',
            'protection_expired',
        );
    });
});
