import { render, act, waitFor } from '@testing-library/react';
import { describe, it, expect, beforeEach, vi } from 'vitest';
import { SessionProvider, useSession } from '../SessionContext';
import { marketService } from '../../services/marketService';
import { rateLimitManager } from '../../sync/rateLimitManager';
import { dispatchBackupUpdated } from '../../sync/syncBridge';
import type {
  FrontendMyMarketProfile,
  FrontendPublicSyncInfo,
  FrontendSyncConnectStatus,
} from '../../types/market';
import { APP_EVENTS } from '../../utils/appEvents';
import {
  APP_NOTICES_UPDATED_EVENT,
  SYNC_CONNECT_STATUS_EVENT,
  SYNC_STATUS_UPDATED_EVENT,
  TRANSIENT_SYNC_TOAST_EVENT,
} from '../../utils/syncEvents';

const eventListeners = new Map<string, (ev: { payload: unknown }) => void>();

vi.mock('@tauri-apps/api/event', () => ({
  listen: vi.fn((event: string, cb: (ev: { payload: unknown }) => void) => {
    eventListeners.set(event, cb);
    return Promise.resolve(() => {
      eventListeners.delete(event);
    });
  }),
}));

vi.mock('@tauri-apps/api/app', () => ({
  getVersion: vi.fn().mockResolvedValue('0.5.16'),
}));

vi.mock('../../services/authService', () => ({
  authService: {
    getSessionStatus: vi.fn().mockResolvedValue({
      isUnlocked: false,
      hasCachedSession: false,
      accessMode: 'full',
      baseAccessMode: 'full',
    }),
    lockSession: vi.fn().mockResolvedValue(undefined),
    refreshSessionActivity: vi.fn().mockResolvedValue(undefined),
  },
}));

vi.mock('../../services/settingsService', () => ({
  settingsService: {
    getConfig: vi.fn().mockResolvedValue(null),
  },
}));

vi.mock('../../services/marketService', () => ({
  marketService: {
    recheckPendingPublicSyncs: vi.fn().mockResolvedValue([]),
    getSyncConnectStatus: vi.fn().mockResolvedValue(null),
    getMyMarketProfile: vi.fn().mockResolvedValue(null),
  },
}));

vi.mock('../../sync/syncBridge', () => ({
  updateNetworkStatus: vi.fn().mockResolvedValue(undefined),
  wakeSyncCoordinator: vi.fn().mockResolvedValue(undefined),
  triggerAutoBackup: vi.fn(),
  dispatchBackupUpdated: vi.fn(),
  afterWalletMutation: vi.fn(),
  runSyncBackupPass: vi.fn().mockResolvedValue(null),
  runPostSyncPass: vi.fn().mockResolvedValue(undefined),
}));

vi.mock('../../hooks/useWindowTitleSync', () => ({
  useWindowTitleSync: vi.fn(),
}));

vi.mock('../../hooks/useIntegrityCheck', () => ({
  useIntegrityCheck: () => ({
    integrityReport: null,
    checkIntegrity: vi.fn().mockResolvedValue(undefined),
    resetIntegrity: vi.fn(),
  }),
}));

