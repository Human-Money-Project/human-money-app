import { render, screen, waitFor, fireEvent } from '@testing-library/react';
import { describe, it, expect, beforeEach, vi } from 'vitest';
import { TransferSuccessView } from '../TransferSuccessView';
import { postService } from '../../../services/postService';
import { settingsService } from '../../../services/settingsService';
import { transferService } from '../../../services/transferService';
import { emitAppEvent, APP_EVENTS } from '../../../utils/appEvents';
import { invoke } from '@tauri-apps/api/core';
import { save } from '@tauri-apps/plugin-dialog';
import { writeFile } from '@tauri-apps/plugin-fs';
import { revealItemInDir } from '@tauri-apps/plugin-opener';
import { UiModeProvider } from '../../../context/UiModeContext';
import type { AppConfigDto } from '../../../types';

// Mock dependencies
vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(),
}));

vi.mock('@tauri-apps/plugin-dialog', () => ({
  save: vi.fn().mockResolvedValue('/tmp/test.transfer'),
}));

vi.mock('@tauri-apps/plugin-fs', () => ({
  writeFile: vi.fn().mockResolvedValue(undefined),
}));

vi.mock('@tauri-apps/plugin-opener', () => ({
  revealItemInDir: vi.fn().mockResolvedValue(undefined),
}));

vi.mock('../../../services/settingsService', () => ({
  settingsService: {
    getConfig: vi.fn().mockResolvedValue({
      uiPreferences: {
        uiMode: 'simple',
        lastUsedDirectory: '/tmp',
        balanceViewMode: 'spendable',
        marketShowUnknown: true,
        maxStoredCards: 2000,
        marketSendCardOnPayment: false,
        marketSyncEnabled: true,
        marketPollWifiOnly: false,
        mediaAutoLoadMaxHops: 2,
      },
      securityPolicy: {
        sessionTimeoutSeconds: 600,
        privacyDefault: 'ask',
        devModeUnlocked: false,
        autoSyncEnabled: true,
        autoBackupEnabled: true,
        syncBackupEnabled: true,
        backupSyncFolder: null,
        backupProtectionMode: null,
        marketSelectedSyncs: [],
        publicSyncs: [
          {
            writeUrl: 'https://sync.example',
            readUrl: 'https://sync.example',
            dropPub: 'drop-pub-1',
            accessPubkey: 'acc-pub-1',
            enabled: true,
            authorizedChannels: ['post'],
          },
        ],
      },
      lifecycle: {
        pendingRestoreL2Reconciliation: false,
        backupDirty: false,
        lastBackupAt: null,
        lastSyncBackupAt: null,
      },
    } satisfies AppConfigDto),
  },
}));

vi.mock('../../../context/SessionContext', () => ({
  useSession: () => ({
    protectAction: vi.fn(async (cb) => cb('dummy-password')),
  }),
  useOptionalSession: () => null,
}));

vi.mock('../../../services/postService', () => ({
  postService: {
    depositTransferToPost: vi.fn(),
    getPostInboxSummary: vi.fn().mockResolvedValue({ unacknowledgedPayments: [] }),
  },
}));

vi.mock('../../../services/transferService', () => ({
  transferService: {
    getHistory: vi.fn().mockResolvedValue([]),
  },
}));

