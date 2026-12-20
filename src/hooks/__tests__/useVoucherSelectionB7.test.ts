import { describe, it, expect } from 'vitest';
import { renderHook, act } from '@testing-library/react';
import { hasMixedOnlineBackends, useVoucherSelection } from '../useVoucherSelection';
import type { VoucherSummary } from '../../types';

function makeSummary(
  id: string,
  l2BackendKind?: 'none' | 'sync_lock' | 'hmnn',
  currentAmount = '10',
): VoucherSummary {
  return {
    localInstanceId: id,
    status: 'active',
    validUntil: '2028-01-01',
    creatorId: 'did:key:zAlice',
    description: '',
    currentAmount,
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

describe('useVoucherSelection.selectAmount (B7 automatic pool rules)', () => {
  it('prefers a single homogeneous pool over mixing online and offline', () => {
    const vouchers = [
      makeSummary('sl-1', 'sync_lock', '10'),
      makeSummary('hm-1', 'hmnn', '15'),
      makeSummary('off-1', 'none', '10'),
    ];
    const { result } = renderHook(() => useVoucherSelection(vouchers));
    act(() => {
      result.current.selectAmount(12, 'Taler', 2, false, 'std-1');
    });
    expect([...result.current.selectedMap.keys()]).toEqual(['hm-1']);
    expect(result.current.selectedMap.get('hm-1')).toBe('12.00');
  });

  it('never auto-mixes sync_lock and hmnn vouchers even when combined they cover the amount', () => {
    const vouchers = [
      makeSummary('sl-1', 'sync_lock', '10'),
      makeSummary('hm-1', 'hmnn', '10'),
    ];
    const { result } = renderHook(() => useVoucherSelection(vouchers));
    act(() => {
      result.current.selectAmount(15, 'Taler', 2, false, 'std-1');
    });
    const picked = vouchers.filter((v) => result.current.selectedMap.has(v.localInstanceId));
    expect(hasMixedOnlineBackends(picked)).toBe(false);
    expect(picked).toHaveLength(1);
    expect(picked[0].localInstanceId).toBe('sl-1');
  });

  it('combines at most one online backend with offline vouchers (Tier 2)', () => {
    const vouchers = [
      makeSummary('sl-1', 'sync_lock', '10'),
      makeSummary('hm-1', 'hmnn', '8'),
      makeSummary('off-1', 'none', '5'),
    ];
    const { result } = renderHook(() => useVoucherSelection(vouchers));
    act(() => {
      result.current.selectAmount(14, 'Taler', 2, false, 'std-1');
    });
    const picked = vouchers.filter((v) => result.current.selectedMap.has(v.localInstanceId));
    expect(hasMixedOnlineBackends(picked)).toBe(false);
    expect([...result.current.selectedMap.keys()]).toEqual(['sl-1', 'off-1']);
    expect(result.current.selectedMap.get('off-1')).toBe('4.00');
  });
});
