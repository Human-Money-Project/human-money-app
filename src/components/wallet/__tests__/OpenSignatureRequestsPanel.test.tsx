import { render, screen, fireEvent, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { OpenSignatureRequestsPanel } from '../OpenSignatureRequestsPanel';
import { postService } from '../../../services/postService';

const mockNavigate = vi.fn();

vi.mock('../../../context/SessionContext', () => ({
    useSession: () => ({
        protectAction: vi.fn(async (cb: (pwd: string | null) => Promise<unknown>) => cb(null)),
    }),
}));

vi.mock('../../../context/NavigationContext', () => ({
    useNavigation: () => ({
        navigate: mockNavigate,
    }),
}));

vi.mock('../../../services/postService', () => ({
    postService: {
        dismissPendingPostItem: vi.fn().mockResolvedValue(undefined),
        deleteSentSignRequest: vi.fn().mockResolvedValue(undefined),
    },
}));

describe('OpenSignatureRequestsPanel', () => {
    beforeEach(() => {
        vi.clearAllMocks();
    });

    it('renders nothing when there are no received, sent, or draft items', () => {
        const { container } = render(
            <OpenSignatureRequestsPanel
                receivedRequests={[]}
                sentRequests={[]}
                draftVouchers={[]}
                contacts={[]}
                onOpenVoucherDetails={vi.fn()}
            />,
        );
        expect(container.firstChild).toBeNull();
    });

    it('renders received, sent, and draft entries and triggers delete/open callbacks', async () => {
        const onChanged = vi.fn();
        const onOpenVoucherDetails = vi.fn();

        render(
            <OpenSignatureRequestsPanel
                receivedRequests={[
                    {
                        msgId: 'msg-1',
                        senderDid: 'did:key:z6MkAlice',
                        senderName: 'Alice',
                        createdAt: Math.floor(Date.now() / 1000) - 60,
                        replySyncs: [],
                        containerBytes: [1, 2, 3],
                    },
                ]}
                sentRequests={[
                    {
                        voucherId: 'v-sent-1',
                        localInstanceId: 'loc-sent-1',
                        recipientDid: 'did:key:z6MkBob',
                        sentAt: Math.floor(Date.now() / 1000) - 120,
                        channel: 'postbox',
                        nominalAmount: '50',
                        displayCurrency: 'FreeTaler',
                        displayStandardName: 'FreeTaler',
                        isTestVoucher: false,
                    },
                ]}
                draftVouchers={[
                    {
                        localInstanceId: 'loc-draft-1',
                        status: 'incomplete',
                        validUntil: '2027-01-01T00:00:00Z',
                        creatorId: 'did:key:z6MkMe',
                        description: '',
                        currentAmount: '25',
                        unit: 'Taler',
                        rawStandardName: 'Minuto',
                        voucherStandardUuid: 'std-minuto',
                        transactionCount: 1,
                        signaturesCount: 1,
                        hasCollateral: false,
                        isTestVoucher: true,
                        displayCurrency: 'TEST-Minuto',
                        displayStandardName: 'Minuto',
                        allowPartialTransfers: false,
                    },
                ]}
                contacts={[
                    {
                        did: 'did:key:z6MkBob',
                        profile: { id: 'did:key:z6MkBob', firstName: 'Bob', lastName: 'Bauer' },
                        tags: [],
                        addedAt: '',
                        syncs: [],
                    },
                ]}
                onOpenVoucherDetails={onOpenVoucherDetails}
                onChanged={onChanged}
            />,
        );

        expect(screen.getByTestId('received-sign-request-msg-1')).toHaveTextContent('Alice');
        expect(screen.getByTestId('sent-sign-request-v-sent-1-did:key:z6MkBob')).toHaveTextContent(
            'Bob Bauer',
        );
        expect(screen.getByTestId('open-draft-voucher-loc-draft-1')).toHaveTextContent('25');

        fireEvent.click(screen.getByTestId('dismiss-received-sign-request-msg-1'));
        await waitFor(() => {
            expect(postService.dismissPendingPostItem).toHaveBeenCalledWith(
                'sign_request',
                'msg-1',
                undefined,
            );
            expect(onChanged).toHaveBeenCalledTimes(1);
        });

        fireEvent.click(
            screen.getByTestId('delete-sent-sign-request-v-sent-1-did:key:z6MkBob'),
        );
        await waitFor(() => {
            expect(postService.deleteSentSignRequest).toHaveBeenCalledWith(
                'v-sent-1',
                'did:key:z6MkBob',
                undefined,
            );
            expect(onChanged).toHaveBeenCalledTimes(2);
        });

        fireEvent.click(screen.getByTestId('open-draft-btn-loc-draft-1'));
        expect(onOpenVoucherDetails).toHaveBeenCalledWith('loc-draft-1');
    });
});
