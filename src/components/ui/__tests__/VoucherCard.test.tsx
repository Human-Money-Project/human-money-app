import { render, screen, fireEvent } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { VoucherCard } from '../VoucherCard';
import { UiModeProvider } from '../../../context/UiModeContext';
import type { VoucherSummary } from '../../../types';

const baseVoucher: VoucherSummary = {
  localInstanceId: 'v-1',
  voucherId: 'voucher-1',
  issuerId: 'did:key:zIssuer',
  creatorId: 'did:key:zCreator',
  creatorFirstName: 'Alice',
  creatorLastName: 'Meyer',
  displayStandardName: 'FreeTaler',
  rawStandardName: 'FreeTaler',
  displayCurrency: 'FT',
  currentAmount: '10',
  nominalAmount: '10',
  validUntil: '2027-12-31T00:00:00Z',
  status: 'active',
  isTestVoucher: false,
  allowPartialTransfers: true,
  isIssuer: false,
  isInRecovery: false,
  isQuarantined: false,
  trust: { status: 'known', trustLevel: 2, score: 100 },
  hasLayer2Anchor: true,
} as unknown as VoucherSummary;

describe('VoucherCard view-mode expand button', () => {
  it('renders an accessible toggle button with aria-expanded without making Card role=button', () => {
    const onToggleExpand = vi.fn();
    render(
      <UiModeProvider initialMode="simple">
        <VoucherCard voucher={baseVoucher} mode="view" isExpanded={false} onToggleExpand={onToggleExpand}>
          <div>Details</div>
        </VoucherCard>
      </UiModeProvider>,
    );

    const expandBtn = screen.getByTestId('voucher-card-expand-btn');
    expect(expandBtn).toHaveAttribute('aria-expanded', 'false');
    // Outer Card wrapper must not use role="button" when mode is "view"
    expect(expandBtn.closest('[role="button"]')).toBeNull();

    fireEvent.click(expandBtn);
    expect(onToggleExpand).toHaveBeenCalledWith('v-1');
  });
});
