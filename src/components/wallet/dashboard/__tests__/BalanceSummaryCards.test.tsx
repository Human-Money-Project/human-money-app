import { fireEvent, render, screen } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { UiModeProvider } from '../../../../context/UiModeContext';
import { BalanceSummaryCards } from '../BalanceSummaryCards';
import type { AggregatedBalance } from '../../../../types';

vi.mock('../../../../hooks/useStandardUnits', () => ({
    useStandardUnits: () => ({
        formatUnit: (unit: string) => unit,
        standards: [],
    }),
}));

const makeBalance = (overrides: Partial<AggregatedBalance> & { standardUuid: string }): AggregatedBalance => ({
    standardName: 'Minuto',
    displayStandardName: 'Minuto',
    unit: 'Minuten',
    displayCurrency: 'Minuten',
    totalAmount: '10',
    isTestVoucher: false,
    ...overrides,
});

describe('BalanceSummaryCards multi-standard scaling & keying', () => {
    it('distinguishes real and test balances sharing one standardUuid and keeps independent counts', () => {
        const errorSpy = vi.spyOn(console, 'error').mockImplementation(() => {});
        try {
            const balances: AggregatedBalance[] = [
                makeBalance({ standardUuid: 'std-1', displayStandardName: 'Minuto', isTestVoucher: false, totalAmount: '10' }),
                makeBalance({ standardUuid: 'std-1', displayStandardName: 'TEST-Minuto', isTestVoucher: true, totalAmount: '50' }),
            ];
            render(
                <UiModeProvider>
                    <BalanceSummaryCards
                        balances={balances}
                        isLoading={false}
                        balanceViewMode="spendable"
                        onViewModeChange={vi.fn()}
                        voucherCountsByStandard={{
                            'std-1:Minuten:real': 2,
                            'std-1:Minuten:test': 7,
                        }}
                        onNavigate={vi.fn()}
                        onProtectedNavigate={vi.fn()}
                    />
                </UiModeProvider>,
            );

            expect(errorSpy.mock.calls.some((args) => String(args[0]).includes('same key'))).toBe(false);
            expect(screen.getByText('2 Vouchers')).toBeInTheDocument();
            expect(screen.getByText('7 Vouchers')).toBeInTheDocument();
        } finally {
            errorSpy.mockRestore();
        }
    });

    it('collapses cards past 4 with a toggle button and sorts real standards before test standards', () => {
        const balances: AggregatedBalance[] = [
            makeBalance({ standardUuid: 't-1', displayStandardName: 'TEST-Alpha', isTestVoucher: true }),
            makeBalance({ standardUuid: 'r-1', displayStandardName: 'Beta', isTestVoucher: false }),
            makeBalance({ standardUuid: 'r-2', displayStandardName: 'Alpha', isTestVoucher: false }),
            makeBalance({ standardUuid: 'r-3', displayStandardName: 'Gamma', isTestVoucher: false }),
            makeBalance({ standardUuid: 'r-4', displayStandardName: 'Delta', isTestVoucher: false }),
        ];
        render(
            <UiModeProvider>
                <BalanceSummaryCards
                    balances={balances}
                    isLoading={false}
                    balanceViewMode="spendable"
                    onViewModeChange={vi.fn()}
                    voucherCountsByStandard={{}}
                    onNavigate={vi.fn()}
                    onProtectedNavigate={vi.fn()}
                />
            </UiModeProvider>,
        );

        expect(screen.getByText('Alpha')).toBeInTheDocument();
        expect(screen.queryByText('TEST-Alpha')).not.toBeInTheDocument();
        fireEvent.click(screen.getByTestId('toggle-all-balances-btn'));
        expect(screen.getByText('TEST-Alpha')).toBeInTheDocument();
    });

    it('does not render the removed large create voucher card when exactly one balance exists', () => {
        const onProtectedNavigate = vi.fn();
        render(
            <UiModeProvider initialMode="simple">
                <BalanceSummaryCards
                    balances={[makeBalance({ standardUuid: 'r-1', displayStandardName: 'Minuto', totalAmount: '25' })]}
                    isLoading={false}
                    balanceViewMode="spendable"
                    onViewModeChange={vi.fn()}
                    voucherCountsByStandard={{ 'r-1:Minuten:real': 1 }}
                    onNavigate={vi.fn()}
                    onProtectedNavigate={onProtectedNavigate}
                />
            </UiModeProvider>,
        );

        expect(screen.getByText('Minuto')).toBeInTheDocument();
        expect(screen.queryByText(/voucher\.create/i)).not.toBeInTheDocument();
        expect(screen.queryByText(/Create Voucher|Gutschein erstellen/i)).not.toBeInTheDocument();
    });

    it('renders test voucher card with dashed amber border and highlights negative net balance in rose-700', () => {
        render(
            <UiModeProvider initialMode="simple">
                <BalanceSummaryCards
                    balances={[
                        makeBalance({
                            standardUuid: 'r-1',
                            displayStandardName: 'Minuto',
                            totalAmount: '10',
                            netBalance: '-50',
                            isTestVoucher: false,
                        }),
                        makeBalance({
                            standardUuid: 't-1',
                            displayStandardName: 'TEST-Minuto',
                            totalAmount: '10',
                            netBalance: '10',
                            isTestVoucher: true,
                        }),
                    ]}
                    isLoading={false}
                    balanceViewMode="net"
                    onViewModeChange={vi.fn()}
                    voucherCountsByStandard={{}}
                    onNavigate={vi.fn()}
                    onProtectedNavigate={vi.fn()}
                />
            </UiModeProvider>,
        );

        const negativeAmount = screen.getByText(/-50[.,]00/);
        expect(negativeAmount).toHaveClass('text-rose-700');
        expect(negativeAmount.parentElement).toHaveTextContent('Minuten');

        const positiveAmount = screen.getByText(/\+?10[.,]00/);
        expect(positiveAmount).not.toHaveClass('text-rose-700');
        expect(positiveAmount).toHaveClass('text-theme-secondary');

        const testCard = screen.getByText('TEST-Minuto').closest('.border-dashed');
        expect(testCard).not.toBeNull();
        expect(testCard).toHaveClass('border-amber-300');
    });

    it('falls back to totalAmount when netBalance is empty string', () => {
        render(
            <UiModeProvider initialMode="simple">
                <BalanceSummaryCards
                    balances={[
                        makeBalance({
                            standardUuid: 'r-1',
                            displayStandardName: 'Minuto',
                            totalAmount: '42',
                            netBalance: '',
                        }),
                    ]}
                    isLoading={false}
                    balanceViewMode="net"
                    onViewModeChange={vi.fn()}
                    voucherCountsByStandard={{}}
                    onNavigate={vi.fn()}
                    onProtectedNavigate={vi.fn()}
                />
            </UiModeProvider>,
        );

        expect(screen.getByText(/\+42[.,]00/)).toBeInTheDocument();
        expect(screen.getByText('Minuten')).toBeInTheDocument();
    });
});
