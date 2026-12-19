import { render, screen } from '@testing-library/react';
import { describe, it, expect, vi } from 'vitest';
import { PostRestoreSummary } from '../PostRestoreSummary';
import type { RestoreOutcomeDto } from '../../../../types';

vi.mock('react-i18next', async () => {
    const fs = await import('node:fs');
    const path = await import('node:path');
    const proc = await import('node:process');
    const dePath = path.resolve(proc.cwd(), 'src/locales/de.json');
    const deTranslations = JSON.parse(fs.readFileSync(dePath, 'utf-8')) as Record<string, string>;

    return {
        useTranslation: () => ({
            t: (key: string, defaultOrOpts?: string | Record<string, unknown>, opts?: Record<string, unknown>) => {
                let tpl =
                    deTranslations[key] ??
                    (typeof defaultOrOpts === 'string' ? defaultOrOpts : key);
                const vars =
                    typeof defaultOrOpts === 'object' && defaultOrOpts !== null
                        ? defaultOrOpts
                        : opts;
                if (vars) {
                    for (const [k, v] of Object.entries(vars)) {
                        tpl = tpl.replace(new RegExp(`\\{\\{\\s*${k}\\s*\\}\\}`, 'g'), String(v));
                    }
                }
                return tpl;
            },
        }),
    };
});

describe('PostRestoreSummary honest voucher counts', () => {
    it('shows separate Aktiv and Zu prüfen counts and explains pending offline vouchers', () => {
        const outcome: RestoreOutcomeDto = {
            folderName: 'alice_restored',
            profileName: 'Alice',
            activeVoucherQueriesCount: 0,
            restoredActiveVouchersCount: 1,
            restoredPendingConfirmationCount: 2,
            reconciledSpentCount: 3,
            restoredStandardsCount: 1,
            l2ReconciliationStatus: 'no_anchored_vouchers',
        };

        render(
            <PostRestoreSummary
                outcome={outcome}
                isReconcilingL2={false}
                onReconcileL2={vi.fn()}
                onOpenWallet={vi.fn()}
            />,
        );

        expect(screen.getByTestId('restore-summary-active-count')).toHaveTextContent('1');
        expect(screen.getByTestId('restore-summary-pending-count')).toHaveTextContent('2');
        expect(screen.getByTestId('restore-summary-spent-count')).toHaveTextContent('3');
        expect(screen.getByText('Zu prüfen')).toBeInTheDocument();
        expect(
            screen.getByText(
                '2 wiederhergestellte Offline-Gutscheine müssen vor dem Ausgeben geprüft und bestätigt werden.',
            ),
        ).toBeInTheDocument();
    });

    it('hides Zu prüfen column when restoredPendingConfirmationCount is zero', () => {
        const outcome: RestoreOutcomeDto = {
            folderName: 'bob_restored',
            profileName: 'Bob',
            activeVoucherQueriesCount: 2,
            restoredActiveVouchersCount: 2,
            restoredPendingConfirmationCount: 0,
            reconciledSpentCount: 1,
            restoredStandardsCount: 1,
            l2ReconciliationStatus: 'reconciled',
        };

        render(
            <PostRestoreSummary
                outcome={outcome}
                isReconcilingL2={false}
                onReconcileL2={vi.fn()}
                onOpenWallet={vi.fn()}
            />,
        );

        expect(screen.getByTestId('restore-summary-active-count')).toHaveTextContent('2');
        expect(screen.queryByTestId('restore-summary-pending-count')).not.toBeInTheDocument();
    });
});
