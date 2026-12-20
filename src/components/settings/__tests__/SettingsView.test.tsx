import { render, screen, waitFor, fireEvent, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, it, expect, beforeEach, vi, Mock } from 'vitest';
import { SettingsView } from '../SettingsView';
import { UiModeProvider } from '../../../context/UiModeContext';
import { settingsService } from '../../../services/settingsService';
import { recoveryService } from '../../../services/recoveryService';
import { authService } from '../../../services/authService';
import { profileService } from '../../../services/profileService';
import { marketService } from '../../../services/marketService';
import { writeText as tauriWriteText } from '@tauri-apps/plugin-clipboard-manager';
import { AppConfigDto, FrontendMyMarketProfile, RecoveryProtectionStatusDto, UiMode } from '../../../types';

const { mockChangeLanguage, mockNavigate } = vi.hoisted(() => ({
  mockChangeLanguage: vi.fn(),
  mockNavigate: vi.fn(),
}));

let mockAppState: { view: string; initialSection?: string } = { view: 'settings' };

vi.mock('../../../context/NavigationContext', () => ({
  useNavigation: () => ({
    appState: mockAppState,
    navigate: mockNavigate,
    navigateToSettingsSection: vi.fn(),
    goBack: vi.fn(),
    isSidebarOpen: false,
    setSidebarOpen: vi.fn(),
    appVersion: '0.3.0',
    checkProfile: vi.fn(),
  }),
  useOptionalNavigation: () => ({
    appState: mockAppState,
    navigate: mockNavigate,
    navigateToSettingsSection: vi.fn(),
    goBack: vi.fn(),
    isSidebarOpen: false,
    setSidebarOpen: vi.fn(),
    appVersion: '0.3.0',
    checkProfile: vi.fn(),
  }),
}));

vi.mock('react-i18next', async () => {
  const enMod = await import('../../../locales/en.json');
  const enTranslations = enMod.default as Record<string, string>;

  const stableT = (key: string, defaultOrOptions?: string | Record<string, unknown>, maybeOptions?: Record<string, unknown>) => {
    const options = typeof defaultOrOptions === 'object' && defaultOrOptions !== null ? defaultOrOptions : maybeOptions;
    let val = enTranslations[key] || (typeof defaultOrOptions === 'string' ? defaultOrOptions : key);
    if (options && typeof options === 'object') {
      for (const [k, v] of Object.entries(options)) {
        val = val.replace(new RegExp(`\\{\\{\\s*${k}\\s*\\}\\}`, 'g'), String(v));
      }
    }
    return val;
  };

  return {
    useTranslation: () => ({
      t: stableT,
      i18n: { language: 'en', changeLanguage: mockChangeLanguage },
      ready: true,
    }),
  };
});

// Mock dependencies
vi.mock('../../../services/settingsService', () => ({
  settingsService: {
    getConfig: vi.fn(),
    patchUiPreferences: vi.fn(),
    patchSecurityPolicy: vi.fn(),
    getLockProtectionOverview: vi.fn().mockResolvedValue({
      status: 'none',
      readyTrustedCount: 0,
      servers: [],
      hasOfflineCachedAnchor: false,
      unresolvedIntentsCount: 0,
      pendingRestoreReconciliation: false,
    }),
    setLockServerTrust: vi.fn(),
    refreshLockServers: vi.fn(),
    prewarmL2Checkout: vi.fn().mockResolvedValue(undefined),
    getReachPreset: vi.fn().mockResolvedValue({
      ownListMaxHops: 2,
      cardMaxHops: 2,
      shareMinLevel: 1,
      mediaAutoLoadMaxHops: 2,
      wotShareViaSync: true,
    }),
    getStorageUsageSummary: vi.fn().mockResolvedValue({
      sealedBytes: 2048,
      sealedFileCount: 10,
      deviceStateBytes: 512,
      cacheBytes: 4096,
      cacheFileCount: 3,
    }),
    clearLocalCache: vi.fn().mockResolvedValue(3),
  },
}));

vi.mock('../../../services/recoveryService', () => ({
  recoveryService: {
    getRecoveryProtectionStatus: vi.fn().mockResolvedValue(null),
  },
}));

vi.mock('../../../services/authService', () => ({
  authService: {
    getLocalInstanceId: vi.fn(),
    listProfiles: vi.fn(),
    deleteProfile: vi.fn(),
    getProfilePinStatus: vi.fn().mockResolvedValue({ enabled: false, scope: 'dailyPay' }),
  },
}));

vi.mock('../../../services/profileService', () => ({
  profileService: {
    getUserId: vi.fn(),
  },
}));

vi.mock('../../../services/marketService', () => ({
  marketService: {
    discoverAvailableSyncs: vi.fn().mockResolvedValue([]),
    getSyncAdminStatus: vi.fn().mockResolvedValue(null),
    probePublicSync: vi.fn(),
    savePublicSync: vi.fn(),
    probeContactSyncs: vi.fn().mockResolvedValue([]),
    prepareSyncSetup: vi.fn(),
    setCardMaxHops: vi.fn().mockResolvedValue(2),
    getMyMarketProfile: vi.fn().mockResolvedValue({
      profile: { id: 'did:key:z6MkTest', firstName: 'Alice', lastName: 'Original' },
      visibility: {
        name: 'everyone',
        organization: 'contacts',
        community: 'everyone',
        city: 'everyone',
        street: 'contacts',
        email: 'contacts',
        phone: 'contacts',
        coordinates: 'everyone',
        gender: 'nobody',
        url: 'contacts',
        picture: 'everyone',
      },
      skills: [],
      maxHops: 2,
      validityYears: 2,
      allowInquiries: true,
      published: true,
      qrIsPartial: false,
      ads: [],
    }),
    saveMyMarketProfile: vi.fn().mockImplementation(async (req) => ({
      ...req,
      qrIsPartial: false,
      ads: [],
    })),
  },
}));

vi.mock('../../../services/backupService', () => ({
  backupService: {
    getBackupStatus: vi.fn().mockResolvedValue({
      status: 'ok',
      lastBackupAt: null,
      backupDirty: false,
      syncFolder: null,
      changedBlobs: 0,
      syncBackupEnabled: true,
      lastSyncBackupAt: null,
      hasAuthorizedSyncBackupTarget: true,
    }),
    exportBackupFile: vi.fn(),
    markBackupExported: vi.fn(),
    syncBackupFolder: vi.fn(),
  },
}));

