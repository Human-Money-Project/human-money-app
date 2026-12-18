import { describe, it, expect } from 'vitest';
import { hasMixedOnlineBackends } from '../useVoucherSelection';
import type { VoucherSummary } from '../../types';

function makeSummary(
  id: string,
  l2BackendKind?: 'none' | 'sync_lock' | 'hmnn',
): VoucherSummary {
  return {
    localInstanceId: id,
    status: 'active',
    validUntil: '2028-01-01',
    creatorId: 'did:key:zAlice',
    description: '',
    currentAmount: '10',
    unit: 'Taler',
    rawStandardName: 'FreeTaler',
    voucherStandardUuid: 'std-1',
    transactionCount: 1,
    signaturesCount: 1,
    hasCollateral: false,
    isTestVoucher: false,
    displayCurrency: 'Taler',
    displayStandardName: 'FreeTaler',
    allowPartialTransfers: true,
    hasLayer2Anchor: l2BackendKind === 'sync_lock' || l2BackendKind === 'hmnn',
    ...(l2BackendKind ? { l2BackendKind } : {}),
  };
}

describe('hasMixedOnlineBackends (B7 Tier-1..3 rules)', () => {
  it('allows Tier-1 homogeneous pools (sync_lock, hmnn, or offline only)', () => {
    expect(hasMixedOnlineBackends([makeSummary('a', 'sync_lock'), makeSummary('b', 'sync_lock')])).toBe(false);
    expect(hasMixedOnlineBackends([makeSummary('c', 'hmnn'), makeSummary('d', 'hmnn')])).toBe(false);
    expect(hasMixedOnlineBackends([makeSummary('e', 'none'), makeSummary('f')])).toBe(false);
  });

  it('allows Tier-2 combination of 1 online backend with offline vouchers', () => {
    expect(hasMixedOnlineBackends([makeSummary('a', 'sync_lock'), makeSummary('e', 'none')])).toBe(false);
    expect(hasMixedOnlineBackends([makeSummary('c', 'hmnn'), makeSummary('f', 'none')])).toBe(false);
  });

  it('blocks Tier-3 manual mixing of sync_lock and hmnn vouchers in one bundle', () => {
    expect(hasMixedOnlineBackends([makeSummary('a', 'sync_lock'), makeSummary('c', 'hmnn')])).toBe(true);
    expect(
      hasMixedOnlineBackends([
        makeSummary('e', 'none'),
        makeSummary('a', 'sync_lock'),
        makeSummary('c', 'hmnn'),
      ]),
    ).toBe(true);
  });
});
