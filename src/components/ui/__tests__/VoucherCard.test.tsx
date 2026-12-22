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

  it('shows Online protection, Offline voucher, and Notary protection badges in simple mode including test vouchers, and hides on quarantined vouchers', () => {
    const { rerender } = render(
      <UiModeProvider initialMode="simple">
        <VoucherCard voucher={{ ...baseVoucher, l2BackendKind: 'sync_lock', hasLayer2Anchor: true }} mode="view" />
      </UiModeProvider>,
    );
    expect(screen.getByTestId('voucher-card-l2-badge')).toHaveAttribute('data-protection-kind', 'online_postbox');
    expect(screen.getByTestId('voucher-card-l2-badge')).toHaveTextContent(/Online protection|Online-Schutz/i);

    rerender(
      <UiModeProvider initialMode="simple">
        <VoucherCard voucher={{ ...baseVoucher, l2BackendKind: 'none', hasLayer2Anchor: false }} mode="view" />
      </UiModeProvider>,
    );
    expect(screen.getByTestId('voucher-card-l2-badge')).toHaveAttribute('data-protection-kind', 'offline_only');
    expect(screen.getByTestId('voucher-card-l2-badge')).toHaveTextContent(/Offline voucher|Offline-Gutschein/i);

    rerender(
      <UiModeProvider initialMode="simple">
        <VoucherCard voucher={{ ...baseVoucher, l2BackendKind: 'hmnn', hasLayer2Anchor: true }} mode="view" />
      </UiModeProvider>,
    );
    expect(screen.getByTestId('voucher-card-l2-badge')).toHaveAttribute('data-protection-kind', 'notary_cell');
    expect(screen.getByTestId('voucher-card-l2-badge')).toHaveTextContent(/Notary protection|Notar-Schutz/i);

    rerender(
      <UiModeProvider initialMode="simple">
        <VoucherCard voucher={{ ...baseVoucher, isTestVoucher: true, l2BackendKind: 'none', hasLayer2Anchor: false }} mode="view" />
      </UiModeProvider>,
    );
    expect(screen.getByTestId('voucher-card-l2-badge')).toHaveAttribute('data-protection-kind', 'offline_only');

    rerender(
      <UiModeProvider initialMode="simple">
        <VoucherCard voucher={{ ...baseVoucher, isTestVoucher: true, l2BackendKind: 'sync_lock', hasLayer2Anchor: true }} mode="view" />
      </UiModeProvider>,
    );
    expect(screen.getByTestId('voucher-card-l2-badge')).toHaveAttribute('data-protection-kind', 'online_postbox');

    rerender(
      <UiModeProvider initialMode="simple">
        <VoucherCard voucher={{ ...baseVoucher, status: 'quarantined', l2BackendKind: 'sync_lock', hasLayer2Anchor: true }} mode="view" />
      </UiModeProvider>,
    );
    expect(screen.queryByTestId('voucher-card-l2-badge')).not.toBeInTheDocument();

    rerender(
      <UiModeProvider initialMode="simple">
        <VoucherCard
          voucher={{
            ...baseVoucher,
            status: 'expired',
            l2BackendKind: 'sync_lock',
            hasLayer2Anchor: true,
            pastL2Retention: true,
          }}
          mode="view"
        />
      </UiModeProvider>,
    );
    expect(screen.getByTestId('voucher-card-l2-badge')).toHaveAttribute('data-protection-kind', 'protection_expired');
    expect(screen.getByTestId('voucher-card-l2-badge')).toHaveTextContent(/Check window ended|Prüffenster abgelaufen/i);
  });

  it('keeps the full voucher amount visible during partial transfer and lets users restore the raw full amount without deselecting', () => {
    const onToggleSelect = vi.fn();
    const onAmountChange = vi.fn();
    const fractionalVoucher: VoucherSummary = {
      ...baseVoucher,
      currentAmount: '10.1234',
      displayCurrency: 'FT',
    };

    const { rerender } = render(
      <UiModeProvider initialMode="simple">
        <VoucherCard
          voucher={fractionalVoucher}
          mode="adjustable"
          isSelected={true}
          selectedAmount="5"
          precision={2}
          onToggleSelect={onToggleSelect}
          onAmountChange={onAmountChange}
        />
      </UiModeProvider>,
    );

    expect(screen.getByTestId('voucher-card-partial-max')).toHaveTextContent(/10[.,]1234\s+FT/);
    const fullBtn = screen.getByTestId('voucher-card-select-full-btn');
    fireEvent.click(fullBtn);
    expect(onAmountChange).toHaveBeenCalledWith('v-1', '10.1234', '10.1234');
    expect(onToggleSelect).not.toHaveBeenCalled();

    // Exact decimal equality (e.g. "10.12340" === "10.1234") hides the Full button
    rerender(
      <UiModeProvider initialMode="simple">
        <VoucherCard
          voucher={fractionalVoucher}
          mode="adjustable"
          isSelected={true}
          selectedAmount="10.12340"
          precision={2}
          onToggleSelect={onToggleSelect}
          onAmountChange={onAmountChange}
        />
      </UiModeProvider>,
    );
    expect(screen.queryByTestId('voucher-card-select-full-btn')).not.toBeInTheDocument();
    expect(screen.getByTestId('voucher-card-partial-max')).toHaveTextContent(/10[.,]1234\s+FT/);

    // Empty input still offers the Full button to recover the full amount
    rerender(
      <UiModeProvider initialMode="simple">
        <VoucherCard
          voucher={fractionalVoucher}
          mode="adjustable"
          isSelected={true}
          selectedAmount=""
          precision={2}
          onToggleSelect={onToggleSelect}
          onAmountChange={onAmountChange}
        />
      </UiModeProvider>,
    );
    expect(screen.getByTestId('voucher-card-select-full-btn')).toBeInTheDocument();
  });
});