const mockProtectAction = vi.fn((callback: (pwd: string | null) => Promise<unknown>) =>
  callback('test-password'),
);
const mockLockSession = vi.fn().mockResolvedValue(undefined);
const mockRefreshSessionStatus = vi.fn().mockResolvedValue(undefined);

vi.mock('../../../context/SessionContext', () => ({
  useSession: vi.fn(() => ({
    protectAction: mockProtectAction,
    lockSession: mockLockSession,
    refreshSessionStatus: mockRefreshSessionStatus,
    accessMode: 'full',
    profileName: 'Alice',
    folderName: 'alice-folder',
    notifyLogout: vi.fn(),
    clearLocks: vi.fn(),
  })),
  useOptionalSession: vi.fn(() => ({
    protectAction: mockProtectAction,
    lockSession: mockLockSession,
    refreshSessionStatus: mockRefreshSessionStatus,
    accessMode: 'full',
    profileName: 'Alice',
    folderName: 'alice-folder',
    notifyLogout: vi.fn(),
    clearLocks: vi.fn(),
  })),
}));

vi.mock('../../standards/StandardsManager', () => ({
  StandardsManager: () => <div data-testid="standards-manager-mock">Standards Manager Mock</div>,
}));

vi.mock('../../../utils/log', () => ({
  logger: {
    info: vi.fn(),
    error: vi.fn(),
  },
}));

