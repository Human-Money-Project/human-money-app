import { describe, expect, it, vi, beforeEach } from 'vitest';
import type { TFunction } from 'i18next';
import { commitAndDepositTransfer } from '../sendTransferHelpers';
import { transferService } from '../../../services/transferService';
import type { ConfirmedTransferSnapshot } from '../sendTransferHelpers';
import type { CreateBundleResult } from '../../../services/transferService';

vi.mock('../../../services/transferService', () => ({
  transferService: {
    createBundle: vi.fn(),
  },
}));

vi.mock('../../../sync/syncBridge', () => ({
  runPostSyncPass: vi.fn().mockResolvedValue(undefined),
}));

describe('commitAndDepositTransfer', () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  it('forwards recipientSyncs and recipientOpenTokenB64 from humoco://contact snapshot into createBundle', async () => {
    const mockBundleResult: CreateBundleResult = {
      bundleData: [1, 2, 3],
      bundleId: 'b-1',
      involvedSourcesDetails: [],
      postDeposit: {
        depositedTo: 1,
        recipientDepositedTo: 1,
        msgId: 'm-1',
        deferredCount: 0,
        queuedForNextFlush: false,
        deliveryStatus: 'deposited_may_need_review',
        errors: [],
      },
    };
    vi.mocked(transferService.createBundle).mockResolvedValue(mockBundleResult);

    const snapshot: ConfirmedTransferSnapshot = {
      draftKey: 'draft-1',
      recipientId: 'did:key:z6MkhaXgBZDvotDkL5257faiztiGiC2QtKLGpbnnEGta2doK',
      selectedMap: new Map([['v-1', '10']]),
      selectionStats: { FT: { totalExact: '10', count: 1 } },
      notes: '',
      sendProfileName: false,
      customSenderName: '',
      privacyMode: null,
      sendCardOverride: null,
      recipientOpenTokenB64: 'BBBBBBBBBBBBBBBBBBBBBB',
      recipientSyncs: [
        {
          writeUrl: 'https://sync.example/sync.php',
          readUrl: '',
          dropPub: '',
          slotId: '00'.repeat(32),
          failCount: 0,
          status: 'unverified',
        },
      ],
      roundUpSummary: null,
    };

    const translate = ((key: string) => key) as unknown as TFunction;

    const res = await commitAndDepositTransfer({
      snapshot,
      voucherStandards: [],
      standardIdToUuidMap: new Map(),
      protectAction: async (fn) => fn('pw'),
      checkAndTriggerCooldown: () => false,
      translate,
    });

    expect(transferService.createBundle).toHaveBeenCalledWith(
      expect.objectContaining({
        recipientId: snapshot.recipientId,
        recipientOpenTokenB64: 'BBBBBBBBBBBBBBBBBBBBBB',
        recipientSyncs: snapshot.recipientSyncs,
        depositToPost: true,
      }),
    );
    expect(res?.depositedTo).toBe(1);
    expect(res?.depositError).toBeUndefined();
  });
});
