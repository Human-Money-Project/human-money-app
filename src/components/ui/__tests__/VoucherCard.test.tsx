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
  it('renders an accessible toggle button with aria-expanded without making Card role=button and stops propagation', () => {
    const onToggleExpand = vi.fn();
    const { rerender } = render(
      <UiModeProvider initialMode="simple">
        <VoucherCard voucher={baseVoucher} mode="view" isExpanded={false} onToggleExpand={onToggleExpand}>
          <div>Details</div>
        </VoucherCard>
      </UiModeProvider>,
    );

    const expandBtn = screen.getByTestId('voucher-card-expand-btn');
    expect(expandBtn).toHaveAttribute('aria-expanded', 'false');
    expect(expandBtn.closest('[role="button"]')).toBeNull();

    // Must stop propagation so Card.onClick does not also fire onToggleExpand twice.
    fireEvent.click(expandBtn);
    expect(onToggleExpand).toHaveBeenCalledTimes(1);
    expect(onToggleExpand).toHaveBeenCalledWith('v-1');

    rerender(
      <UiModeProvider initialMode="simple">
        <VoucherCard voucher={baseVoucher} mode="view" isExpanded={true} onToggleExpand={onToggleExpand}>
          <div>Details</div>
        </VoucherCard>
      </UiModeProvider>,
    );
    expect(screen.getByTestId('voucher-card-expand-btn')).toHaveAttribute('aria-expanded', 'true');
  });

  it('hides the expand button in selectable mode while keeping Card role=button', () => {
    const onToggleSelect = vi.fn();
    render(
      <UiModeProvider initialMode="simple">
        <VoucherCard voucher={baseVoucher} mode="select" isSelected={false} onToggleSelect={onToggleSelect} />
      </UiModeProvider>,
    );
    expect(screen.queryByTestId('voucher-card-expand-btn')).toBeNull();
    expect(screen.getAllByRole('button').some((el) => el.getAttribute('aria-pressed') === 'false')).toBe(true);
  });
});