describe('TransferSuccessView Component (Dual-Delivery & SST-V4 Retry)', () => {
  const dummyBundleData = [1, 2, 3, 4, 5];
  const recipientId = 'did:key:z6Mku7...alice';
  const bundleId = 'bundle-xyz-42';

  beforeEach(() => {
    vi.clearAllMocks();
    vi.mocked(invoke).mockImplementation(async (cmd: string) => {
      if (cmd === 'get_contacts') return [];
      return undefined;
    });
  });

  it('renders emerald success card when initially deposited to 1 or more sync endpoints', async () => {
    render(
      <UiModeProvider initialMode="expert">
        <TransferSuccessView
          bundleData={dummyBundleData}
          recipientId={recipientId}
          summary="10.00 Minuto"
          bundleId={bundleId}
          initialDepositedTo={2}
          onDone={vi.fn()}
        />
      </UiModeProvider>
    );

    // Emerald card is visible
    expect(screen.getByText(/Payment deposited in Post/i)).toBeInTheDocument();
    expect(screen.getByText(/transfer bundle was securely deposited into 2 postbox/i)).toBeInTheDocument();

    // Direct sharing options remain fully accessible via the collapsed disclosure (100% offline sovereignty)
    const handoverToggle = screen.getByTestId('direct-handover-toggle');
    expect(handoverToggle).toHaveAttribute('aria-expanded', 'false');
    fireEvent.click(handoverToggle);
    expect(screen.getByRole('button', { name: /save/i })).toBeInTheDocument();
  });

  it('renders amber pending card when initially deposited to 0 sync endpoints', async () => {
    render(
      <TransferSuccessView
        bundleData={dummyBundleData}
        recipientId={recipientId}
        summary="10.00 Minuto"
        bundleId={bundleId}
        initialDepositedTo={0}
        depositError="No active sync endpoints"
        onDone={vi.fn()}
      />
    );

    // Amber pending card is displayed
    expect(screen.getByText(/Deposit Pending or Incomplete/i)).toBeInTheDocument();
    expect(screen.getByText("No active sync endpoints")).toBeInTheDocument();
    expect(screen.getByRole('button', { name: /Redeposit into Post/i })).toBeInTheDocument();
  });

  it('hides amber pending card when neither party has a postbox and error is only noRecipientAddress', async () => {
    const baseCfg = await settingsService.getConfig();
    vi.mocked(settingsService.getConfig).mockResolvedValueOnce({
      ...baseCfg,
      securityPolicy: {
        ...baseCfg.securityPolicy,
        marketSelectedSyncs: [],
        publicSyncs: [],
        disabledSyncUrls: [],
      },
    });

    render(
      <TransferSuccessView
        bundleData={dummyBundleData}
        recipientId={recipientId}
        summary="25.00 TEST-Talente"
        bundleId={bundleId}
        initialDepositedTo={0}
        depositError="No valid postbox address is available for this recipient."
        onDone={vi.fn()}
      />
    );

    await waitFor(() => {
      expect(screen.queryByTestId('post-deposit-retry-card')).not.toBeInTheDocument();
    });
  });

  it('CRITICAL SST-V4 RETRY INVARIANT: clicking retry calls depositTransferToPost and NEVER create_transfer_bundle', async () => {
    const depositMock = vi.mocked(postService.depositTransferToPost).mockResolvedValue({
      msgId: 'msg-deposit-123',
      depositedTo: 1,
      recipientDepositedTo: 1,
      errors: [],
    });

    render(
      <UiModeProvider initialMode="simple">
        <TransferSuccessView
          bundleData={dummyBundleData}
          recipientId={recipientId}
          summary="10.00 Minuto"
          bundleId={bundleId}
          initialDepositedTo={0}
          onDone={vi.fn()}
        />
      </UiModeProvider>
    );

    const retryBtn = screen.getByRole('button', { name: /Redeposit into Post/i });
    fireEvent.click(retryBtn);

    await waitFor(() => {
      // Must call postService.depositTransferToPost with exact bundleId
      expect(depositMock).toHaveBeenCalledWith(bundleId, 'dummy-password');
      // Must NEVER invoke create_transfer_bundle
      const invokeMock = vi.mocked(invoke);
      const createBundleCalls = invokeMock.mock.calls.filter(
        ([cmd]) => cmd === 'create_transfer_bundle'
      );
      expect(createBundleCalls).toHaveLength(0);
    });

    // Successfully transitioned to deposited status
    await waitFor(() => {
      expect(screen.getByTestId('post-deposit-success-card')).toBeInTheDocument();
      expect(screen.getAllByText(/Payment deposited in Post/i).length).toBeGreaterThanOrEqual(1);
    });
  });

  it('APP-UX-09 P3 Simple Mode: shows clear delivered-to heading without raw did:key and collapses direct handover buttons', async () => {
    const { container } = render(
      <UiModeProvider initialMode="simple">
        <TransferSuccessView
          bundleData={dummyBundleData}
          recipientId={recipientId}
          summary="10.00 Minuto"
          bundleId={bundleId}
          initialDepositedTo={2}
          onDone={vi.fn()}
        />
      </UiModeProvider>
    );

    await waitFor(() => {
      expect(screen.getByTestId('delivered-to-heading')).toBeInTheDocument();
    });

    expect(screen.getByTestId('delivered-to-heading').textContent).toContain('✓');
    expect(screen.getByTestId('delivered-to-heading').textContent).toMatch(/Delivered to/i);
    expect(container.innerHTML).not.toContain('did:key:');

    const handoverToggle = screen.getByTestId('direct-handover-toggle');
    expect(handoverToggle).toBeInTheDocument();
    expect(screen.queryByTestId('save-transfer-file-button')).not.toBeInTheDocument();

    fireEvent.click(handoverToggle);
    expect(screen.getByTestId('save-transfer-file-button')).toBeInTheDocument();
  });

  it('saves transfer bundle bytes via file dialog, skips writeFile on cancel, and calls onDone after save', async () => {
    const onDone = vi.fn();
    render(
      <UiModeProvider initialMode="expert">
        <TransferSuccessView
          bundleData={dummyBundleData}
          recipientId={recipientId}
          summary="10.00 Minuto"
          bundleId={bundleId}
          initialDepositedTo={0}
          onDone={onDone}
        />
      </UiModeProvider>
    );

    vi.mocked(save).mockResolvedValueOnce(null);
    fireEvent.click(screen.getByTestId('save-transfer-file-button'));
    await waitFor(() => {
      expect(save).toHaveBeenCalledTimes(1);
    });
    expect(writeFile).not.toHaveBeenCalled();

    vi.mocked(save).mockResolvedValueOnce('/tmp/exported.transfer');
    fireEvent.click(screen.getByTestId('save-transfer-file-button'));
    await waitFor(() => {
      expect(writeFile).toHaveBeenCalledWith(
        '/tmp/exported.transfer',
        new Uint8Array(dummyBundleData),
      );
    });

    fireEvent.click(screen.getByRole('button', { name: /Back to Overview|Zurück zur Übersicht/i }));
    expect(onDone).toHaveBeenCalledTimes(1);
  });

  it('surfaces error and stays in pending state when redeposit fails', async () => {
    vi.mocked(postService.depositTransferToPost).mockRejectedValueOnce(new Error('sync offline'));

    render(
      <UiModeProvider initialMode="simple">
        <TransferSuccessView
          bundleData={dummyBundleData}
          recipientId={recipientId}
          summary="10.00 Minuto"
          bundleId={bundleId}
          initialDepositedTo={0}
          onDone={vi.fn()}
        />
      </UiModeProvider>
    );

    fireEvent.click(screen.getByTestId('retry-deposit-button'));

    await waitFor(() => {
      expect(screen.getByText(/sync offline/i)).toBeInTheDocument();
    });
    expect(screen.queryByTestId('post-deposit-success-card')).not.toBeInTheDocument();
    expect(screen.getByTestId('post-deposit-retry-card')).toBeInTheDocument();
  });

  it('uses recipientDeliveredTo (not own mirror copies) for sync count and shows delivered hero + optional file copy', () => {
    render(
      <UiModeProvider initialMode="simple">
        <TransferSuccessView
          bundleData={dummyBundleData}
          recipientId={recipientId}
          summary="10.00 Minuto"
          bundleId={bundleId}
          initialDepositedTo={2}
          initialRecipientDepositedTo={1}
          onDone={vi.fn()}
        />
      </UiModeProvider>
    );

    expect(screen.getByTestId('transfer-hero-subtitle').textContent).toMatch(/encrypted and deposited in the recipient/i);
    expect(screen.getByText(/deposited into 1 postbox/i)).toBeInTheDocument();

    fireEvent.click(screen.getByTestId('direct-handover-toggle'));
    expect(screen.getByText(/Optional File Handover/i)).toBeInTheDocument();
    expect(screen.getByText(/already waiting in the postbox/i)).toBeInTheDocument();
  });

  it('distinguishes own backup copy only from complete offline handover and does not claim profile sync on file save', async () => {
    const { container, unmount } = render(
      <UiModeProvider initialMode="simple">
        <TransferSuccessView
          bundleData={dummyBundleData}
          recipientId={recipientId}
          summary="10.00 Minuto"
          bundleId={bundleId}
          initialDepositedTo={1}
          initialRecipientDepositedTo={0}
          onDone={vi.fn()}
        />
      </UiModeProvider>
    );

    expect(screen.getByTestId('transfer-hero-subtitle').textContent).toMatch(/own backup copy/i);
    expect(screen.getByText(/Saved as Own Backup Copy Only/i)).toBeInTheDocument();
    expect(container.textContent).not.toContain('did:key:');

    unmount();

    render(
      <UiModeProvider initialMode="simple">
        <TransferSuccessView
          bundleData={dummyBundleData}
          recipientId={recipientId}
          summary="10.00 Minuto"
          bundleId={bundleId}
          initialDepositedTo={0}
          initialRecipientDepositedTo={0}
          onDone={vi.fn()}
        />
      </UiModeProvider>
    );

    expect(screen.getByTestId('transfer-hero-subtitle').textContent).toMatch(/hand it over directly to the recipient/i);
    vi.mocked(save).mockResolvedValueOnce('/tmp/offline.transfer');
    fireEvent.click(screen.getByTestId('save-transfer-file-button'));

    await waitFor(() => {
      expect(screen.getByText(/Payment file saved locally/i)).toBeInTheDocument();
    });
    expect(screen.queryByText(/Profile synchronized/i)).not.toBeInTheDocument();
  });

  it('hides reveal-in-folder button for Android content:// URIs while rendering and invoking it for local paths', async () => {
    const contentUri = 'content://com.android.externalstorage.documents/document/77';
    vi.mocked(save).mockResolvedValueOnce(contentUri);

    const { unmount } = render(
      <UiModeProvider initialMode="simple">
        <TransferSuccessView
          bundleData={dummyBundleData}
          recipientId={recipientId}
          summary="10.00 Minuto"
          bundleId={bundleId}
          initialDepositedTo={0}
          initialRecipientDepositedTo={0}
          onDone={vi.fn()}
        />
      </UiModeProvider>
    );

    fireEvent.click(screen.getByTestId('save-transfer-file-button'));
    await screen.findByText(/Payment file saved locally/i);
    expect(writeFile).toHaveBeenCalledWith(contentUri, new Uint8Array(dummyBundleData));
    expect(screen.queryByRole('button', { name: /Show in File Manager|Im Dateimanager zeigen/i })).not.toBeInTheDocument();

    unmount();
    vi.clearAllMocks();
    vi.mocked(save).mockResolvedValueOnce('/tmp/local.transfer');

    render(
      <UiModeProvider initialMode="simple">
        <TransferSuccessView
          bundleData={dummyBundleData}
          recipientId={recipientId}
          summary="10.00 Minuto"
          bundleId={bundleId}
          initialDepositedTo={0}
          initialRecipientDepositedTo={0}
          onDone={vi.fn()}
        />
      </UiModeProvider>
    );

    fireEvent.click(screen.getByTestId('save-transfer-file-button'));
    const revealBtn = await screen.findByRole('button', { name: /Show in File Manager|Im Dateimanager zeigen/i });
    fireEvent.click(revealBtn);
    expect(revealItemInDir).toHaveBeenCalledWith('/tmp/local.transfer');
  });

  it('P1: translates backend deposit error codes returned in res.errors instead of showing raw keys', async () => {
    vi.mocked(postService.depositTransferToPost).mockResolvedValueOnce({
      depositedTo: 0,
      recipientDepositedTo: 0,
      msgId: 'msg-err-1',
      deferredCount: 0,
      queuedForNextFlush: false,
      errors: ['error.sync.unreachable'],
    });

    render(
      <UiModeProvider initialMode="simple">
        <TransferSuccessView
          bundleData={dummyBundleData}
          recipientId={recipientId}
          summary="10.00 Minuto"
          bundleId={bundleId}
          initialDepositedTo={0}
          onDone={vi.fn()}
        />
      </UiModeProvider>
    );

    fireEvent.click(screen.getByTestId('retry-deposit-button'));

    await waitFor(() => {
      expect(screen.getByText('Postbox is currently unreachable.')).toBeInTheDocument();
    });
    expect(screen.queryByText('error.sync.unreachable')).not.toBeInTheDocument();
  });

  it('shows translated partial deposit warning inside post-deposit-success-card when recipient delivery succeeded alongside partial errors', () => {
    render(
      <UiModeProvider initialMode="simple">
        <TransferSuccessView
          bundleData={dummyBundleData}
          recipientId={recipientId}
          summary="10.00 Minuto"
          bundleId={bundleId}
          initialDepositedTo={1}
          initialRecipientDepositedTo={1}
          depositError="Payload exceeds the sync server's size limit."
          onDone={vi.fn()}
        />
      </UiModeProvider>
    );

    const card = screen.getByTestId('post-deposit-success-card');
    expect(card).toHaveTextContent("Note: Delivery failed for some destinations (Payload exceeds the sync server's size limit.).");
  });

  it('displays saved contact name cleanly rather than Unknown person once resolved', async () => {
    const contactService = (await import('../../../services/contactService')).contactService;
    const contactsSpy = vi.spyOn(contactService, 'getContacts').mockResolvedValueOnce([
      {
        did: recipientId,
        profile: {
          id: recipientId,
          firstName: 'Dave',
          lastName: 'Builder',
        },
        tags: [],
        addedAt: '2026-01-01T00:00:00.000Z',
      },
    ]);
    try {
      render(
        <UiModeProvider initialMode="simple">
          <TransferSuccessView
            bundleData={dummyBundleData}
            recipientId={recipientId}
            summary="10.00 Minuto"
            bundleId={bundleId}
            initialDepositedTo={1}
            initialRecipientDepositedTo={1}
            onDone={vi.fn()}
          />
        </UiModeProvider>
      );

      await waitFor(() => {
        expect(screen.getByTestId('delivered-to-heading')).toHaveTextContent(/Dave Builder/);
      });
      expect(screen.queryByText(/Unbekannte Person|Unknown person/i)).not.toBeInTheDocument();
    } finally {
      contactsSpy.mockRestore();
    }
  });

  it('hides amber pending-deposit banner in pure offline mode when neither local nor recipient sync endpoints exist', async () => {
    const { settingsService } = await import('../../../services/settingsService');
    const baseCfg = await settingsService.getConfig();
    vi.mocked(settingsService.getConfig).mockResolvedValueOnce({
      ...baseCfg,
      securityPolicy: {
        ...baseCfg.securityPolicy,
        marketSelectedSyncs: [],
        publicSyncs: [],
      },
    });

    render(
      <UiModeProvider initialMode="simple">
        <TransferSuccessView
          bundleData={dummyBundleData}
          recipientId="did:key:z6MkhcEpgnpa5qQZz8gzdy84xH24RW7GZorVLtGd1614gvG1"
          summary="15.50 TEST-Taler"
          bundleId="bundle-offline-999"
          initialDepositedTo={0}
          initialRecipientDepositedTo={0}
          onDone={vi.fn()}
        />
      </UiModeProvider>,
    );

    await waitFor(() => {
      expect(screen.queryByTestId('post-deposit-retry-card')).not.toBeInTheDocument();
    });
    expect(screen.getByTestId('save-transfer-file-button')).toBeInTheDocument();
  });

  it('includes seconds and short bundle suffix in saved .transfer filename to prevent Android SAF collisions', async () => {
    render(
      <UiModeProvider initialMode="simple">
        <TransferSuccessView
          bundleData={dummyBundleData}
          recipientId="did:key:z6MkhcEpgnpa5qQZz8gzdy84xH24RW7GZorVLtGd1614gvG1"
          summary="15.50 TEST-Taler"
          bundleId="ab12cd34ef56"
          initialDepositedTo={0}
          onDone={vi.fn()}
        />
      </UiModeProvider>,
    );

    fireEvent.click(screen.getByTestId('save-transfer-file-button'));

    await waitFor(() => {
      expect(save).toHaveBeenCalledWith(
        expect.objectContaining({
          defaultPath: expect.stringMatching(/^z6MkhcEp_\d{8}_\d{6}_ab12cd\.transfer$/),
        }),
      );
    });
  });

  it('PLAN-07 §6.3: renders all three honest delivery states with top primary share CTA when not deposited', () => {
    const { rerender } = render(
      <UiModeProvider initialMode="simple">
        <TransferSuccessView
          bundleData={dummyBundleData}
          recipientId={recipientId}
          summary="10.00 Taler"
          bundleId={bundleId}
          initialDepositedTo={1}
          initialRecipientDepositedTo={1}
          initialDeliveryStatus="deposited_direct_contact"
          onDone={vi.fn()}
        />
      </UiModeProvider>,
    );
    expect(screen.getByTestId('post-deposit-success-card')).toBeInTheDocument();
    expect(screen.queryByTestId('not-deposited-prominent-share')).not.toBeInTheDocument();
    expect(screen.queryByTestId('save-transfer-file-button')).not.toBeInTheDocument();

    rerender(
      <UiModeProvider initialMode="simple">
        <TransferSuccessView
          bundleData={dummyBundleData}
          recipientId={recipientId}
          summary="10.00 Taler"
          bundleId={bundleId}
          initialDepositedTo={1}
          initialRecipientDepositedTo={1}
          initialDeliveryStatus="deposited_may_need_review"
          onDone={vi.fn()}
        />
      </UiModeProvider>,
    );
    expect(screen.getByTestId('post-deposit-may-need-review-card')).toBeInTheDocument();
    expect(screen.getByTestId('direct-handover-toggle')).toBeInTheDocument();
    expect(screen.queryByTestId('not-deposited-prominent-share')).not.toBeInTheDocument();

    rerender(
      <UiModeProvider initialMode="simple">
        <TransferSuccessView
          bundleData={dummyBundleData}
          recipientId={recipientId}
          summary="10.00 Taler"
          bundleId={bundleId}
          initialDepositedTo={1}
          initialRecipientDepositedTo={0}
          initialDeliveryStatus="not_deposited_or_retrying"
          depositError="403"
          onDone={vi.fn()}
        />
      </UiModeProvider>,
    );
    const prominentShare = screen.getByTestId('not-deposited-prominent-share');
    expect(prominentShare).toBeInTheDocument();
    expect(prominentShare).toContainElement(screen.getByTestId('save-transfer-file-button'));
    expect(screen.getByTestId('post-deposit-retry-card')).toBeInTheDocument();
  });

  it('shows primary Android share CTA + secondary save fallback and shares exact bundleData without creating a new bundle', async () => {
    const originalUserAgentDescriptor = Object.getOwnPropertyDescriptor(
      window.navigator,
      'userAgent',
    );
    const originalBridge = window.HumocoAndroidBridge;
    const onDone = vi.fn();

    try {
      Object.defineProperty(window.navigator, 'userAgent', {
        value: 'Mozilla/5.0 (Linux; Android 10; BKL-L09) AppleWebKit/537.36 Mobile Safari/537.36',
        configurable: true,
      });
      const shareStagedFile = vi.fn().mockReturnValue(true);
      window.HumocoAndroidBridge = {
        isAvailable: () => true,
        shareStagedFile,
      };
      vi.mocked(invoke).mockImplementation(async (cmd: string) => {
        if (cmd === 'get_contacts') return [];
        if (cmd === 'prepare_android_share_file') return '10000-slot/transfer.transfer';
        return undefined;
      });

      render(
        <UiModeProvider initialMode="expert">
          <TransferSuccessView
            bundleData={dummyBundleData}
            recipientId={recipientId}
            summary="10.00 Minuto"
            bundleId={bundleId}
            initialDepositedTo={0}
            onDone={onDone}
          />
        </UiModeProvider>,
      );

      const shareBtn = screen.getByTestId('share-transfer-file-button');
      const saveBtn = screen.getByTestId('save-transfer-file-button');
      expect(shareBtn).toBeInTheDocument();
      expect(saveBtn).toBeInTheDocument();

      fireEvent.click(shareBtn);

      await waitFor(() => {
        expect(shareStagedFile).toHaveBeenCalledWith(
          '10000-slot/transfer.transfer',
          expect.any(String),
        );
      });

      const prepareCall = vi
        .mocked(invoke)
        .mock.calls.find(([cmd]) => cmd === 'prepare_android_share_file');
      expect(prepareCall?.[1]).toMatchObject({ bytes: dummyBundleData });
      expect(
        vi.mocked(invoke).mock.calls.filter(([cmd]) => cmd === 'create_transfer_bundle'),
      ).toHaveLength(0);

      // Sharing satisfies export check so Finish closes directly without unsaved-file warning
      fireEvent.click(
        screen.getByRole('button', {
          name: /Back to Overview|Zurück zur Übersicht/i,
        }),
      );
      expect(onDone).toHaveBeenCalledTimes(1);
    } finally {
      window.HumocoAndroidBridge = originalBridge;
      if (originalUserAgentDescriptor) {
        Object.defineProperty(window.navigator, 'userAgent', originalUserAgentDescriptor);
      }
    }
  });

  it('dispatches humoco:open-local-peer with onHandoverDismiss calling onDone directly without unsaved-file warning', () => {
    const onDone = vi.fn();
    let capturedDetail: {
      bundleId?: string;
      onHandoverComplete?: () => void;
      onHandoverDismiss?: () => void;
    } | null = null;
    const listener = (ev: Event) => {
      capturedDetail = (ev as CustomEvent).detail;
    };
    window.addEventListener('humoco:open-local-peer', listener);
    try {
      render(
        <UiModeProvider initialMode="simple">
          <TransferSuccessView
            bundleData={dummyBundleData}
            recipientId={recipientId}
            summary="10.00 Minuto"
            bundleId={bundleId}
            initialDepositedTo={0}
            onDone={onDone}
          />
        </UiModeProvider>,
      );
      fireEvent.click(screen.getByTestId('transfer-local-peer-handover-btn'));
      expect(capturedDetail).not.toBeNull();
      expect(capturedDetail!.bundleId).toBe(bundleId);
      expect(typeof capturedDetail!.onHandoverComplete).toBe('function');
      expect(typeof capturedDetail!.onHandoverDismiss).toBe('function');

      capturedDetail!.onHandoverDismiss!();
      expect(onDone).toHaveBeenCalledTimes(1);
      expect(screen.queryByText(/Zahlungsdatei noch nicht gespeichert|not saved yet/i)).not.toBeInTheDocument();
    } finally {
      window.removeEventListener('humoco:open-local-peer', listener);
    }
  });

  it('keeps direct handover collapsed in expert mode when deposited and places finish button above it', () => {
    render(
      <UiModeProvider initialMode="expert">
        <TransferSuccessView
          bundleData={dummyBundleData}
          recipientId={recipientId}
          summary="100.00 Minuto"
          bundleId={bundleId}
          initialDepositedTo={1}
          initialRecipientDepositedTo={1}
          onDone={vi.fn()}
        />
      </UiModeProvider>,
    );

    const handoverToggle = screen.getByTestId('direct-handover-toggle');
    const finishButton = screen.getByTestId('transfer-finish-button');
    expect(handoverToggle).toHaveAttribute('aria-expanded', 'false');
    expect(
      finishButton.compareDocumentPosition(handoverToggle) & Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBe(Node.DOCUMENT_POSITION_FOLLOWING);
  });

  it('reports partial L2 state with server hosts instead of HTTP 200 when confirmed and pending are mixed', () => {
    render(
      <UiModeProvider initialMode="expert">
        <TransferSuccessView
          bundleData={dummyBundleData}
          recipientId={recipientId}
          summary="20.00 Minuto"
          bundleId={bundleId}
          initialDepositedTo={1}
          initialRecipientDepositedTo={1}
          l2Dispatch={[
            {
              localInstanceId: 'inst-1',
              status: 'confirmed',
              httpStatus: 200,
              serverUrl: 'https://server-a.example/sync.php',
            },
            {
              localInstanceId: 'inst-2',
              status: 'pending',
              httpStatus: null,
              serverUrl: 'https://server-b.example/sync.php',
            },
          ]}
          onDone={vi.fn()}
        />
      </UiModeProvider>,
    );

    const card = screen.getByTestId('l2-protection-card');
    expect(card).toHaveAttribute('data-l2-state', 'partial');
    expect(card).toHaveTextContent('server-a.example');
    expect(card).toHaveTextContent('server-b.example');
    expect(card).not.toHaveTextContent('HTTP 200');
  });

  it('prioritizes conflicted L2 state over confirmed entries', () => {
    render(
      <UiModeProvider initialMode="expert">
        <TransferSuccessView
          bundleData={dummyBundleData}
          recipientId={recipientId}
          summary="20.00 Minuto"
          bundleId={bundleId}
          initialDepositedTo={1}
          initialRecipientDepositedTo={1}
          l2Dispatch={[
            {
              localInstanceId: 'inst-ok',
              status: 'confirmed',
              httpStatus: 200,
              serverUrl: 'https://server-a.example/sync.php',
            },
            {
              localInstanceId: 'inst-conflict',
              status: 'conflicted',
              httpStatus: 409,
              serverUrl: 'https://server-b.example/sync.php',
            },
          ]}
          onDone={vi.fn()}
        />
      </UiModeProvider>,
    );

    expect(screen.getByTestId('l2-protection-card')).toHaveAttribute('data-l2-state', 'conflicted');
  });

  it('distinguishes offline-only vouchers from past-retention skipped online protection', () => {
    const { rerender } = render(
      <UiModeProvider initialMode="expert">
        <TransferSuccessView
          bundleData={dummyBundleData}
          recipientId={recipientId}
          summary="30.00 Minuto"
          bundleId={bundleId}
          initialDepositedTo={1}
          initialRecipientDepositedTo={1}
          sourceCount={3}
          skippedL2PastRetention={false}
          l2Dispatch={[
            {
              localInstanceId: 'inst-1',
              status: 'confirmed',
              serverUrl: 'https://server-a.example/sync.php',
            },
          ]}
          onDone={vi.fn()}
        />
      </UiModeProvider>,
    );

    expect(screen.getByTestId('l2-unprotected-note').textContent).toMatch(/2.*offline/i);

    rerender(
      <UiModeProvider initialMode="expert">
        <TransferSuccessView
          bundleData={dummyBundleData}
          recipientId={recipientId}
          summary="20.00 Minuto"
          bundleId={bundleId}
          initialDepositedTo={1}
          initialRecipientDepositedTo={1}
          sourceCount={2}
          skippedL2PastRetention={true}
          l2Dispatch={[
            {
              localInstanceId: 'inst-1',
              status: 'confirmed',
              serverUrl: 'https://server-a.example/sync.php',
            },
          ]}
          onDone={vi.fn()}
        />
      </UiModeProvider>,
    );

    expect(screen.getByTestId('l2-unprotected-note').textContent).toMatch(/retention|Frist/i);
  });

  it('shows the address book link only once the payment is safely deposited or exported', async () => {
    const contactService = (await import('../../../services/contactService')).contactService;
    const contactsSpy = vi.spyOn(contactService, 'getContacts').mockResolvedValue([
      {
        did: recipientId,
        profile: {
          id: recipientId,
          firstName: 'Alice',
          lastName: 'Trusted',
        },
        tags: [],
        addedAt: '2026-01-01T00:00:00.000Z',
      },
    ]);
    const onOpenContact = vi.fn();

    try {
      const { rerender } = render(
        <UiModeProvider initialMode="expert">
          <TransferSuccessView
            bundleData={dummyBundleData}
            recipientId={recipientId}
            summary="10.00 Minuto"
            bundleId={bundleId}
            initialDepositedTo={0}
            onOpenContact={onOpenContact}
            onDone={vi.fn()}
          />
        </UiModeProvider>,
      );

      await waitFor(() => {
        expect(screen.getByText('Alice Trusted')).toBeInTheDocument();
      });
      expect(screen.queryByTestId('recipient-address-book-link')).not.toBeInTheDocument();

      rerender(
        <UiModeProvider initialMode="expert">
          <TransferSuccessView
            bundleData={dummyBundleData}
            recipientId={recipientId}
            summary="10.00 Minuto"
            bundleId={bundleId}
            initialDepositedTo={1}
            initialRecipientDepositedTo={1}
            onOpenContact={onOpenContact}
            onDone={vi.fn()}
          />
        </UiModeProvider>,
      );

      const link = await screen.findByTestId('recipient-address-book-link');
      fireEvent.click(link);
      expect(onOpenContact).toHaveBeenCalledWith(recipientId);
    } finally {
      contactsSpy.mockRestore();
    }
  });

  it('uses honest pending L2 label when deposited and avoids offline-handover label for skipped retention only', () => {
    const { rerender } = render(
      <UiModeProvider initialMode="expert">
        <TransferSuccessView
          bundleData={dummyBundleData}
          recipientId={recipientId}
          summary="10.00 Minuto"
          bundleId={bundleId}
          initialDepositedTo={1}
          initialRecipientDepositedTo={1}
          l2Dispatch={[
            {
              localInstanceId: 'inst-pending',
              status: 'pending',
              serverUrl: 'https://server-a.example/sync.php',
            },
          ]}
          onDone={vi.fn()}
        />
      </UiModeProvider>,
    );

    const card = screen.getByTestId('l2-protection-card');
    expect(card).toHaveAttribute('data-l2-state', 'pending');
    expect(card).toHaveTextContent(/Online Protection Pending|Online-Schutz ausstehend/i);
    expect(card).not.toHaveTextContent(/Ready for Offline Handover|Bereit zur Offline-Übergabe/i);

    rerender(
      <UiModeProvider initialMode="expert">
        <TransferSuccessView
          bundleData={dummyBundleData}
          recipientId={recipientId}
          summary="10.00 Minuto"
          bundleId={bundleId}
          initialDepositedTo={1}
          initialRecipientDepositedTo={1}
          sourceCount={1}
          skippedL2PastRetention={true}
          l2Dispatch={[]}
          onDone={vi.fn()}
        />
      </UiModeProvider>,
    );

    expect(screen.getByTestId('l2-unprotected-note').textContent).toMatch(/retention|Frist/i);
    expect(screen.getByTestId('l2-protection-card')).not.toHaveTextContent(
      /Ready for Offline Handover|Bereit zur Offline-Übergabe/i,
    );
  });

  it('switches the offline finish button label back to Back to Overview after saving the file', async () => {
    vi.mocked(save).mockResolvedValueOnce('/tmp/saved.transfer');

    render(
      <UiModeProvider initialMode="simple">
        <TransferSuccessView
          bundleData={dummyBundleData}
          recipientId={recipientId}
          summary="10.00 Minuto"
          bundleId={bundleId}
          initialDepositedTo={0}
          onDone={vi.fn()}
        />
      </UiModeProvider>,
    );

    expect(screen.getByTestId('transfer-finish-button')).toHaveTextContent(
      /Hand Over Later|Später weitergeben/i,
    );

    fireEvent.click(screen.getByTestId('save-transfer-file-button'));
    await waitFor(() => {
      expect(screen.getByTestId('transfer-finish-button')).toHaveTextContent(
        /Back to Overview|Zurück zur Übersicht/i,
      );
    });
    expect(screen.getByTestId('transfer-finish-button')).not.toHaveTextContent(
      /Hand Over Later|Später weitergeben/i,
    );
  });

  it('switches live from pending retry card to confirmed receipt when POST_INBOX_UPDATED fires', async () => {
    vi.mocked(transferService.getHistory).mockResolvedValueOnce([]);
    vi.mocked(postService.getPostInboxSummary).mockResolvedValueOnce({
      pendingSignRequests: [],
      pendingWotHandshakes: [],
      pendingPaymentRequests: [],
      messageThreads: [],
      unacknowledgedPayments: [],
      unsupportedMessages: [],
      pendingTolerancePayments: [],
      pendingNonContactPayments: [],
      mutedPostSenders: [],
    });

    render(
      <UiModeProvider initialMode="simple">
        <TransferSuccessView
          bundleData={dummyBundleData}
          recipientId={recipientId}
          summary="10.00 Minuto"
          bundleId={bundleId}
          initialDepositedTo={0}
          depositError="Too many unconfirmed messages"
          onDone={vi.fn()}
        />
      </UiModeProvider>,
    );

    expect(await screen.findByTestId('post-deposit-retry-card')).toBeInTheDocument();

    vi.mocked(transferService.getHistory).mockResolvedValueOnce([
      {
        id: 'tx-live-ack',
        timestamp: '2026-12-24T00:22:35Z',
        direction: 'sent',
        recipientId,
        summableAmounts: { Minuto: '10.00' },
        countableItems: {},
        involvedVouchers: [],
        bundleId,
        bundleData: [],
        acknowledgedAt: 1798068155,
      },
    ]);
    emitAppEvent(APP_EVENTS.POST_INBOX_UPDATED);

    await waitFor(() => {
      expect(screen.getByTestId('post-deposit-success-card')).toBeInTheDocument();
    });
    expect(screen.queryByTestId('post-deposit-retry-card')).not.toBeInTheDocument();
    expect(screen.getByTestId('post-deposit-success-card')).toHaveTextContent(
      /Receipt confirmed|Empfang bestätigt/i,
    );
  });

  it('switches from pending to deposited on mount when background sync already deposited the bundle', async () => {
    vi.mocked(transferService.getHistory).mockResolvedValueOnce([]);
    vi.mocked(postService.getPostInboxSummary).mockResolvedValueOnce({
      pendingSignRequests: [],
      pendingWotHandshakes: [],
      pendingPaymentRequests: [],
      messageThreads: [],
      unacknowledgedPayments: [bundleId],
      unsupportedMessages: [],
      pendingTolerancePayments: [],
      pendingNonContactPayments: [],
      mutedPostSenders: [],
    });

    render(
      <UiModeProvider initialMode="simple">
        <TransferSuccessView
          bundleData={dummyBundleData}
          recipientId={recipientId}
          summary="10.00 Minuto"
          bundleId={bundleId}
          initialDepositedTo={0}
          depositError="Too many unconfirmed messages"
          onDone={vi.fn()}
        />
      </UiModeProvider>,
    );

    await waitFor(() => {
      expect(screen.getByTestId('post-deposit-success-card')).toBeInTheDocument();
    });
    expect(screen.queryByTestId('post-deposit-retry-card')).not.toBeInTheDocument();
  });

  it('shows receipt confirmed state when manual retry reports acknowledged', async () => {
    vi.mocked(postService.depositTransferToPost).mockResolvedValueOnce({
      depositedTo: 1,
      recipientDepositedTo: 1,
      msgId: '',
      deliveryStatus: 'acknowledged',
      errors: [],
    });

    render(
      <UiModeProvider initialMode="simple">
        <TransferSuccessView
          bundleData={dummyBundleData}
          recipientId={recipientId}
          summary="10.00 Minuto"
          bundleId={bundleId}
          initialDepositedTo={0}
          onDone={vi.fn()}
        />
      </UiModeProvider>,
    );

    fireEvent.click(await screen.findByTestId('retry-deposit-button'));

    await waitFor(() => {
      expect(screen.getByTestId('post-deposit-success-card')).toBeInTheDocument();
    });
    expect(screen.queryByTestId('post-deposit-retry-card')).not.toBeInTheDocument();
    expect(screen.getByTestId('post-deposit-success-card')).toHaveTextContent(
      /Receipt confirmed|Empfang bestätigt/i,
    );
  });

  it('keeps offline export collapsed with calm finish button on temporary auto-retry 507 errors', async () => {
    render(
      <UiModeProvider initialMode="simple">
        <TransferSuccessView
          bundleData={dummyBundleData}
          recipientId={recipientId}
          summary="10.00 Minuto"
          bundleId={bundleId}
          initialDepositedTo={0}
          depositError="error.sync.ticketQuotaExceeded"
          onDone={vi.fn()}
        />
      </UiModeProvider>,
    );

    expect(screen.queryByTestId('not-deposited-prominent-share')).not.toBeInTheDocument();
    expect(screen.getByTestId('direct-handover-toggle')).toBeInTheDocument();
    expect(screen.getByTestId('transfer-finish-button')).toHaveTextContent(
      /Back to overview|Zurück zur Übersicht/i,
    );
  });

  it('keeps offline export collapsed on multi-server joined temporary auto-retry errors', async () => {
    render(
      <UiModeProvider initialMode="simple">
        <TransferSuccessView
          bundleData={dummyBundleData}
          recipientId={recipientId}
          summary="10.00 Minuto"
          bundleId={bundleId}
          initialDepositedTo={0}
          depositError="error.sync.ticketQuotaExceeded; error.sync.openTokenQuotaExceeded"
          onDone={vi.fn()}
        />
      </UiModeProvider>,
    );

    expect(screen.queryByTestId('not-deposited-prominent-share')).not.toBeInTheDocument();
    expect(screen.getByTestId('direct-handover-toggle')).toBeInTheDocument();
    expect(screen.getByTestId('transfer-finish-button')).toHaveTextContent(
      /Back to overview|Zurück zur Übersicht/i,
    );
  });

  it('keeps offline export prominent when no recipient postbox address is available', async () => {
    render(
      <UiModeProvider initialMode="simple">
        <TransferSuccessView
          bundleData={dummyBundleData}
          recipientId={recipientId}
          summary="10.00 Minuto"
          bundleId={bundleId}
          initialDepositedTo={0}
          depositError="error.sync.noRecipientAddress"
          onDone={vi.fn()}
        />
      </UiModeProvider>,
    );

    expect(screen.getByTestId('not-deposited-prominent-share')).toBeInTheDocument();
    expect(screen.getByTestId('transfer-finish-button')).toHaveTextContent(
      /later|Später/i,
    );
  });
});