describe('SessionContext Tauri event bridge', () => {
  beforeEach(() => {
    eventListeners.clear();
    vi.clearAllMocks();
    vi.mocked(marketService.recheckPendingPublicSyncs).mockResolvedValue([]);
    vi.mocked(marketService.getSyncConnectStatus).mockImplementation(
      () => new Promise<FrontendSyncConnectStatus>(() => {}),
    );
    vi.mocked(marketService.getMyMarketProfile).mockImplementation(
      () => new Promise<FrontendMyMarketProfile>(() => {}),
    );
  });

  it('S10-X4: emits POST_INBOX_UPDATED, SYNC_COMPLETED, and WOT_UPDATED when humoco://post-synced reports importedWotLists > 0', async () => {
    render(
      <SessionProvider>
        <div />
      </SessionProvider>
    );

    await waitFor(() => {
      expect(eventListeners.has('humoco://post-synced')).toBe(true);
    });

    const received: string[] = [];
    const onPost = () => received.push(APP_EVENTS.POST_INBOX_UPDATED);
    const onSync = () => received.push(APP_EVENTS.SYNC_COMPLETED);
    const onWot = () => received.push(APP_EVENTS.WOT_UPDATED);
    window.addEventListener(APP_EVENTS.POST_INBOX_UPDATED, onPost);
    window.addEventListener(APP_EVENTS.SYNC_COMPLETED, onSync);
    window.addEventListener(APP_EVENTS.WOT_UPDATED, onWot);

    try {
      await act(async () => {
        eventListeners.get('humoco://post-synced')!({
          payload: {
            uploadedTo: 0,
            polledSyncs: 1,
            importedPayments: 0,
            importedReceipts: 0,
            importedSignatures: 0,
            newSignRequests: 0,
            newWotHandshakes: 0,
            importedWotLists: 1,
            newMessageThreads: 0,
            newThreadMessages: 0,
            prunedBoxes: 0,
            errors: [],
          },
        });
      });

      expect(received).toContain(APP_EVENTS.POST_INBOX_UPDATED);
      expect(received).toContain(APP_EVENTS.SYNC_COMPLETED);
      expect(received).toContain(APP_EVENTS.WOT_UPDATED);
    } finally {
      window.removeEventListener(APP_EVENTS.POST_INBOX_UPDATED, onPost);
      window.removeEventListener(APP_EVENTS.SYNC_COMPLETED, onSync);
      window.removeEventListener(APP_EVENTS.WOT_UPDATED, onWot);
    }
  });

  it('S09-X3: triggers notifySyncStatusUpdated and SYNC_COMPLETED when humoco://market-synced reports revokedOwnSyncs', async () => {
    render(
      <SessionProvider>
        <div />
      </SessionProvider>
    );

    await waitFor(() => {
      expect(eventListeners.has('humoco://market-synced')).toBe(true);
    });

    const syncCompletedSources: Array<string | undefined> = [];
    let syncStatusUpdatedCount = 0;
    const onSyncStatus = () => {
      syncStatusUpdatedCount += 1;
    };
    const onSyncCompleted = (ev: Event) => {
      syncCompletedSources.push((ev as CustomEvent<{ source?: string } | undefined>).detail?.source);
    };
    window.addEventListener(SYNC_STATUS_UPDATED_EVENT, onSyncStatus);
    window.addEventListener(APP_EVENTS.SYNC_COMPLETED, onSyncCompleted);

    try {
      await act(async () => {
        eventListeners.get('humoco://market-synced')!({
          payload: {
            uploadedTo: 0,
            polledSyncs: 0,
            importedCards: 0,
            importedWotLists: 0,
            revokedOwnSyncs: [
              {
                writeUrl: 'https://revoked.example/sync.php',
                readUrl: 'https://revoked.example/data',
                dropPub: 'aa'.repeat(32),
                status: 'revoked',
              },
            ],
            errors: [],
          },
        });
      });

      expect(syncStatusUpdatedCount).toBe(1);
      expect(syncCompletedSources).toContain('market');
    } finally {
      window.removeEventListener(SYNC_STATUS_UPDATED_EVENT, onSyncStatus);
      window.removeEventListener(APP_EVENTS.SYNC_COMPLETED, onSyncCompleted);
    }
  });

  it('bridges humoco://backup-updated, humoco://sync-status-updated with retryAfterSecs cooldown, and humoco://conflicts-updated', async () => {
    rateLimitManager.clearCooldown();
    render(
      <SessionProvider>
        <div />
      </SessionProvider>
    );

    await waitFor(() => {
      expect(eventListeners.has('humoco://backup-updated')).toBe(true);
      expect(eventListeners.has('humoco://sync-status-updated')).toBe(true);
      expect(eventListeners.has('humoco://conflicts-updated')).toBe(true);
    });

    let syncUpdated = 0;
    let conflictsUpdated = 0;
    const onSyncStatus = () => {
      syncUpdated += 1;
    };
    const onConflicts = () => {
      conflictsUpdated += 1;
    };
    window.addEventListener(SYNC_STATUS_UPDATED_EVENT, onSyncStatus);
    window.addEventListener(APP_EVENTS.CONFLICTS_UPDATED, onConflicts);

    try {
      await act(async () => {
        eventListeners.get('humoco://backup-updated')!({ payload: { dirty: false } });
        eventListeners.get('humoco://sync-status-updated')!({ payload: { retryAfterSecs: 45 } });
        eventListeners.get('humoco://conflicts-updated')!({ payload: null });
      });

      expect(dispatchBackupUpdated).toHaveBeenCalledWith({ dirty: false });
      expect(syncUpdated).toBe(1);
      expect(conflictsUpdated).toBe(1);
      expect(rateLimitManager.isCoolingDown()).toBe(true);
      expect(rateLimitManager.getRemainingSeconds()).toBeGreaterThanOrEqual(40);
    } finally {
      rateLimitManager.clearCooldown();
      window.removeEventListener(SYNC_STATUS_UPDATED_EVENT, onSyncStatus);
      window.removeEventListener(APP_EVENTS.CONFLICTS_UPDATED, onConflicts);
    }
  });

  it('does not emit POST_INBOX_UPDATED or SYNC_COMPLETED when humoco://post-synced has zero inbox changes', async () => {
    render(
      <SessionProvider>
        <div />
      </SessionProvider>
    );

    await waitFor(() => {
      expect(eventListeners.has('humoco://post-synced')).toBe(true);
    });

    const received: string[] = [];
    const onPost = () => received.push(APP_EVENTS.POST_INBOX_UPDATED);
    const onSync = () => received.push(APP_EVENTS.SYNC_COMPLETED);
    const onNotices = () => received.push(APP_NOTICES_UPDATED_EVENT);
    window.addEventListener(APP_EVENTS.POST_INBOX_UPDATED, onPost);
    window.addEventListener(APP_EVENTS.SYNC_COMPLETED, onSync);
    window.addEventListener(APP_NOTICES_UPDATED_EVENT, onNotices);

    try {
      await act(async () => {
        eventListeners.get('humoco://post-synced')!({
          payload: {
            uploadedTo: 0,
            polledSyncs: 0,
            importedPayments: 0,
            importedReceipts: 0,
            importedSignatures: 0,
            newSignRequests: 0,
            newWotHandshakes: 0,
            importedWotLists: 0,
            newMessageThreads: 0,
            newThreadMessages: 0,
            prunedBoxes: 0,
            errors: [],
          },
        });
      });

      expect(received).toEqual([]);

      await act(async () => {
        eventListeners.get('humoco://post-synced')!({
          payload: {
            uploadedTo: 0,
            polledSyncs: 1,
            importedPayments: 0,
            importedReceipts: 0,
            importedSignatures: 0,
            newSignRequests: 0,
            newWotHandshakes: 0,
            importedWotLists: 0,
            newMessageThreads: 0,
            newThreadMessages: 0,
            prunedBoxes: 0,
            errors: [],
          },
        });
      });

      expect(received).toEqual([APP_NOTICES_UPDATED_EVENT]);
    } finally {
      window.removeEventListener(APP_EVENTS.POST_INBOX_UPDATED, onPost);
      window.removeEventListener(APP_EVENTS.SYNC_COMPLETED, onSync);
      window.removeEventListener(APP_NOTICES_UPDATED_EVENT, onNotices);
    }
  });

  it('emits CONTACTS_UPDATED without POST_INBOX_UPDATED when humoco://post-synced reports only updatedContactSyncs > 0', async () => {
    render(
      <SessionProvider>
        <div />
      </SessionProvider>
    );

    await waitFor(() => {
      expect(eventListeners.has('humoco://post-synced')).toBe(true);
    });

    const received: string[] = [];
    const onPost = () => received.push(APP_EVENTS.POST_INBOX_UPDATED);
    const onSync = () => received.push(APP_EVENTS.SYNC_COMPLETED);
    const onContacts = () => received.push(APP_EVENTS.CONTACTS_UPDATED);
    window.addEventListener(APP_EVENTS.POST_INBOX_UPDATED, onPost);
    window.addEventListener(APP_EVENTS.SYNC_COMPLETED, onSync);
    window.addEventListener(APP_EVENTS.CONTACTS_UPDATED, onContacts);

    try {
      await act(async () => {
        eventListeners.get('humoco://post-synced')!({
          payload: {
            uploadedTo: 0,
            polledSyncs: 1,
            importedPayments: 0,
            importedReceipts: 0,
            importedSignatures: 0,
            newSignRequests: 0,
            newWotHandshakes: 0,
            importedWotLists: 0,
            newMessageThreads: 0,
            newThreadMessages: 0,
            updatedContactSyncs: 1,
            prunedBoxes: 0,
            errors: [],
          },
        });
      });

      expect(received).toEqual([APP_EVENTS.CONTACTS_UPDATED]);
    } finally {
      window.removeEventListener(APP_EVENTS.POST_INBOX_UPDATED, onPost);
      window.removeEventListener(APP_EVENTS.SYNC_COMPLETED, onSync);
      window.removeEventListener(APP_EVENTS.CONTACTS_UPDATED, onContacts);
    }
  });

  it('emits POST_INBOX_UPDATED, SYNC_COMPLETED, and APP_NOTICES_UPDATED when humoco://post-synced reports newUnsupportedMessages > 0', async () => {
    render(
      <SessionProvider>
        <div />
      </SessionProvider>
    );

    await waitFor(() => {
      expect(eventListeners.has('humoco://post-synced')).toBe(true);
    });

    const received: string[] = [];
    const onPost = () => received.push(APP_EVENTS.POST_INBOX_UPDATED);
    const onSync = () => received.push(APP_EVENTS.SYNC_COMPLETED);
    const onNotices = () => received.push(APP_NOTICES_UPDATED_EVENT);
    window.addEventListener(APP_EVENTS.POST_INBOX_UPDATED, onPost);
    window.addEventListener(APP_EVENTS.SYNC_COMPLETED, onSync);
    window.addEventListener(APP_NOTICES_UPDATED_EVENT, onNotices);

    try {
      await act(async () => {
        eventListeners.get('humoco://post-synced')!({
          payload: {
            uploadedTo: 0,
            polledSyncs: 1,
            importedPayments: 0,
            importedReceipts: 0,
            importedSignatures: 0,
            newSignRequests: 0,
            newWotHandshakes: 0,
            importedWotLists: 0,
            newMessageThreads: 0,
            newThreadMessages: 0,
            newUnsupportedMessages: 1,
            prunedBoxes: 0,
            errors: [],
          },
        });
      });

      expect(received).toContain(APP_EVENTS.POST_INBOX_UPDATED);
      expect(received).toContain(APP_EVENTS.SYNC_COMPLETED);
      expect(received).toContain(APP_NOTICES_UPDATED_EVENT);
    } finally {
      window.removeEventListener(APP_EVENTS.POST_INBOX_UPDATED, onPost);
      window.removeEventListener(APP_EVENTS.SYNC_COMPLETED, onSync);
      window.removeEventListener(APP_NOTICES_UPDATED_EVENT, onNotices);
    }
  });

  it('emits MARKET_CARD_UPDATED, CONTACTS_UPDATED, and WOT_UPDATED selectively on humoco://market-synced', async () => {
    render(
      <SessionProvider>
        <div />
      </SessionProvider>
    );

    await waitFor(() => {
      expect(eventListeners.has('humoco://market-synced')).toBe(true);
    });

    const received: string[] = [];
    const onCard = () => received.push(APP_EVENTS.MARKET_CARD_UPDATED);
    const onContacts = () => received.push(APP_EVENTS.CONTACTS_UPDATED);
    const onWot = () => received.push(APP_EVENTS.WOT_UPDATED);
    const onSync = () => received.push(APP_EVENTS.SYNC_COMPLETED);
    window.addEventListener(APP_EVENTS.MARKET_CARD_UPDATED, onCard);
    window.addEventListener(APP_EVENTS.CONTACTS_UPDATED, onContacts);
    window.addEventListener(APP_EVENTS.WOT_UPDATED, onWot);
    window.addEventListener(APP_EVENTS.SYNC_COMPLETED, onSync);

    try {
      await act(async () => {
        eventListeners.get('humoco://market-synced')!({
          payload: {
            uploadedTo: 0,
            polledSyncs: 0,
            importedCards: 0,
            newAds: 1,
            importedWotLists: 0,
            errors: [],
          },
        });
      });

      expect(received).toEqual([APP_EVENTS.MARKET_CARD_UPDATED]);
      received.length = 0;

      await act(async () => {
        eventListeners.get('humoco://market-synced')!({
          payload: {
            uploadedTo: 0,
            polledSyncs: 1,
            importedCards: 1,
            newAds: 0,
            importedWotLists: 1,
            errors: [],
          },
        });
      });

      expect(received).toContain(APP_EVENTS.MARKET_CARD_UPDATED);
      expect(received).toContain(APP_EVENTS.CONTACTS_UPDATED);
      expect(received).toContain(APP_EVENTS.WOT_UPDATED);
      expect(received).toContain(APP_EVENTS.SYNC_COMPLETED);
      received.length = 0;

      await act(async () => {
        eventListeners.get('humoco://market-synced')!({
          payload: {
            uploadedTo: 0,
            polledSyncs: 1,
            importedCards: 0,
            appliedTombstones: 1,
            newAds: 0,
            importedWotLists: 0,
            errors: [],
          },
        });
      });

      expect(received).toContain(APP_EVENTS.MARKET_CARD_UPDATED);
      expect(received).toContain(APP_EVENTS.SYNC_COMPLETED);
      expect(received).toContain(APP_EVENTS.CONTACTS_UPDATED);
      expect(received).not.toContain(APP_EVENTS.WOT_UPDATED);
    } finally {
      window.removeEventListener(APP_EVENTS.MARKET_CARD_UPDATED, onCard);
      window.removeEventListener(APP_EVENTS.CONTACTS_UPDATED, onContacts);
      window.removeEventListener(APP_EVENTS.WOT_UPDATED, onWot);
      window.removeEventListener(APP_EVENTS.SYNC_COMPLETED, onSync);
    }
  });

  it('cleans up all registered Tauri event listeners on unmount', async () => {
    const { unmount } = render(
      <SessionProvider>
        <div />
      </SessionProvider>
    );

    await waitFor(() => {
      expect(eventListeners.size).toBe(7);
    });

    unmount();
    expect(eventListeners.size).toBe(0);
  });

  it('triggers immediate security lockdown and SESSION_LOCKED on humoco://security-lockdown for handover, clone, and fork', async () => {
    let latestSession: ReturnType<typeof useSession> | null = null;
    function Observer() {
      latestSession = useSession();
      return null;
    }

    render(
      <SessionProvider>
        <Observer />
      </SessionProvider>
    );

    await waitFor(() => {
      expect(eventListeners.has('humoco://security-lockdown')).toBe(true);
    });

    const lockedEvents: number[] = [];
    const onLocked = () => lockedEvents.push(lockedEvents.length + 1);
    window.addEventListener(APP_EVENTS.SESSION_LOCKED, onLocked);

    try {
      await act(async () => {
        eventListeners.get('humoco://security-lockdown')!({
          payload: { reason: 'unknown_reason' },
        });
      });
      expect(latestSession!.isForkLocked).toBe(false);
      expect(latestSession!.lockdownKind).toBeNull();
      expect(lockedEvents.length).toBe(0);

      await act(async () => {
        eventListeners.get('humoco://security-lockdown')!({
          payload: { reason: 'handover', targetEpoch: 4, isSeedRecovery: true },
        });
      });
      expect(latestSession!.isForkLocked).toBe(true);
      expect(latestSession!.lockdownKind).toBe('handover');
      expect(latestSession!.lockdownDetails).toEqual({ targetEpoch: 4, isSeedRecovery: true });
      expect(lockedEvents.length).toBe(1);

      await act(async () => {
        eventListeners.get('humoco://security-lockdown')!({
          payload: { reason: 'clone' },
        });
      });
      expect(latestSession!.lockdownKind).toBe('clone');
      expect(lockedEvents.length).toBe(2);

      await act(async () => {
        eventListeners.get('humoco://security-lockdown')!({
          payload: { reason: 'fork' },
        });
      });
      expect(latestSession!.lockdownKind).toBe('fork');
      expect(lockedEvents.length).toBe(3);
    } finally {
      window.removeEventListener(APP_EVENTS.SESSION_LOCKED, onLocked);
    }
  });

  it('dispatches sync-status-updated and translated toasts on terminal humoco://sync-connect-progress events', async () => {
    const toasts: Array<{ message: string; subtitle?: string; variant?: string }> = [];
    let statusUpdatedCount = 0;
    const onToast = (e: Event) => {
      toasts.push((e as CustomEvent<{ message: string; subtitle?: string; variant?: string }>).detail);
    };
    const onStatusUpdated = () => {
      statusUpdatedCount += 1;
    };
    window.addEventListener('humoco:transient-sync-toast', onToast);
    window.addEventListener('humoco:sync-status-updated', onStatusUpdated);

    try {
      render(
        <SessionProvider>
          <div />
        </SessionProvider>
      );

      await waitFor(() => {
        expect(eventListeners.has('humoco://sync-connect-progress')).toBe(true);
      });
      const emitProgress = eventListeners.get('humoco://sync-connect-progress')!;

      await act(async () => {
        emitProgress({
          payload: {
            jobId: 10,
            phase: 'succeeded',
            serverHost: 'ok.example.org',
            attempt: 1,
            total: 1,
            highLoadFallback: false,
            isStarterSync: true,
          },
        });
      });

      expect(statusUpdatedCount).toBe(1);
      expect(toasts).toHaveLength(1);
      expect(toasts[0].variant).toBe('success');

      await act(async () => {
        emitProgress({
          payload: {
            jobId: 11,
            phase: 'failed',
            serverHost: 'pow.example.org',
            attempt: 1,
            total: 1,
            highLoadFallback: true,
            isStarterSync: true,
            errorCode: 'error.sync.powChallengeExpired',
            errorMessage: 'raw english fallback',
          },
        });
      });

      expect(toasts).toHaveLength(2);
      expect(toasts[1].variant).toBe('error');
      expect(toasts[1].subtitle).not.toBe('raw english fallback');

      await act(async () => {
        emitProgress({
          payload: {
            jobId: 12,
            phase: 'failed',
            serverHost: 'limit.example.org',
            registerUrl: 'https://limit.example.org/register',
            registrationGates: ['email', 'pow'],
            attempt: 1,
            total: 1,
            highLoadFallback: false,
            isStarterSync: true,
            errorCode: 'error.sync.dailyRegistrationLimit',
            errorMessage: 'Daily subnet registration limit reached on this postbox',
          },
        });
      });

      expect(toasts).toHaveLength(3);
      expect(toasts[2].variant).toBe('error');
      expect(toasts[2].subtitle).toBe(
        'Too many new accounts have already been registered from this network today. Try again tomorrow, switch networks briefly (e.g. mobile data instead of Wi-Fi), or choose another postbox.',
      );
      expect(toasts[2].subtitle).not.toContain('settings.syncConnectBgFailedTryEmail');
    } finally {
      window.removeEventListener('humoco:transient-sync-toast', onToast);
      window.removeEventListener('humoco:sync-status-updated', onStatusUpdated);
    }
  });

  it('dispatches sync-status-updated and toast when recheckPendingPublicSyncs resolves in the same session', async () => {
    const activated: FrontendPublicSyncInfo = {
      writeUrl: 'https://activated.example.org/sync.php',
      readUrl: 'https://activated.example.org/data',
      dropPub: 'bb'.repeat(32),
      accessPubkey: 'cc'.repeat(32),
      authorizedChannels: ['backup'],
    };
    vi.mocked(marketService.recheckPendingPublicSyncs).mockResolvedValueOnce([activated]);

    let sessionRef: ReturnType<typeof useSession> | null = null;
    function Observer() {
      sessionRef = useSession();
      return null;
    }

    const toasts: Array<{ message: string; variant?: string }> = [];
    let statusUpdatedCount = 0;
    const onToast = (e: Event) => {
      toasts.push((e as CustomEvent<{ message: string; variant?: string }>).detail);
    };
    const onStatus = () => {
      statusUpdatedCount += 1;
    };
    window.addEventListener(TRANSIENT_SYNC_TOAST_EVENT, onToast);
    window.addEventListener(SYNC_STATUS_UPDATED_EVENT, onStatus);

    try {
      render(
        <SessionProvider>
          <Observer />
        </SessionProvider>,
      );
      await waitFor(() => expect(sessionRef).not.toBeNull());

      await act(async () => {
        sessionRef!.notifyLogin('Alice', 'alice');
      });

      await act(async () => {
        window.dispatchEvent(new Event('focus'));
        await Promise.resolve();
      });

      await waitFor(() => {
        expect(statusUpdatedCount).toBe(1);
        expect(toasts).toHaveLength(1);
      });
      expect(toasts[0].variant).toBe('success');
      expect(marketService.recheckPendingPublicSyncs).toHaveBeenCalledTimes(1);
    } finally {
      window.removeEventListener(TRANSIENT_SYNC_TOAST_EVENT, onToast);
      window.removeEventListener(SYNC_STATUS_UPDATED_EVENT, onStatus);
    }
  });

  it('drops stale recheckPendingPublicSyncs result after logout and re-login (sessionGenRef guard)', async () => {
    let resolveRecheck!: (items: FrontendPublicSyncInfo[]) => void;
    vi.mocked(marketService.recheckPendingPublicSyncs).mockImplementationOnce(
      () =>
        new Promise<FrontendPublicSyncInfo[]>((resolve) => {
          resolveRecheck = resolve;
        }),
    );

    let sessionRef: ReturnType<typeof useSession> | null = null;
    function Observer() {
      sessionRef = useSession();
      return null;
    }

    const toasts: Array<{ message: string; variant?: string }> = [];
    let statusUpdatedCount = 0;
    const onToast = (e: Event) => {
      toasts.push((e as CustomEvent<{ message: string; variant?: string }>).detail);
    };
    const onStatus = () => {
      statusUpdatedCount += 1;
    };
    window.addEventListener(TRANSIENT_SYNC_TOAST_EVENT, onToast);
    window.addEventListener(SYNC_STATUS_UPDATED_EVENT, onStatus);

    try {
      render(
        <SessionProvider>
          <Observer />
        </SessionProvider>,
      );
      await waitFor(() => expect(sessionRef).not.toBeNull());

      await act(async () => {
        sessionRef!.notifyLogin('Alice', 'alice');
      });

      await act(async () => {
        window.dispatchEvent(new Event('focus'));
      });
      expect(marketService.recheckPendingPublicSyncs).toHaveBeenCalledTimes(1);

      await act(async () => {
        sessionRef!.notifyLogout();
      });
      await act(async () => {
        sessionRef!.notifyLogin('Bob', 'bob');
      });

      await act(async () => {
        resolveRecheck([
          {
            writeUrl: 'https://stale-alice.example.org/sync.php',
            readUrl: 'https://stale-alice.example.org/data',
            dropPub: 'dd'.repeat(32),
            accessPubkey: 'ee'.repeat(32),
            authorizedChannels: ['backup'],
          },
        ]);
        await Promise.resolve();
      });

      expect(statusUpdatedCount).toBe(0);
      expect(toasts).toHaveLength(0);
    } finally {
      window.removeEventListener(TRANSIENT_SYNC_TOAST_EVENT, onToast);
      window.removeEventListener(SYNC_STATUS_UPDATED_EVENT, onStatus);
    }
  });

  it('drops stale initial getSyncConnectStatus resolution after logout and re-login (sessionGenRef guard)', async () => {
    const resolvers: Array<(st: FrontendSyncConnectStatus) => void> = [];
    vi.mocked(marketService.getSyncConnectStatus).mockImplementation(
      () =>
        new Promise<FrontendSyncConnectStatus>((resolve) => {
          resolvers.push(resolve);
        }),
    );

    let sessionRef: ReturnType<typeof useSession> | null = null;
    function Observer() {
      sessionRef = useSession();
      return null;
    }

    const receivedStatuses: FrontendSyncConnectStatus[] = [];
    const onConnectStatus = (e: Event) => {
      receivedStatuses.push((e as CustomEvent<FrontendSyncConnectStatus>).detail);
    };
    window.addEventListener(SYNC_CONNECT_STATUS_EVENT, onConnectStatus);

    try {
      render(
        <SessionProvider>
          <Observer />
        </SessionProvider>,
      );
      await waitFor(() => expect(sessionRef).not.toBeNull());

      await act(async () => {
        sessionRef!.notifyLogin('Alice', 'alice');
      });
      await waitFor(() => expect(resolvers.length).toBe(1));

      await act(async () => {
        sessionRef!.notifyLogout();
      });
      await act(async () => {
        sessionRef!.notifyLogin('Bob', 'bob');
      });
      await waitFor(() => expect(resolvers.length).toBe(2));

      await act(async () => {
        resolvers[0]({
          jobId: 99,
          phase: 'probing',
          serverHost: 'alice-stale.example.org',
          attempt: 1,
          total: 1,
          highLoadFallback: false,
          isStarterSync: true,
        });
        await Promise.resolve();
      });

      expect(receivedStatuses).toHaveLength(0);

      await act(async () => {
        resolvers[1]({
          jobId: 100,
          phase: 'probing',
          serverHost: 'bob-fresh.example.org',
          attempt: 1,
          total: 1,
          highLoadFallback: false,
          isStarterSync: true,
        });
        await Promise.resolve();
      });

      expect(receivedStatuses).toHaveLength(1);
      expect(receivedStatuses[0].serverHost).toBe('bob-fresh.example.org');
    } finally {
      window.removeEventListener(SYNC_CONNECT_STATUS_EVENT, onConnectStatus);
    }
  });

  it('forwards humoco://sync-connect-progress phase cancelled without toast or sync-status-updated', async () => {
    const receivedStatuses: FrontendSyncConnectStatus[] = [];
    const toasts: Array<{ message: string }> = [];
    let statusUpdatedCount = 0;
    const onConnectStatus = (e: Event) => {
      receivedStatuses.push((e as CustomEvent<FrontendSyncConnectStatus>).detail);
    };
    const onToast = (e: Event) => {
      toasts.push((e as CustomEvent<{ message: string }>).detail);
    };
    const onStatusUpdated = () => {
      statusUpdatedCount += 1;
    };
    window.addEventListener(SYNC_CONNECT_STATUS_EVENT, onConnectStatus);
    window.addEventListener(TRANSIENT_SYNC_TOAST_EVENT, onToast);
    window.addEventListener(SYNC_STATUS_UPDATED_EVENT, onStatusUpdated);

    try {
      render(
        <SessionProvider>
          <div />
        </SessionProvider>,
      );

      await waitFor(() => {
        expect(eventListeners.has('humoco://sync-connect-progress')).toBe(true);
      });

      await act(async () => {
        eventListeners.get('humoco://sync-connect-progress')!({
          payload: {
            jobId: 12,
            phase: 'cancelled',
            serverHost: 'cancel.example.org',
            attempt: 1,
            total: 1,
            highLoadFallback: false,
            isStarterSync: true,
          },
        });
      });

      expect(receivedStatuses).toHaveLength(1);
      expect(receivedStatuses[0].phase).toBe('cancelled');
      expect(toasts).toHaveLength(0);
      expect(statusUpdatedCount).toBe(0);
    } finally {
      window.removeEventListener(SYNC_CONNECT_STATUS_EVENT, onConnectStatus);
      window.removeEventListener(TRANSIENT_SYNC_TOAST_EVENT, onToast);
      window.removeEventListener(SYNC_STATUS_UPDATED_EVENT, onStatusUpdated);
    }
  });
});
