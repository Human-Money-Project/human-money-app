import { render, screen, waitFor, fireEvent } from '@testing-library/react';
import { describe, it, expect, beforeEach, vi } from 'vitest';
import { BackupSettingsCard } from '../BackupSettingsCard';
import { UiModeProvider } from '../../../context/UiModeContext';
import { backupService } from '../../../services/backupService';
import { AppConfigDto } from '../../../types';

vi.mock('react-i18next', async () => {
    const fs = await import('node:fs');
    const path = await import('node:path');
    const proc = await import('node:process');
    const dePath = path.resolve(proc.cwd(), 'src/locales/de.json');
    const deTranslations = JSON.parse(fs.readFileSync(dePath, 'utf-8')) as Record<string, string>;

    return {
        useTranslation: () => ({
            t: (key: string, fallbackOrOpts?: string | Record<string, unknown>) =>
                deTranslations[key] ?? (typeof fallbackOrOpts === 'string' ? fallbackOrOpts : key),
            i18n: { language: 'de', changeLanguage: vi.fn() },
            ready: true,
        }),
    };
});

vi.mock('@tauri-apps/plugin-dialog', () => ({ save: vi.fn(), open: vi.fn() }));
vi.mock('@tauri-apps/plugin-fs', () => ({ writeFile: vi.fn(), readFile: vi.fn() }));
vi.mock('../../../services/backupService', () => ({
    backupService: {
        exportBackupFile: vi.fn(),
        markBackupExported: vi.fn().mockResolvedValue(undefined),
        syncBackupFolder: vi.fn(),
        syncBackup: vi.fn(),
        getBackupStatus: vi.fn(),
    },
}));
vi.mock('../../../services/settingsService', () => ({
    settingsService: {
        getConfig: vi.fn(),
        patchSecurityPolicy: vi.fn(),
    },
}));
vi.mock('../../../services/recoveryService', () => ({
    recoveryService: {
        getRecoveryProtectionStatus: vi.fn().mockResolvedValue({
            syncBackupCount: 2,
            hasEmergencyKit: false,
            hasGuardians: false,
        }),
    },
}));
vi.mock('../../../context/SessionContext', () => ({
    useSession: () => ({
        protectAction: vi.fn(async (cb: (pw: string | null) => Promise<unknown>) => cb('pw')),
        notifyLogout: vi.fn(),
    }),
    useOptionalSession: () => null,
}));
vi.mock('../../../context/NavigationContext', () => ({
    useOptionalNavigation: () => ({ navigate: vi.fn() }),
}));
vi.mock('../../../services/profileService', () => ({
    profileService: { logout: vi.fn().mockResolvedValue(undefined) },
}));
vi.mock('../../../utils/log', () => ({
    logger: { info: vi.fn(), error: vi.fn(), warn: vi.fn(), debug: vi.fn() },
}));

const makeConfig = (): AppConfigDto => ({
    uiPreferences: {
        uiMode: 'expert',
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
        marketSelectedSyncs: [
            {
                writeUrl: 'https://pb1.example/sync',
                readUrl: 'https://pb1.example/d',
                dropPub: '11'.repeat(32),
                status: 'active',
            },
        ],
        publicSyncs: [],
    },
    lifecycle: {
        pendingRestoreL2Reconciliation: false,
        backupDirty: true,
        lastBackupAt: null,
        lastSyncBackupAt: '2026-01-01T00:00:00Z',
    },
});

describe('BackupSettingsCard cloud error and outdated status', () => {
    beforeEach(() => {
        vi.clearAllMocks();
    });

    it('renders non-green error row and payload-too-large banner on error.backup.payloadTooLarge', async () => {
        vi.mocked(backupService.getBackupStatus).mockResolvedValue({
            status: 'error',
            backupMode: 'onlinePostbox',
            hasUnsavedChanges: true,
            lastBackupAt: null,
            backupDirty: true,
            syncFolder: null,
            changedBlobs: null,
            syncBackupEnabled: true,
            lastSyncBackupAt: '2026-01-01T00:00:00Z',
            hasAuthorizedSyncBackupTarget: true,
            lastSyncErrorCode: 'error.backup.payloadTooLarge',
        });

        render(
            <UiModeProvider initialMode="expert">
                <BackupSettingsCard config={makeConfig()} />
            </UiModeProvider>,
        );
        fireEvent.click(screen.getByTestId('backup-more-options-toggle'));

        await waitFor(() => {
            expect(screen.getByTestId('sync-backup-error-banner')).toBeInTheDocument();
        });
        const row = screen.getByTestId('sync-backup-status-row');
        expect(row.className).toContain('rose');
        expect(row).toHaveTextContent('Sicherung fehlgeschlagen');
        expect(screen.getByTestId('sync-backup-error-banner')).toHaveTextContent(
            'Online-Sicherung ist zu groß für das aktuelle Postfach-Limit.',
        );
    });

    it('renders amber outdated row when onlinePostbox backup is older than 14 days', async () => {
        vi.mocked(backupService.getBackupStatus).mockResolvedValue({
            status: 'outdated',
            backupMode: 'onlinePostbox',
            hasUnsavedChanges: true,
            lastBackupAt: null,
            backupDirty: true,
            syncFolder: null,
            changedBlobs: null,
            syncBackupEnabled: true,
            lastSyncBackupAt: '2020-01-01T00:00:00Z',
            hasAuthorizedSyncBackupTarget: true,
            lastSyncErrorCode: null,
        });

        render(
            <UiModeProvider initialMode="expert">
                <BackupSettingsCard config={makeConfig()} />
            </UiModeProvider>,
        );
        fireEvent.click(screen.getByTestId('backup-more-options-toggle'));

        await waitFor(() => {
            const row = screen.getByTestId('sync-backup-status-row');
            expect(row.className).toContain('amber');
            expect(row).toHaveTextContent('Sicherung veraltet');
        });
        expect(screen.queryByTestId('sync-backup-error-banner')).not.toBeInTheDocument();
    });
});