describe('SettingsView Component', () => {
  const createMockConfig = (): AppConfigDto => ({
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
  });

  const mockOnBack = vi.fn();
  let currentConfig: AppConfigDto;

  const renderSettingsView = (initialMode: UiMode = 'expert') =>
    render(
      <UiModeProvider initialMode={initialMode}>
        <SettingsView onBack={mockOnBack} />
      </UiModeProvider>
    );

  beforeEach(() => {
    vi.clearAllMocks();
    mockChangeLanguage.mockClear();
    mockNavigate.mockClear();
    mockAppState = { view: 'settings' };
    localStorage.clear();
    currentConfig = createMockConfig();

    (settingsService.getConfig as Mock).mockImplementation(async () => ({
      uiPreferences: { ...currentConfig.uiPreferences },
      securityPolicy: { ...currentConfig.securityPolicy },
      lifecycle: { ...currentConfig.lifecycle },
    }));
    (settingsService.patchUiPreferences as Mock).mockImplementation(
      async (patch: Partial<AppConfigDto['uiPreferences']>) => {
        currentConfig = {
          ...currentConfig,
          uiPreferences: { ...currentConfig.uiPreferences, ...patch },
        };
        return currentConfig.uiPreferences;
      },
    );
    (settingsService.patchSecurityPolicy as Mock).mockImplementation(
      async (patch: Partial<AppConfigDto['securityPolicy']>) => {
        currentConfig = {
          ...currentConfig,
          securityPolicy: { ...currentConfig.securityPolicy, ...patch },
        };
        return currentConfig.securityPolicy;
      },
    );
    (authService.getLocalInstanceId as Mock).mockResolvedValue('test-device-id-1234');
    (authService.listProfiles as Mock).mockResolvedValue([
      { folderName: 'alice-folder', profileName: 'Alice', isEncrypted: true },
    ]);
    (authService.deleteProfile as Mock).mockResolvedValue(undefined);
    (authService.getProfilePinStatus as Mock).mockResolvedValue({ enabled: false, scope: 'dailyPay' });
    (profileService.getUserId as Mock).mockResolvedValue('did:key:z6MkuTestUserId');
  });

  it('renders loading state initially', async () => {
    let resolveConfig!: (cfg: AppConfigDto) => void;
    (settingsService.getConfig as Mock).mockImplementationOnce(
      () => new Promise<AppConfigDto>((resolve) => {
        resolveConfig = resolve;
      }),
    );

    renderSettingsView();
    expect(screen.getByText(/Configuring Environment\.\.\./i)).toBeInTheDocument();

    resolveConfig(createMockConfig());
    await waitFor(() => {
      expect(screen.queryByText(/Configuring Environment\.\.\./i)).not.toBeInTheDocument();
    });
  });

  it('renders 4 tabs and starts on Profile tab', async () => {
    renderSettingsView();

    await waitFor(() => {
      expect(screen.queryByText(/Configuring Environment\.\.\./i)).not.toBeInTheDocument();
    });

    expect(screen.getByText('Profile')).toBeInTheDocument();
    expect(screen.getByText('Security & Backup')).toBeInTheDocument();
    expect(screen.getByText('Sync & Visibility')).toBeInTheDocument();
    expect(screen.getByText('Advanced')).toBeInTheDocument();
    
    // Check that unified profile/business card and Privacy are rendered on Profile tab
    expect(screen.getByRole('button', { name: /Edit business card|Visitenkarte bearbeiten/i })).toBeInTheDocument();
    expect(document.getElementById('settings-privacy-section')).toBeInTheDocument();
  });

  it('clicking each of the 4 tabs displays its respective components in symmetric layout', async () => {
    const user = userEvent.setup();
    renderSettingsView();

    await screen.findByText('Profile');
    expect(screen.getByRole('button', { name: /Edit business card|Visitenkarte bearbeiten/i })).toBeInTheDocument();
    expect(document.getElementById('settings-privacy-section')).toBeInTheDocument();

    // 1. Security & Backup tab (Backup + Identity Recovery + App Access + Danger Zone; no Privacy or Storage duplicate)
    const securityTab = screen.getByText('Security & Backup');
    await user.click(securityTab);
    expect(screen.queryByRole('button', { name: /Edit business card|Visitenkarte bearbeiten/i })).not.toBeInTheDocument();
    expect(document.getElementById('settings-backup-section')).toBeInTheDocument();
    expect(document.getElementById('settings-security-section')).toBeInTheDocument();
    expect(document.getElementById('settings-access-section')).toBeInTheDocument();
    expect(document.getElementById('settings-danger-section')).toBeInTheDocument();
    expect(document.getElementById('settings-privacy-section')).not.toBeInTheDocument();
    expect(document.getElementById('settings-storage-section')).not.toBeInTheDocument();

    // 2. Sync & Visibility tab (includes ReachPresetSelector symmetrically with Simple mode)
    const syncTab = screen.getByText('Sync & Visibility');
    await user.click(syncTab);
    expect(document.getElementById('settings-sync-section')).toBeInTheDocument();
    expect(document.getElementById('settings-reach-section')).toBeInTheDocument();
    expect(screen.getByText('Add Postbox')).toBeInTheDocument();
    expect(screen.getByText(/Own Postbox|Eigenes Postfach/i)).toBeInTheDocument();

    // 3. Advanced tab (Network Protection, Standards, Storage & Cache; no host duplicate)
    const advancedTab = screen.getByText('Advanced');
    await user.click(advancedTab);
    expect(document.getElementById('settings-network-section')).toBeInTheDocument();
    expect(document.getElementById('settings-standards-section')).toBeInTheDocument();
    expect(document.getElementById('settings-storage-section')).toBeInTheDocument();
    expect(document.getElementById('settings-host-section')).not.toBeInTheDocument();
    expect(screen.getByText('Network & Online Voucher Protection')).toBeInTheDocument();
  });

  it('switches to Security & Backup tab and displays backup and access options while Privacy lives on Profile tab', async () => {
    const user = userEvent.setup();
    renderSettingsView();

    await screen.findByText('Profile');
    expect(screen.getByText('Interactive')).toBeInTheDocument();
    expect(screen.getByText('Stealth')).toBeInTheDocument();
    expect(screen.getByText('Public')).toBeInTheDocument();

    const securityTab = screen.getByText('Security & Backup');
    await user.click(securityTab);

    expect(document.getElementById('settings-backup-section')).toBeInTheDocument();
    expect(document.getElementById('settings-access-section')).toBeInTheDocument();
  });

  it('allows copying device ID to clipboard in Advanced tab', async () => {
    const user = userEvent.setup();
    renderSettingsView();

    await screen.findByText('Profile');
    const advancedTab = screen.getByText('Advanced');
    await user.click(advancedTab);

    const copyButton = screen.getByRole('button', { name: /^Copy$/i });
    await user.click(copyButton);

    expect(tauriWriteText).toHaveBeenCalledWith('test-device-id-1234');
  });

  it('saves privacy immediately on Profile tab and saves session timeout (including 0 with lockSession) on Security tab', async () => {
    const user = userEvent.setup();
    renderSettingsView();

    await screen.findByText('Profile');
    expect(screen.queryByRole('button', { name: /Save System Changes/i })).not.toBeInTheDocument();

    const stealthRadio = screen.getByLabelText(/Stealth/i);
    await user.click(stealthRadio);

    await waitFor(() => {
      expect(settingsService.patchSecurityPolicy).toHaveBeenCalledWith(
        { privacyDefault: 'stealth' },
        'test-password'
      );
      expect(mockProtectAction).toHaveBeenCalledWith(expect.any(Function), {
        requireFullAccess: true,
      });
    });

    (settingsService.patchSecurityPolicy as Mock).mockClear();

    const securityTab = screen.getByText('Security & Backup');
    await user.click(securityTab);

    // Typing session timeout does NOT save automatically
    const inputs = screen.getAllByRole('spinbutton');
    expect(inputs.length).toBeGreaterThanOrEqual(1);
    fireEvent.change(inputs[0], { target: { value: '15' } });
    expect(settingsService.patchSecurityPolicy).not.toHaveBeenCalled();

    // Clicking explicit save commits sessionTimeoutSeconds with Full access
    const saveTimeoutBtn = screen.getByTestId('save-timeout-button');
    expect(saveTimeoutBtn).not.toBeDisabled();
    await user.click(saveTimeoutBtn);

    await waitFor(() => {
      expect(settingsService.patchSecurityPolicy).toHaveBeenCalledWith(
        { sessionTimeoutSeconds: 900 },
        'test-password'
      );
      expect(mockProtectAction).toHaveBeenLastCalledWith(expect.any(Function), {
        requireFullAccess: true,
      });
    });

    // Saving 0 minutes persists 0 and immediately locks cached session
    fireEvent.change(inputs[0], { target: { value: '0' } });
    await user.click(saveTimeoutBtn);

    await waitFor(() => {
      expect(settingsService.patchSecurityPolicy).toHaveBeenCalledWith(
        { sessionTimeoutSeconds: 0 },
        'test-password'
      );
      expect(mockLockSession).toHaveBeenCalledWith();
    });
  });

  it('displays error message on failed auto-save', async () => {
    const user = userEvent.setup();
    (settingsService.patchSecurityPolicy as Mock).mockRejectedValue(new Error('Save failed'));
    renderSettingsView();

    await screen.findByText('Profile');

    const stealthRadio = screen.getByLabelText(/Stealth/i);
    await user.click(stealthRadio);

    expect(await screen.findByText(/Failed to save settings: Save failed/i)).toBeInTheDocument();
  });

  it('calls onBack prop when back button clicked', async () => {
    const user = userEvent.setup();
    renderSettingsView();

    await screen.findByText('Profile');
    
    // Find back button in PageLayout
    const backButton = screen.getByRole('button', { name: /Back/i });
    await user.click(backButton);

    expect(mockOnBack).toHaveBeenCalled();
  });

  it('renders unclipped select language selector on Profile tab and allows changing language', async () => {
    const user = userEvent.setup();
    const setItemSpy = vi.spyOn(Storage.prototype, 'setItem');
    try {
      renderSettingsView();

      await screen.findByText('Profile');

      expect(screen.getByText('Language')).toBeInTheDocument();
      const langSelect = screen.getByTestId('language-select') as HTMLSelectElement;
      expect(langSelect.value).toBe('en');

      await user.selectOptions(langSelect, 'de');

      expect(mockChangeLanguage).toHaveBeenCalledWith('de');
      expect(setItemSpy).toHaveBeenCalledWith('app_language', 'de');
    } finally {
      setItemSpy.mockRestore();
    }
  });

  it('opens confirmation modal and purges profile in Gefahrenzone', async () => {
    (authService.listProfiles as Mock).mockResolvedValue([
      { folderName: 'alice-folder', profileName: 'Alice', userId: 'did:key:z6MkuTestUserId', isEncrypted: true },
    ]);
    localStorage.setItem('humoco_first_steps_dismissed_did:key:z6MkuTestUserId', 'true');
    localStorage.setItem('humoco_first_steps_dismissed_alice-folder', 'true');
    const user = userEvent.setup();
    renderSettingsView();

    await screen.findByText('Profile');
    const securityTab = screen.getByText('Security & Backup');
    await user.click(securityTab);

    expect(screen.getByText('Danger Zone')).toBeInTheDocument();
    const deleteButton = screen.getByRole('button', { name: /Delete Profile on this Device/i });
    await user.click(deleteButton);

    // Confirmation modal is open; confirm stays disabled until explicit password is entered
    expect(screen.getByText('Delete Profile Permanently?')).toBeInTheDocument();
    expect(screen.getByText(/All local data, vouchers, and settings for this profile will be permanently deleted/i)).toBeInTheDocument();

    const confirmBtn = screen.getByRole('button', { name: /^Delete$/i });
    expect(confirmBtn).toBeDisabled();
    await user.type(screen.getByPlaceholderText(/Enter password/i), 'test-password');
    expect(confirmBtn).not.toBeDisabled();
    await user.click(confirmBtn);

    await waitFor(() => {
      expect(authService.deleteProfile).toHaveBeenCalledWith({
        folderName: 'alice-folder',
        password: 'test-password',
      });
      expect(localStorage.getItem('humoco_first_steps_dismissed_did:key:z6MkuTestUserId')).toBeNull();
      expect(localStorage.getItem('humoco_first_steps_dismissed_alice-folder')).toBeNull();
      expect(mockNavigate).toHaveBeenCalledWith({
        view: 'needs_login',
        notice: 'Profile deleted successfully.',
      });
    });
  });

  it('deep-links to Security & Backup when initialSection is backup', async () => {
    mockAppState = { view: 'settings', initialSection: 'backup' };
    renderSettingsView();

    await waitFor(() => {
      expect(screen.queryByText(/Configuring Environment\.\.\./i)).not.toBeInTheDocument();
    });

    // Should be on Security & Backup tab
    expect(document.getElementById('settings-backup-section')).toBeInTheDocument();
  });

  it('deep-links to Sync Service when initialSection is sync', async () => {
    mockAppState = { view: 'settings', initialSection: 'sync' };
    renderSettingsView();

    await waitFor(() => {
      expect(screen.queryByText(/Configuring Environment\.\.\./i)).not.toBeInTheDocument();
    });

    // Should be on Sync Service tab
    expect(document.getElementById('settings-sync-section')).toBeInTheDocument();
  });

  it('deep-links to Advanced when initialSection is network', async () => {
    mockAppState = { view: 'settings', initialSection: 'network' };
    renderSettingsView();

    await waitFor(() => {
      expect(screen.queryByText(/Configuring Environment\.\.\./i)).not.toBeInTheDocument();
    });

    // Should be on Advanced tab
    expect(document.getElementById('settings-network-section')).toBeInTheDocument();
  });

  it('renders 3 tabs in simple mode (no Advanced tab) with Profile updates, diagnostics link, and matching section order', async () => {
    const user = userEvent.setup();
    renderSettingsView('simple');

    await waitFor(() => {
      expect(screen.queryByText(/Configuring Environment\.\.\./i)).not.toBeInTheDocument();
    });

    const tabs = screen.getAllByRole('tab');
    expect(tabs).toHaveLength(3);
    expect(screen.getByRole('tab', { name: 'Profile' })).toHaveAttribute('aria-selected', 'true');
    expect(screen.getByRole('tab', { name: 'Security & Backup' })).toBeInTheDocument();
    expect(screen.getByRole('tab', { name: 'Sync & Visibility' })).toBeInTheDocument();
    expect(screen.queryByRole('tab', { name: 'Advanced' })).not.toBeInTheDocument();
    expect(screen.queryByTestId('expert-tabs-layout')).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /Save System Changes/i })).not.toBeInTheDocument();

    // Tab 1: Profile (no Privacy, no DID, includes Updates + Diagnostics link)
    expect(document.getElementById('settings-view-section')).toBeInTheDocument();
    expect(document.getElementById('settings-profile-section')).toBeInTheDocument();
    expect(document.getElementById('settings-updates-section')).toBeInTheDocument();
    expect(document.getElementById('settings-privacy-section')).not.toBeInTheDocument();
    expect(document.body.textContent).not.toContain('did:key:');
    await user.click(screen.getByTestId('simple-diagnostics-link'));
    expect(mockNavigate).toHaveBeenCalledWith({ view: 'bug_report' });

    // Tab 2: Security & Backup (Backup + Recovery + App Access + Danger Zone in order)
    await user.click(screen.getByRole('tab', { name: 'Security & Backup' }));
    const backupEl = document.getElementById('settings-backup-section')!;
    const securityEl = document.getElementById('settings-security-section')!;
    const accessEl = document.getElementById('settings-access-section')!;
    const dangerEl = document.getElementById('settings-danger-section')!;
    expect(backupEl).toBeInTheDocument();
    expect(securityEl).toBeInTheDocument();
    expect(accessEl).toBeInTheDocument();
    expect(dangerEl).toBeInTheDocument();
    expect(Boolean(backupEl.compareDocumentPosition(securityEl) & Node.DOCUMENT_POSITION_FOLLOWING)).toBe(true);
    expect(Boolean(securityEl.compareDocumentPosition(accessEl) & Node.DOCUMENT_POSITION_FOLLOWING)).toBe(true);
    expect(Boolean(accessEl.compareDocumentPosition(dangerEl) & Node.DOCUMENT_POSITION_FOLLOWING)).toBe(true);

    // Tab 3: Sync & Visibility (master toggle, collapsed disclosure, reach section)
    await user.click(screen.getByRole('tab', { name: 'Sync & Visibility' }));
    const syncEl = document.getElementById('settings-sync-section')!;
    const reachEl = document.getElementById('settings-reach-section')!;
    expect(syncEl).toBeInTheDocument();
    expect(reachEl).toBeInTheDocument();
    expect(Boolean(syncEl.contains(reachEl))).toBe(true);
    expect(screen.getByTestId('auto-sync-master-toggle')).toBeInTheDocument();
    expect(screen.getByTestId('simple-manage-syncs-toggle')).toHaveAttribute('aria-expanded', 'false');
  });

  it('toggles all 4 sync channels via auto-sync-master-toggle in simple mode', async () => {
    const user = userEvent.setup();
    renderSettingsView('simple');

    await user.click(await screen.findByRole('tab', { name: 'Sync & Visibility' }));
    const masterToggle = await screen.findByTestId('auto-sync-master-toggle');
    expect(masterToggle).toBeChecked();

    await user.click(masterToggle);

    await waitFor(() => {
      expect(settingsService.patchSecurityPolicy).toHaveBeenCalledWith(
        { syncBackupEnabled: false },
        'test-password'
      );
      expect(settingsService.patchUiPreferences).toHaveBeenCalledWith(
        {
          postAcceptFromContacts: false,
          marketSyncEnabled: false,
          wotShareViaSync: false,
        },
        'test-password'
      );
      expect(mockProtectAction).toHaveBeenCalledWith(expect.any(Function), {
        requireFullAccess: true,
      });
    });

    await user.click(screen.getByTestId('auto-sync-master-toggle'));

    await waitFor(() => {
      expect(settingsService.patchSecurityPolicy).toHaveBeenCalledWith(
        { syncBackupEnabled: true },
        'test-password'
      );
      expect(settingsService.patchUiPreferences).toHaveBeenCalledWith(
        {
          postAcceptFromContacts: true,
          marketSyncEnabled: true,
          wotShareViaSync: true,
        },
        'test-password'
      );
    });
  });

  it('H3: requires master password for deleteProfile, skips protectAction, and keeps modal open on wrong password', async () => {
    const user = userEvent.setup();
    (authService.deleteProfile as Mock).mockRejectedValueOnce(new Error('Incorrect password'));
    mockAppState = { view: 'settings', initialSection: 'security' };
    renderSettingsView('simple');

    const deleteButton = await screen.findByRole('button', { name: /Delete Profile on this Device/i });
    await user.click(deleteButton);

    expect(screen.getByText('Delete Profile Permanently?')).toBeInTheDocument();
    const confirmBtn = screen.getByRole('button', { name: /^Delete$/i });
    expect(confirmBtn).toBeDisabled();

    const pwInput = screen.getByPlaceholderText(/Enter password/i);
    await user.type(pwInput, 'wrong-secret');
    expect(confirmBtn).not.toBeDisabled();
    await user.click(confirmBtn);

    await waitFor(() => {
      expect(authService.deleteProfile).toHaveBeenCalledWith({
        folderName: 'alice-folder',
        password: 'wrong-secret',
      });
    });
    expect(mockProtectAction).not.toHaveBeenCalled();
    expect(screen.getByText('Delete Profile Permanently?')).toBeInTheDocument();
    expect(screen.getByText(/Incorrect password/i)).toBeInTheDocument();
  });

  it('IdentityRecoveryCard revoke modal displays revocation warning rather than household setup tip', async () => {
    const user = userEvent.setup();
    const statusWithGuardian: RecoveryProtectionStatusDto = {
      hasVoucher: false,
      confirmedGuardiansCount: 1,
      requiredThreshold: 2,
      guardians: [
        {
          userId: 'did:key:zGuardian1',
          displayName: 'Bob Guardian',
          shareIndex: 1,
          status: { status: 'confirmed', ackedAt: 1700000000 },
          assignedAt: 1700000000,
          lastContactedAt: null,
          isStale90d: false,
          updatedAt: 1700000000,
        },
      ],
      emergencySheetConfirmedAt: null,
      hasIdentityRecovery: true,
      syncBackupCount: 0,
      hasSyncBackup: false,
      hasLocalBackup: false,
      hasVoucherBackup: false,
      guardianWards: [],
      questionIds: [0, 1, 2],
    };
    const spy = vi
      .spyOn(recoveryService, 'getRecoveryProtectionStatus')
      .mockResolvedValue(statusWithGuardian);

    try {
      renderSettingsView('simple');

      await user.click(await screen.findByRole('tab', { name: 'Security & Backup' }));
      expect(await screen.findByTestId('identity-recovery-compact-summary')).toBeInTheDocument();
      const manageBtn = screen.getByTestId('identity-recovery-manage-toggle');
      await user.click(manageBtn);

      const revokeBtn = await screen.findByTitle(/Revoke contacts|Kontakte zurückziehen/i);
      await user.click(revokeBtn);

      expect(
        await screen.findByText(/lose their recovery approval permission|verlieren ihre Freigabe-Berechtigung/i)
      ).toBeInTheDocument();
      expect(
        screen.queryByText(/different households|verschiedenen Haushalten/i)
      ).not.toBeInTheDocument();
    } finally {
      spy.mockRestore();
    }
  });

  it('routes initialSection "reach" directly to the Connection/Sync tab in Expert mode', async () => {
    mockAppState = { view: 'settings', initialSection: 'reach' };
    renderSettingsView('expert');

    await waitFor(() => {
      expect(document.getElementById('settings-reach-section')).toBeInTheDocument();
    });
    const connectionTab = screen.getByRole('tab', { name: /Abgleich & Sichtbarkeit|Sync & Visibility/i });
    expect(connectionTab).toHaveAttribute('aria-selected', 'true');
  });

  it('propagates QuickPIN enabled state to SessionTimeoutControl and keeps guardianWards visible when collapsed', async () => {
    (authService.getProfilePinStatus as Mock).mockResolvedValueOnce({
      enabled: true,
      scope: 'dailyPay',
    });
    const statusWithWards: RecoveryProtectionStatusDto = {
      hasVoucher: false,
      confirmedGuardiansCount: 1,
      requiredThreshold: 2,
      guardians: [
        {
          userId: 'did:key:zGuardian1',
          displayName: 'Bob Guardian',
          shareIndex: 1,
          status: { status: 'confirmed', ackedAt: 1700000000 },
          assignedAt: 1700000000,
          lastContactedAt: null,
          isStale90d: false,
          updatedAt: 1700000000,
        },
      ],
      emergencySheetConfirmedAt: null,
      hasIdentityRecovery: true,
      syncBackupCount: 0,
      hasSyncBackup: false,
      hasLocalBackup: false,
      hasVoucherBackup: false,
      guardianWards: [
        {
          ownerDid: 'did:key:zWardAlice',
          ownerDisplayName: 'Carol Ward',
          thresholdM: 2,
          totalN: 3,
          rotationEpoch: 1,
          updatedAt: 1700000000,
        },
      ],
      questionIds: [0, 1, 2],
    };
    const spy = vi
      .spyOn(recoveryService, 'getRecoveryProtectionStatus')
      .mockResolvedValue(statusWithWards);

    try {
      const user = userEvent.setup();
      renderSettingsView('simple');

      await user.click(await screen.findByRole('tab', { name: 'Security & Backup' }));
      expect(await screen.findByTestId('identity-recovery-compact-summary')).toBeInTheDocument();
      expect(screen.getByText('Carol Ward')).toBeInTheDocument();
      expect(screen.getByTestId('settings-open-guardian-release-btn')).toBeInTheDocument();
      expect(await screen.findByTestId('timeout-chip-0')).toBeInTheDocument();
    } finally {
      spy.mockRestore();
    }
  });

  it('shows card-visibility-status-row (no duplicate marketplace reach selector) alongside WoT reach chain in Settings and updates status live', async () => {
    const getReachSpy = vi
      .spyOn(settingsService, 'getReachPreset')
      .mockResolvedValue({
        ownListMaxHops: 1,
        cardMaxHops: 3,
        shareMinLevel: 1,
        mediaAutoLoadMaxHops: 2,
        wotShareViaSync: true,
      });
    const { wotService } = await import('../../../services/wotService');
    const setWotSpy = vi
      .spyOn(wotService, 'setMaxHops')
      .mockImplementation(async (hops: number) => ({
        ratedContactsCount: 0,
        verifiedHumansCount: 0,
        closeConfidantsCount: 0,
        importedPeerListsCount: 0,
        ownListVersion: 2,
        ownListMaxHops: hops,
      }));

    try {
      const user = userEvent.setup();
      renderSettingsView('simple');

      await user.click(await screen.findByRole('tab', { name: 'Sync & Visibility' }));
      const statusRow = await screen.findByTestId('card-visibility-status-row');
      expect(statusRow).toBeInTheDocument();
      expect(screen.queryByTestId('reach-selector-marketplace')).not.toBeInTheDocument();

      const wotSelector = await screen.findByTestId('reach-selector-wot');
      expect(await within(wotSelector).findByTestId('reach-wot-marketplace-hint')).toBeInTheDocument();

      // WoT reaches Medium -> clears mismatch hint
      getReachSpy.mockResolvedValue({
        ownListMaxHops: 2,
        cardMaxHops: 3,
        shareMinLevel: 1,
        mediaAutoLoadMaxHops: 2,
        wotShareViaSync: true,
      });
      fireEvent.click(within(wotSelector).getByTestId('preset-option-medium'));

      await waitFor(() => {
        expect(setWotSpy).toHaveBeenCalledWith(2, 'test-password');
        expect(within(wotSelector).queryByTestId('reach-wot-marketplace-hint')).not.toBeInTheDocument();
      });

      // Live profile event updates CardVisibilityStatusRow from local-only to published summary
      const { notifyMyProfileUpdated } = await import('../../../utils/syncEvents');
      notifyMyProfileUpdated({
        profile: { id: 'did:key:z6MkStatus', firstName: 'Anna' },
        visibility: {
          name: 'everyone',
          organization: 'everyone',
          community: 'everyone',
          city: 'everyone',
          url: 'everyone',
          picture: 'everyone',
          street: 'nobody',
          email: 'contacts',
          phone: 'contacts',
          coordinates: 'everyone',
          gender: 'nobody',
        },
        skills: [],
        ads: [],
        maxHops: 2,
        validityYears: 2,
        allowInquiries: true,
        published: true,
        qrIsPartial: false,
      });

      await waitFor(() => {
        expect(screen.getByTestId('card-visibility-status-row')).toHaveAttribute('data-published', 'true');
        expect(screen.getByTestId('card-visibility-status-text')).toHaveTextContent(/2 · /);
      });
    } finally {
      getReachSpy.mockRestore();
      setWotSpy.mockRestore();
    }
  });

  it('renders card-visibility-status-row (no marketplace reach selector) in Expert ConnectionTab', async () => {
    const user = userEvent.setup();
    renderSettingsView('expert');

    await user.click(await screen.findByText('Sync & Visibility'));
    expect(await screen.findByTestId('card-visibility-status-row')).toBeInTheDocument();
    expect(screen.queryByTestId('reach-selector-marketplace')).not.toBeInTheDocument();
    expect(screen.getByTestId('reach-selector-wot')).toBeInTheDocument();
  });

  it('suppresses WoT-vs-card mismatch hint while card is unpublished and shows it live once card is published with maxHops 3', async () => {
    const getReachSpy = vi
      .spyOn(settingsService, 'getReachPreset')
      .mockResolvedValue({
        ownListMaxHops: 1,
        cardMaxHops: 3,
        cardPublished: false,
        shareMinLevel: 1,
        mediaAutoLoadMaxHops: 2,
        wotShareViaSync: true,
      });

    try {
      const user = userEvent.setup();
      renderSettingsView('simple');

      await user.click(await screen.findByRole('tab', { name: 'Sync & Visibility' }));
      const wotSelector = await screen.findByTestId('reach-selector-wot');
      // Wait for getReachPreset to resolve and confirm mismatch hint is suppressed while cardPublished is false
      await waitFor(() => {
        expect(getReachSpy).toHaveBeenCalled();
      });
      expect(within(wotSelector).queryByTestId('reach-wot-marketplace-hint')).not.toBeInTheDocument();

      // Publish card with maxHops: 3 -> mismatch hint appears live
      const { notifyMyProfileUpdated } = await import('../../../utils/syncEvents');
      notifyMyProfileUpdated({
        profile: { id: 'did:key:z6MkPub3', firstName: 'Anna' },
        visibility: {
          name: 'everyone',
          organization: 'everyone',
          community: 'everyone',
          city: 'everyone',
          url: 'everyone',
          picture: 'everyone',
          street: 'nobody',
          email: 'contacts',
          phone: 'contacts',
          coordinates: 'everyone',
          gender: 'nobody',
        },
        skills: [],
        ads: [],
        maxHops: 3,
        validityYears: 2,
        allowInquiries: true,
        published: true,
        qrIsPartial: false,
      });

      expect(await within(wotSelector).findByTestId('reach-wot-marketplace-hint')).toBeInTheDocument();
    } finally {
      getReachSpy.mockRestore();
    }
  });

  it('displays inline error banner in ReachSyncExpertControls when patchUiPreferences rejects', async () => {
    const patchUiSpy = vi
      .spyOn(settingsService, 'patchUiPreferences')
      .mockRejectedValueOnce(new Error('Sync preference write failed'));

    try {
      const user = userEvent.setup();
      renderSettingsView('expert');

      await user.click(await screen.findByText('Sync & Visibility'));
      const shareMinSelect = await screen.findByTestId('reach-share-min-level-select');
      fireEvent.change(shareMinSelect, { target: { value: '2' } });

      const errBanner = await screen.findByTestId('reach-sync-expert-error');
      expect(errBanner).toHaveTextContent(/Sync preference write failed/i);
    } finally {
      patchUiSpy.mockRestore();
    }
  });

  it('commits autoLogoutSeconds and autoLogoutOnHide via AppAccessCard and refreshes session context immediately', async () => {
    const user = userEvent.setup();
    renderSettingsView('simple');

    await user.click(await screen.findByRole('tab', { name: 'Security & Backup' }));
    await screen.findByTestId('auto-logout-chip-30');
    await user.click(screen.getByTestId('auto-logout-chip-30'));

    await waitFor(() => {
      expect(settingsService.patchSecurityPolicy).toHaveBeenCalledWith(
        { autoLogoutSeconds: 1800 },
        'test-password'
      );
      expect(mockRefreshSessionStatus).toHaveBeenCalled();
    });

    mockRefreshSessionStatus.mockClear();
    await user.click(screen.getByTestId('auto-logout-on-hide-toggle'));

    await waitFor(() => {
      expect(settingsService.patchSecurityPolicy).toHaveBeenCalledWith(
        { autoLogoutOnHide: true },
        'test-password'
      );
      expect(mockRefreshSessionStatus).toHaveBeenCalled();
    });
  });

  it('keeps #settings-view-section stationary above shared tablist, preserves DOM nodes on toggle, and normalizes Advanced tab to Profile', async () => {
    const user = userEvent.setup();
    renderSettingsView('simple');

    const viewBarSection = await screen.findByTestId('ui-mode-toggle-bar');
    const wrapperBefore = document.getElementById('settings-view-section')!;
    const tablistBefore = screen.getByRole('tablist');

    expect(wrapperBefore).toContainElement(viewBarSection);
    expect(tablistBefore.contains(wrapperBefore)).toBe(false);
    expect(
      Boolean(wrapperBefore.compareDocumentPosition(tablistBefore) & Node.DOCUMENT_POSITION_FOLLOWING),
    ).toBe(true);
    expect(screen.queryByTestId('ui-mode-toggle-full')).not.toBeInTheDocument();
    expect(screen.getAllByRole('tab')).toHaveLength(3);

    // Language stays in Card 1 in both modes without jumping
    const langSelectSimple = screen.getByTestId('language-select');
    await user.click(screen.getByTestId('ui-mode-bar-expert'));
    expect(screen.getAllByRole('tab')).toHaveLength(4);
    expect(document.getElementById('settings-view-section')).toBe(wrapperBefore);
    expect(screen.getByRole('tablist')).toBe(tablistBefore);
    expect(screen.getByTestId('language-select')).toBe(langSelectSimple);
    expect(screen.queryByTestId('ui-mode-toggle-full')).not.toBeInTheDocument();

    // Switch back to Simple mode on Profile tab
    await user.click(screen.getByTestId('ui-mode-bar-simple'));
    expect(screen.getAllByRole('tab')).toHaveLength(3);
    expect(document.getElementById('settings-view-section')).toBe(wrapperBefore);

    // Security & Backup tab stays selected with the exact same DOM node across mode switches
    await user.click(screen.getByRole('tab', { name: 'Security & Backup' }));
    const backupNodeBefore = document.getElementById('settings-backup-section')!;
    await user.click(screen.getByTestId('ui-mode-bar-expert'));
    expect(screen.getByRole('tab', { name: 'Security & Backup' })).toHaveAttribute('aria-selected', 'true');
    expect(document.getElementById('settings-backup-section')).toBe(backupNodeBefore);
    await user.click(screen.getByTestId('ui-mode-bar-simple'));
    expect(screen.getByRole('tab', { name: 'Security & Backup' })).toHaveAttribute('aria-selected', 'true');
    expect(document.getElementById('settings-backup-section')).toBe(backupNodeBefore);

    // Sync & Visibility tab stays selected with the exact same DOM node across mode switches
    await user.click(screen.getByRole('tab', { name: 'Sync & Visibility' }));
    const syncNodeBefore = document.getElementById('settings-sync-section')!;
    await user.click(screen.getByTestId('ui-mode-bar-expert'));
    expect(screen.getByRole('tab', { name: 'Sync & Visibility' })).toHaveAttribute('aria-selected', 'true');
    expect(document.getElementById('settings-sync-section')).toBe(syncNodeBefore);
    await user.click(screen.getByTestId('ui-mode-bar-simple'));
    expect(screen.getByRole('tab', { name: 'Sync & Visibility' })).toHaveAttribute('aria-selected', 'true');
    expect(document.getElementById('settings-sync-section')).toBe(syncNodeBefore);

    // Expert Advanced tab -> Simple normalizes cleanly to Profile with a single mount/fetch, and stays on Profile when switching back to Expert
    await user.click(screen.getByTestId('ui-mode-bar-expert'));
    await user.click(screen.getByRole('tab', { name: 'Advanced' }));
    expect(document.getElementById('settings-network-section')).toBeInTheDocument();

    const getMyMarketProfileMock = vi.mocked(marketService.getMyMarketProfile);
    getMyMarketProfileMock.mockClear();

    await user.click(screen.getByTestId('ui-mode-bar-simple'));
    await waitFor(() => {
      expect(screen.getAllByRole('tab')).toHaveLength(3);
      expect(screen.getByRole('tab', { name: 'Profile' })).toHaveAttribute('aria-selected', 'true');
    });
    expect(document.getElementById('settings-profile-section')).toBeInTheDocument();
    expect(screen.getByTestId('simple-diagnostics-link')).toBeInTheDocument();
    expect(getMyMarketProfileMock).toHaveBeenCalledTimes(1);

    await user.click(screen.getByTestId('ui-mode-bar-expert'));
    expect(screen.getAllByRole('tab')).toHaveLength(4);
    expect(screen.getByRole('tab', { name: 'Profile' })).toHaveAttribute('aria-selected', 'true');
    expect(document.getElementById('settings-profile-section')).toBeInTheDocument();
  });

  it('deep-links initialSection "standards" onto Profile tab in Simple mode', async () => {
    mockAppState = { view: 'settings', initialSection: 'standards' };
    renderSettingsView('simple');

    await waitFor(() => {
      expect(screen.queryByText(/Configuring Environment\.\.\./i)).not.toBeInTheDocument();
    });
    expect(screen.getAllByRole('tab')).toHaveLength(3);
    expect(screen.getByRole('tab', { name: 'Profile' })).toHaveAttribute('aria-selected', 'true');
    expect(document.getElementById('settings-standards-section')).toBeInTheDocument();
  });

  it('AllowInquiriesToggle re-fetches fresh profile before saving, warns about active ads, and rolls back on cancel/error', async () => {
    const user = userEvent.setup();
    const baseVis = {
      name: 'everyone' as const,
      organization: 'contacts' as const,
      community: 'everyone' as const,
      city: 'everyone' as const,
      street: 'contacts' as const,
      email: 'contacts' as const,
      phone: 'contacts' as const,
      coordinates: 'everyone' as const,
      gender: 'nobody' as const,
      url: 'contacts' as const,
      picture: 'everyone' as const,
    };
    const activeAd = {
      id: 'ad-live-1',
      kind: 'offer' as const,
      title: 'Fresh Bread',
      publishedAt: 1000,
      expiresAt: 9999999999,
      allowInquiries: true,
      status: 'active' as const,
      daysLeft: 30,
      published: true,
    };

    const getSpy = vi.mocked(marketService.getMyMarketProfile);
    const saveSpy = vi.mocked(marketService.saveMyMarketProfile);
    saveSpy.mockClear();

    // Dynamic backend snapshot so sibling components (e.g. MyProfileCard) calling
    // getMyMarketProfile don't consume positional mockResolvedValueOnce entries.
    let backendProfile: FrontendMyMarketProfile = {
      profile: { id: 'did:key:z6MkTest', firstName: 'OldAlice', lastName: 'Original' },
      visibility: baseVis,
      skills: [],
      maxHops: 2,
      validityYears: 2,
      allowInquiries: true,
      published: true,
      qrIsPartial: false,
      ads: [activeAd],
    };
    const origGetImpl = getSpy.getMockImplementation();
    const origSaveImpl = saveSpy.getMockImplementation();
    getSpy.mockImplementation(async () => backendProfile);
    saveSpy.mockImplementation(async (req) => {
      backendProfile = {
        ...backendProfile,
        ...req,
        ads: backendProfile.ads.map((a) => ({ ...a, allowInquiries: req.allowInquiries })),
      };
      return backendProfile;
    });

    try {
      renderSettingsView('simple');

      await user.click(await screen.findByRole('tab', { name: 'Sync & Visibility' }));
      const toggle = await screen.findByTestId('settings-allow-inquiries-toggle');
      await waitFor(() => expect(toggle).not.toBeDisabled());
      expect(toggle).toBeChecked();
      expect(screen.queryByTestId('allow-inquiries-active-ads-warning')).not.toBeInTheDocument();

      // Simulate concurrent edit to MyProfileCard before user toggles AllowInquiries
      backendProfile = {
        ...backendProfile,
        profile: { ...backendProfile.profile, firstName: 'UpdatedAlice' },
      };

      // Toggling off must refetch fresh profile and preserve 'UpdatedAlice' (never overwrite with 'OldAlice')
      await user.click(toggle);
      await waitFor(() => {
        expect(saveSpy).toHaveBeenCalledWith(
          expect.objectContaining({
            allowInquiries: false,
            profile: expect.objectContaining({ firstName: 'UpdatedAlice' }),
          }),
          'test-password',
        );
      });
      expect(toggle).not.toBeChecked();
      expect(screen.getByTestId('allow-inquiries-active-ads-warning')).toHaveTextContent(/1 active ad\b/i);

      // Cancelling auth prompt reverts optimistic toggle back to unchecked (false)
      mockProtectAction.mockResolvedValueOnce(undefined);
      await user.click(toggle);
      await waitFor(() => expect(toggle).not.toBeChecked());

      // Saving error reverts optimistic toggle and displays alert error message
      saveSpy.mockRejectedValueOnce(new Error('Disk write failed'));
      await user.click(toggle);
      await waitFor(() => {
        expect(toggle).not.toBeChecked();
        expect(screen.getByRole('alert')).toHaveTextContent(/Disk write failed/i);
      });
    } finally {
      if (origGetImpl) getSpy.mockImplementation(origGetImpl);
      if (origSaveImpl) saveSpy.mockImplementation(origSaveImpl);
    }
  });

  it('renders AllowInquiriesToggle in expert ConnectionTab', async () => {
    const user = userEvent.setup();
    renderSettingsView('expert');

    await user.click(await screen.findByText('Sync & Visibility'));
    const toggle = await screen.findByTestId('settings-allow-inquiries-toggle');
    await waitFor(() => expect(toggle).not.toBeDisabled());
    expect(toggle).toBeChecked();
  });

  it('renders and persists one-line expiry warning controls in simple mode with error rollback', async () => {
    const user = userEvent.setup();
    renderSettingsView('simple');

    const daysSelect = await screen.findByTestId('expiry-warning-days-select');
    const snoozeSelect = screen.getByTestId('expiry-warning-snooze-select');
    expect(daysSelect).toHaveValue('180');
    expect(snoozeSelect).toHaveValue('30');
    expect(snoozeSelect).not.toBeDisabled();

    await user.selectOptions(daysSelect, '60');
    await waitFor(() => {
      expect(settingsService.patchUiPreferences).toHaveBeenCalledWith(
        { expiryWarningDays: 60 },
        'test-password',
      );
    });
    expect(daysSelect).toHaveValue('60');

    await user.selectOptions(snoozeSelect, '60');
    await waitFor(() => {
      expect(settingsService.patchUiPreferences).toHaveBeenCalledWith(
        { expiryWarningSnoozeDays: 60 },
        'test-password',
      );
    });
    expect(snoozeSelect).toHaveValue('60');

    // Disabling warning days disables repeat interval selector
    await user.selectOptions(daysSelect, '0');
    await waitFor(() => {
      expect(settingsService.patchUiPreferences).toHaveBeenCalledWith(
        { expiryWarningDays: 0 },
        'test-password',
      );
    });
    expect(snoozeSelect).toBeDisabled();

    // Cancelling auth prompt rolls back selection without showing an error alert
    mockProtectAction.mockResolvedValueOnce(undefined);
    await user.selectOptions(daysSelect, '90');
    await waitFor(() => {
      expect(daysSelect).toHaveValue('0');
    });
    expect(screen.queryByRole('alert')).not.toBeInTheDocument();

    // Failed patch rolls back selection and shows accessible alert in simple mode
    vi.mocked(settingsService.patchUiPreferences).mockRejectedValueOnce(new Error('Disk full'));
    await user.selectOptions(daysSelect, '90');
    await waitFor(() => {
      expect(daysSelect).toHaveValue('0');
      expect(screen.getByRole('alert')).toHaveTextContent(/Disk full/i);
    });
  });
});
