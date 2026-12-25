import { render, screen } from '@testing-library/react';
import { describe, it, expect, vi } from 'vitest';
import { VoucherProtectionBadge } from '../VoucherProtectionBadge';

vi.mock('react-i18next', () => ({
    useTranslation: () => ({
        t: (key: string) => key,
    }),
}));

describe('VoucherProtectionBadge', () => {
    it('renders the expected protection kind for online, offline, notary, test, and expired anchors', () => {
        render(
            <div>
                <VoucherProtectionBadge
                    testId="badge-online"
                    isTestVoucher={false}
                    hasLayer2Anchor={true}
                    l2BackendKind="sync_lock"
                />
                <VoucherProtectionBadge
                    testId="badge-offline"
                    isTestVoucher={false}
                    hasLayer2Anchor={false}
                    l2BackendKind="none"
                />
                <VoucherProtectionBadge
                    testId="badge-notary"
                    isTestVoucher={false}
                    hasLayer2Anchor={true}
                    l2BackendKind="hmnn"
                />
                <VoucherProtectionBadge
                    testId="badge-test"
                    isTestVoucher={true}
                    hasLayer2Anchor={false}
                    l2BackendKind="none"
                />
                <VoucherProtectionBadge
                    testId="badge-expired"
                    isTestVoucher={true}
                    hasLayer2Anchor={true}
                    l2BackendKind="sync_lock"
                    pastL2Retention={true}
                />
            </div>,
        );

        expect(screen.getByTestId('badge-online')).toHaveAttribute(
            'data-protection-kind',
            'online_postbox',
        );
        expect(screen.getByTestId('badge-online')).toHaveTextContent(
            'voucher.card.onlineProtected',
        );

        expect(screen.getByTestId('badge-offline')).toHaveAttribute(
            'data-protection-kind',
            'offline_only',
        );
        expect(screen.getByTestId('badge-offline')).toHaveTextContent(
            'voucher.card.offlineOnly',
        );

        expect(screen.getByTestId('badge-notary')).toHaveAttribute(
            'data-protection-kind',
            'notary_cell',
        );
        expect(screen.getByTestId('badge-notary')).toHaveTextContent(
            'voucher.card.notaryProtected',
        );

        expect(screen.getByTestId('badge-test')).toHaveAttribute(
            'data-protection-kind',
            'offline_only',
        );

        expect(screen.getByTestId('badge-expired')).toHaveAttribute(
            'data-protection-kind',
            'protection_expired',
        );
        expect(screen.getByTestId('badge-expired')).toHaveTextContent(
            'voucher.card.protectionExpired',
        );
    });

    it('uses compact offline label at size xs and hides badge when quarantined with hideWhenQuarantined', () => {
        const { rerender } = render(
            <VoucherProtectionBadge
                testId="badge-compact"
                size="xs"
                isTestVoucher={false}
                hasLayer2Anchor={false}
                l2BackendKind="none"
            />,
        );

        expect(screen.getByTestId('badge-compact')).toHaveTextContent(
            'voucher.card.offlineCompact',
        );

        rerender(
            <VoucherProtectionBadge
                testId="badge-compact"
                size="xs"
                isTestVoucher={false}
                hasLayer2Anchor={true}
                l2BackendKind="sync_lock"
                voucherStatus="quarantined"
                hideWhenQuarantined
            />,
        );

        expect(screen.queryByTestId('badge-compact')).not.toBeInTheDocument();
    });
});
