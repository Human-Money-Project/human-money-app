import { describe, it, expect, vi, beforeEach } from 'vitest';
import { render, screen, fireEvent, waitFor } from '@testing-library/react';
import { UiModeProvider } from '../../../../context/UiModeContext';
import { DashboardBanners } from '../DashboardBanners';
import type { FrontendPendingNonContactPayment } from '../../../../types';

const basePayment: FrontendPendingNonContactPayment = {
    msgId: 'nc-msg-1',
    senderDid: 'did:key:z6Mka111111111111111111111111111111111111111',
    senderName: 'Anna Test',
    senderClass: 'network_peer',
    createdAt: 1_760_000_000,
    amount: '25',
    unit: 'Taler',
    standardName: 'FreeTaler',
    issuerDid: 'did:key:z6Mka222222222222222222222222222222222222222',
    issuerName: 'Bäcker Müller',
    trustScore: 30,
    l2Status: 'offline_yellow',
    canReturn: true,
    isToCreator: false,
};

function renderBanners(
    payments: FrontendPendingNonContactPayment[],
    handlers: {
        onAccept?: (msgId: string, saveAsContact: boolean) => Promise<boolean>;
        onDismiss?: (msgId: string, muteSender: boolean) => Promise<boolean>;
        onReturn?: (msgId: string) => Promise<boolean>;
    } = {},
) {
    return render(
        <UiModeProvider initialMode="simple">
            <DashboardBanners
                quarantinedCount={0}
                expiringSoonCount={0}
                pendingSignRequests={[]}
                pendingWotHandshakes={[]}
                pendingNonContactPayments={payments}
                isOpeningSignRequest={null}
                integrityReport={null}
                protectionStatus={null}
                hasProtectionRisk={false}
                isBackupOutdated={false}
                rehearsalSnoozed={true}
                resolveIdentity={(did, fallback) => fallback || did || 'Unknown'}
                onNavigate={vi.fn()}
                onOpenSignRequest={vi.fn()}
                onDismissSignRequest={vi.fn()}
                onAcceptNonContactPayment={handlers.onAccept}
                onDismissNonContactPayment={handlers.onDismiss}
                onReturnNonContactPayment={handlers.onReturn}
                onOpenIntegrityModal={vi.fn()}
                onSnoozeRehearsal={vi.fn()}
                onOpenRehearsalModal={vi.fn()}
            />
        </UiModeProvider>,
    );
}

describe('DashboardBanners non-contact payment review (§6.1)', () => {
    beforeEach(() => {
        vi.clearAllMocks();
    });

    it('renders nothing when there are no parked non-contact payments', () => {
        renderBanners([]);
        expect(screen.queryByTestId('pending-non-contact-payments-banner')).not.toBeInTheDocument();
    });

    it('shows offline-yellow warning and invokes accept (with saveAsContact), dismiss (with muteSender), and return callbacks', async () => {
        const onAccept = vi.fn().mockResolvedValue(true);
        const onDismiss = vi.fn().mockResolvedValue(true);
        const onReturn = vi.fn().mockResolvedValue(true);

        const unreturnableToCreator: FrontendPendingNonContactPayment = {
            ...basePayment,
            msgId: 'nc-msg-2',
            senderClass: 'unknown_stranger',
            l2Status: 'online_green',
            canReturn: true,
            isToCreator: true,
        };

        renderBanners([basePayment, unreturnableToCreator], {
            onAccept,
            onDismiss,
            onReturn,
        });

        expect(screen.getByTestId('pending-non-contact-payments-banner')).toBeInTheDocument();
        expect(screen.getByTestId('non-contact-l2-yellow-nc-msg-1')).toBeInTheDocument();
        expect(screen.getByTestId('non-contact-l2-green-nc-msg-2')).toBeInTheDocument();
        expect(screen.getByTestId('non-contact-return-btn-nc-msg-1')).toBeInTheDocument();
        // Return button must NOT appear when isToCreator is true
        expect(screen.queryByTestId('non-contact-return-btn-nc-msg-2')).not.toBeInTheDocument();

        fireEvent.click(screen.getByTestId('non-contact-save-contact-nc-msg-1'));
        fireEvent.click(screen.getByTestId('non-contact-accept-btn-nc-msg-1'));
        await waitFor(() => {
            expect(onAccept).toHaveBeenCalledWith('nc-msg-1', true);
        });

        fireEvent.click(screen.getByTestId('non-contact-mute-sender-nc-msg-1'));
        fireEvent.click(screen.getByTestId('non-contact-dismiss-btn-nc-msg-1'));
        await waitFor(() => {
            expect(onDismiss).toHaveBeenCalledWith('nc-msg-1', true);
        });

        fireEvent.click(screen.getByTestId('non-contact-return-btn-nc-msg-1'));
        await waitFor(() => {
            expect(onReturn).toHaveBeenCalledWith('nc-msg-1');
        });
    });
});
