import { render, screen, waitFor, fireEvent } from '@testing-library/react';
import { describe, it, expect, beforeEach, vi } from 'vitest';
import { StatusChip } from '../StatusChip';
import { backupService } from '../../../services/backupService';
import { marketService } from '../../../services/marketService';
import { integrityService } from '../../../services/integrityService';
import { settingsService } from '../../../services/settingsService';
import type { AppConfigDto } from '../../../types';

vi.mock('../../../services/backupService');
vi.mock('../../../services/marketService');
vi.mock('../../../services/integrityService');
vi.mock('../../../services/settingsService');
vi.mock('../../../services/postService', () => ({
    postService: { syncPostChannels: vi.fn().mockResolvedValue(undefined) },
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
vi.mock('react-i18next', () => ({
    useTranslation: () => ({
        t: (key: string, defaultOrOpts?: string) =>
            typeof defaultOrOpts === 'string' ? defaultOrOpts : key,
    }),
}));

describe('StatusChip cloud backup error and outdated states', () => {
    beforeEach(() => {
        vi.clearAllMocks();
        vi.mocked(integrityService.getDoubleSpendConflicts).mockResolvedValue([]);
        vi.mocked(marketService.getSyncOverviewStatus).mockResolvedValue({
            connectedCount: 1,
            pendingCount: 0,
            failingCount: 0,
            friendSyncs: 1,
            publicSyncs: 0,
            hasOwnSync: false,
            lastSyncAt: Math.floor(Date.now() / 1000),
        });
        const cfg: AppConfigDto = {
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
                syncBackupEnabled: true,
                backupSyncFolder: null,
                backupProtectionMode: 'mnemonic_only',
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
        vi.mocked(settingsService.getConfig).mockResolvedValue(cfg);
    });

    it('surfaces payloadTooLarge as critical in StatusChip popover', async () => {
        vi.mocked(backupService.getBackupStatus).mockResolvedValue({
            status: 'error',
            backupMode: 'onlinePostbox',
            hasUnsavedChanges: true,
            backupDirty: true,
            syncBackupEnabled: true,
            hasAuthorizedSyncBackupTarget: true,
            lastSyncErrorCode: 'error.backup.payloadTooLarge',
        });

        render(<StatusChip />);
        await waitFor(() => {
            expect(screen.getByText('Handlung nötig')).toBeInTheDocument();
        });
        fireEvent.click(screen.getByTestId('status-chip-button'));
        expect(
            screen.getByText('Online-Sicherung ist zu groß für das aktuelle Postfach-Limit.'),
        ).toBeInTheDocument();
    });

    it('surfaces outdated onlinePostbox backup instead of generic pending message', async () => {
        vi.mocked(backupService.getBackupStatus).mockResolvedValue({
            status: 'outdated',
            backupMode: 'onlinePostbox',
            hasUnsavedChanges: true,
            backupDirty: true,
            syncBackupEnabled: true,
            hasAuthorizedSyncBackupTarget: true,
            lastSyncErrorCode: null,
        });

        render(<StatusChip />);
        await waitFor(() => {
            expect(screen.queryByText('Alles in Ordnung')).not.toBeInTheDocument();
        });
        fireEvent.click(screen.getByTestId('status-chip-button'));
        expect(
            screen.getByText('Online-Sicherung ist seit über 14 Tagen nicht aktualisiert worden.'),
        ).toBeInTheDocument();
    });
});
