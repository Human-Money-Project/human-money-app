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
});
