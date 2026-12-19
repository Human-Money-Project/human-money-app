import { render, screen, fireEvent, waitFor, act } from '@testing-library/react';
import { describe, it, expect, beforeEach, vi } from 'vitest';
import { StatusChip } from '../StatusChip';
import { backupService } from '../../../services/backupService';
import { marketService } from '../../../services/marketService';
import { integrityService } from '../../../services/integrityService';
import { settingsService } from '../../../services/settingsService';
import { notifySyncConnectStatus } from '../../../utils/syncEvents';

vi.mock('../../../services/backupService');
vi.mock('../../../services/marketService');
vi.mock('../../../services/integrityService');
vi.mock('../../../services/postService', () => ({
    postService: {
        syncPostChannels: vi.fn().mockResolvedValue(undefined),
    },
}));

vi.mock('../../../context/NavigationContext', () => ({
    useNavigation: () => ({
        navigateToSettingsSection: vi.fn(),
        navigate: vi.fn(),
        appState: { view: 'logged_in' },
    }),
}));

vi.mock('../../../context/SessionContext', () => ({
    useSession: () => ({
        isAuthenticated: true,
        hasCachedSession: true,
        triggerSecurityLockdown: vi.fn(),
    }),
}));

describe('StatusChip background sync connect', () => {
    beforeEach(() => {
        vi.clearAllMocks();
        vi.mocked(backupService.getBackupStatus).mockResolvedValue({
            status: 'synced',
            lastBackupAt: new Date().toISOString(),
            backupDirty: false,
            syncFolder: '/path/backup',
            changedBlobs: 0,
            syncBackupEnabled: false,
            lastSyncBackupAt: null,
            hasAuthorizedSyncBackupTarget: false,
        });
        vi.mocked(marketService.getSyncOverviewStatus).mockResolvedValue({
            connectedCount: 0,
            pendingCount: 0,
            friendSyncs: 0,
            publicSyncs: 0,
            hasOwnSync: false,
            lastSyncAt: null,
            pendingAuthCount: 0,
            failingCount: 0,
        });
        vi.mocked(marketService.getSyncConnectStatus).mockResolvedValue({
            jobId: 0,
            phase: 'idle',
            attempt: 0,
            total: 0,
            highLoadFallback: false,
            isStarterSync: false,
        });
        vi.mocked(marketService.cancelSyncConnect).mockResolvedValue(undefined);
        vi.mocked(integrityService.getDoubleSpendConflicts).mockResolvedValue([]);
        vi.spyOn(settingsService, 'getConfig').mockResolvedValue({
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
                sessionTimeoutSeconds: 300,
                privacyDefault: 'public',
                devModeUnlocked: false,
                autoBackupEnabled: true,
                syncBackupEnabled: false,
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
        });
    });

    it('shows background spinner and cancel button while PoW connect is active, and hides on terminal status', async () => {
        render(<StatusChip />);

        await waitFor(() => {
            expect(marketService.getSyncConnectStatus).toHaveBeenCalledTimes(1);
        });

        act(() => {
            notifySyncConnectStatus({
                jobId: 7,
                phase: 'solving_pow',
                serverHost: 'slow.example.org',
                difficultyBits: 25,
                attempt: 1,
                total: 1,
                highLoadFallback: true,
                isStarterSync: true,
            });
        });

        expect(await screen.findByTestId('status-chip-sync-connect-spinner')).toBeInTheDocument();

        fireEvent.click(screen.getByTestId('status-chip-button'));
        const cancelBtn = await screen.findByTestId('status-chip-cancel-connect-btn');
        fireEvent.click(cancelBtn);

        await waitFor(() => {
            expect(marketService.cancelSyncConnect).toHaveBeenCalledTimes(1);
        });

        act(() => {
            notifySyncConnectStatus({
                jobId: 7,
                phase: 'succeeded',
                serverHost: 'slow.example.org',
                attempt: 1,
                total: 1,
                highLoadFallback: true,
                isStarterSync: true,
            });
        });

        await waitFor(() => {
            expect(screen.queryByTestId('status-chip-sync-connect-spinner')).not.toBeInTheDocument();
        });
    });
});
