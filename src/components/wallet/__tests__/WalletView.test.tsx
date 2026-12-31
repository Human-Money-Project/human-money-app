import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { WalletView } from '../WalletView';
import { voucherService } from '../../../services/voucherService';
import { APP_EVENTS, emitAppEvent } from '../../../utils/appEvents';
import type { AppState, VoucherSummary } from '../../../types';

const mockNavigate = vi.fn();
const mockGoBack = vi.fn();
let mockAppState: AppState = { view: 'wallet' };

const mockT = (key: string, opts?: unknown) =>
    typeof opts === 'object' && opts !== null && 'count' in opts
        ? `${key}:${String((opts as { count: unknown }).count)}`
        : key;
vi.mock('react-i18next', () => ({
    useTranslation: () => ({
        t: mockT,
        i18n: { language: 'de' },
    }),
}));

vi.mock('../../../context/SessionContext', () => ({
    useSession: () => ({
        protectAction: vi.fn(async (cb: () => Promise<unknown>) => cb()),
    }),
}));

vi.mock('../../../context/NavigationContext', () => ({
    useNavigation: () => ({
        navigate: mockNavigate,
        goBack: mockGoBack,
        appState: mockAppState,
    }),
    useOptionalNavigation: () => ({
        navigate: mockNavigate,
        goBack: mockGoBack,
        appState: mockAppState,
    }),
}));

vi.mock('../../../services/voucherService', () => ({
    voucherService: {
        getSummaries: vi.fn(),
        getEndorsementOverview: vi.fn().mockResolvedValue({
            ownIncompleteDraftsCount: 0,
            groups: [],
        }),
        getUserId: vi.fn().mockResolvedValue('did:key:z6MkBob'),
    },
}));

vi.mock('../../../services/settingsService', () => ({
    settingsService: {
        getConfig: vi.fn().mockResolvedValue(null),
    },
}));

vi.mock('../../../services/profileService', () => ({
    profileService: {
        getProfile: vi.fn().mockResolvedValue(null),
    },
}));

vi.mock('../../../services/standardsService', () => ({
    standardsService: {
        getStandards: vi.fn().mockResolvedValue([]),
        parseStandard: vi.fn(),
    },
}));

describe('WalletView live background refresh', () => {
    beforeEach(() => {
        vi.clearAllMocks();
        mockAppState = { view: 'wallet' };
    });

    it('reloads vouchers automatically when POST_INBOX_UPDATED fires while already open', async () => {
        const incomingVoucher: VoucherSummary = {
            localInstanceId: 'v-new-40',
            status: 'active',
            validUntil: '2027-01-01T00:00:00Z',
            creatorId: 'did:key:z6MkAlice',
            description: 'Test gutschein',
            currentAmount: '40',
            unit: 'Taler',
            rawStandardName: 'TEST-Taler',
            voucherStandardUuid: 'std-1',
            transactionCount: 2,
            signaturesCount: 1,
            hasCollateral: false,
            creatorFirstName: 'Alice',
            isTestVoucher: true,
            displayCurrency: 'FreeTaler',
            displayStandardName: 'TEST-Taler',
            allowPartialTransfers: true,
        };

        vi.mocked(voucherService.getSummaries)
            .mockResolvedValueOnce([])
            .mockResolvedValueOnce([incomingVoucher]);

        render(<WalletView />);

        await waitFor(() => {
            expect(voucherService.getSummaries).toHaveBeenCalledTimes(1);
        });
        expect(screen.queryByText('TEST-Taler')).not.toBeInTheDocument();

        act(() => {
            emitAppEvent(APP_EVENTS.POST_INBOX_UPDATED);
        });

        await waitFor(() => {
            expect(voucherService.getSummaries).toHaveBeenCalledTimes(2);
            expect(screen.getAllByText('TEST-Taler').length).toBeGreaterThan(0);
        });
    });

    it('hides endorsed vouchers from the vouchers tab and collapses archived vouchers into a muted archive section', async () => {
        const vouchers: VoucherSummary[] = [
            {
                localInstanceId: 'v-active-1',
                status: 'active',
                validUntil: '2027-06-01T00:00:00Z',
                creatorId: 'did:key:z6MkAlice',
                description: '',
                currentAmount: '50',
                unit: 'MIN',
                rawStandardName: 'Minuto',
                voucherStandardUuid: 'std-minuto',
                transactionCount: 1,
                signaturesCount: 2,
                hasCollateral: false,
                creatorFirstName: 'Alice',
                creatorLastName: 'Muster',
                isTestVoucher: false,
                displayCurrency: 'MIN',
                displayStandardName: 'Minuto',
                allowPartialTransfers: true,
            },
            {
                localInstanceId: 'v-endorsed-1',
                status: 'endorsed',
                validUntil: '2027-07-01T00:00:00Z',
                creatorId: 'did:key:z6MkClara',
                description: '',
                currentAmount: '0',
                unit: 'MIN',
                rawStandardName: 'CoSignedStd',
                voucherStandardUuid: 'std-cosigned',
                transactionCount: 0,
                signaturesCount: 2,
                hasCollateral: false,
                creatorFirstName: 'Clara',
                creatorLastName: 'Zeuge',
                isTestVoucher: false,
                displayCurrency: 'MIN',
                displayStandardName: 'CoSignedStd',
                allowPartialTransfers: true,
            },
            {
                localInstanceId: 'v-archived-1',
                status: 'archived',
                validUntil: '2026-01-01T00:00:00Z',
                creatorId: 'did:key:z6MkBernd',
                description: '',
                currentAmount: '0',
                unit: 'MIN',
                rawStandardName: 'OldArchivedStd',
                voucherStandardUuid: 'std-old',
                transactionCount: 2,
                signaturesCount: 2,
                hasCollateral: false,
                creatorFirstName: 'Bernd',
                creatorLastName: 'Alt',
                isTestVoucher: false,
                displayCurrency: 'MIN',
                displayStandardName: 'OldArchivedStd',
                allowPartialTransfers: true,
            },
        ];
        vi.mocked(voucherService.getSummaries).mockResolvedValueOnce(vouchers);

        render(<WalletView />);

        // Positive baseline: active voucher is visible immediately
        expect(await screen.findAllByText('Minuto')).not.toHaveLength(0);
        // Endorsed foreign voucher must never appear in Tab 1 (nor pollute filter bar standards)
        expect(screen.queryByText('CoSignedStd')).not.toBeInTheDocument();
        expect(screen.queryByText(/Clara/)).not.toBeInTheDocument();
        // Archived voucher is collapsed by default
        expect(screen.queryByTestId('wallet-archive-list')).not.toBeInTheDocument();
        expect(screen.queryByText('OldArchivedStd')).not.toBeInTheDocument();
        expect(screen.getByTestId('wallet-archive-toggle')).toHaveTextContent('wallet.archiveSectionTitle:1');

        // Expanding archive shows muted "Archived" + "Remaining: 0" summary instead of a big "0" amount
        fireEvent.click(screen.getByTestId('wallet-archive-toggle'));
        expect(screen.getByTestId('wallet-archive-list')).toBeInTheDocument();
        expect(screen.getByText('OldArchivedStd')).toBeInTheDocument();
        const archivedSummary = screen.getByTestId('voucher-card-archived-summary');
        expect(archivedSummary).toHaveTextContent('voucher.statusArchived');
        expect(archivedSummary).toHaveTextContent('voucher.remainingZero');
        // No duplicate status pill inside the archived card
        expect(screen.queryAllByText('voucher.statusArchived')).toHaveLength(1);
    });

    it('shows noCurrentVouchers without reset button when only archived vouchers exist and surfaces archive matches on search', async () => {
        const archivedOnly: VoucherSummary[] = [
            {
                localInstanceId: 'v-archived-only',
                status: 'archived',
                validUntil: '2026-01-01T00:00:00Z',
                creatorId: 'did:key:z6MkBernd',
                description: '',
                currentAmount: '0',
                unit: 'MIN',
                rawStandardName: 'Minuto',
                voucherStandardUuid: 'std-minuto',
                transactionCount: 2,
                signaturesCount: 2,
                hasCollateral: false,
                creatorFirstName: 'Bernd',
                creatorLastName: 'Alt',
                isTestVoucher: false,
                displayCurrency: 'MIN',
                displayStandardName: 'Minuto',
                allowPartialTransfers: true,
            },
        ];
        vi.mocked(voucherService.getSummaries).mockResolvedValueOnce(archivedOnly);

        render(<WalletView />);

        expect(await screen.findByText('wallet.noCurrentVouchers')).toBeInTheDocument();
        expect(screen.queryByText('voucher.filter.reset')).not.toBeInTheDocument();
        expect(screen.getByTestId('wallet-archive-toggle')).toHaveTextContent('wallet.archiveSectionTitle:1');

        const searchInput = screen.getByPlaceholderText('voucher.filter.searchPlaceholder');
        fireEvent.change(searchInput, { target: { value: 'bernd' } });
        expect(screen.getByTestId('wallet-archive-toggle')).toHaveTextContent('wallet.archiveSearchMatches:1');
        expect(screen.getByTestId('wallet-archive-toggle')).toHaveTextContent('wallet.archiveShowMatches');

        fireEvent.change(searchInput, { target: { value: 'nobody-matches' } });
        expect(screen.queryByTestId('wallet-archive-section')).not.toBeInTheDocument();
    });

    it('opens the endorsements tab directly when initialTab is endorsements', async () => {
        mockAppState = { view: 'wallet', initialTab: 'endorsements' };
        vi.mocked(voucherService.getSummaries).mockResolvedValueOnce([]);

        render(<WalletView />);

        expect(await screen.findByTestId('endorsements-empty-state')).toBeInTheDocument();
    });

    it('preserves active vouchers tab on voucher navigation even after starting from initialTab endorsements', async () => {
        mockAppState = { view: 'wallet', initialTab: 'endorsements' };
        const activeVoucher: VoucherSummary = {
            localInstanceId: 'v-active-return',
            status: 'active',
            validUntil: '2027-06-01T00:00:00Z',
            creatorId: 'did:key:z6MkAlice',
            description: '',
            currentAmount: '25',
            unit: 'MIN',
            rawStandardName: 'Minuto',
            voucherStandardUuid: 'std-minuto',
            transactionCount: 1,
            signaturesCount: 2,
            hasCollateral: false,
            creatorFirstName: 'Alice',
            creatorLastName: 'Muster',
            isTestVoucher: false,
            displayCurrency: 'MIN',
            displayStandardName: 'Minuto',
            allowPartialTransfers: true,
        };
        vi.mocked(voucherService.getSummaries).mockResolvedValueOnce([activeVoucher]);

        render(<WalletView />);

        expect(await screen.findByTestId('endorsements-empty-state')).toBeInTheDocument();
        fireEvent.click(screen.getByTestId('wallet-tab-vouchers'));
        fireEvent.click(await screen.findByTestId('voucher-card-open-btn'));

        expect(mockNavigate).toHaveBeenCalledWith({
            view: 'voucher_details',
            voucherId: 'v-active-return',
            previousView: { view: 'wallet', initialTab: 'vouchers' },
        });
    });

    it('hides the archive section when an explicit status filter is active', async () => {
        mockAppState = { view: 'wallet', initialStatusFilter: 'active' };
        const vouchers: VoucherSummary[] = [
            {
                localInstanceId: 'v-active-only',
                status: 'active',
                validUntil: '2027-06-01T00:00:00Z',
                creatorId: 'did:key:z6MkAlice',
                description: '',
                currentAmount: '25',
                unit: 'MIN',
                rawStandardName: 'Minuto',
                voucherStandardUuid: 'std-minuto',
                transactionCount: 1,
                signaturesCount: 2,
                hasCollateral: false,
                creatorFirstName: 'Alice',
                creatorLastName: 'Muster',
                isTestVoucher: false,
                displayCurrency: 'MIN',
                displayStandardName: 'Minuto',
                allowPartialTransfers: true,
            },
            {
                localInstanceId: 'v-archived-hidden',
                status: 'archived',
                validUntil: 'not-a-date',
                creatorId: 'did:key:z6MkBernd',
                description: '',
                currentAmount: '0',
                unit: 'MIN',
                rawStandardName: 'OldArchivedStd',
                voucherStandardUuid: 'std-old',
                transactionCount: 2,
                signaturesCount: 2,
                hasCollateral: false,
                creatorFirstName: 'Bernd',
                creatorLastName: 'Alt',
                isTestVoucher: false,
                displayCurrency: 'MIN',
                displayStandardName: 'OldArchivedStd',
                allowPartialTransfers: true,
            },
        ];
        vi.mocked(voucherService.getSummaries).mockResolvedValueOnce(vouchers);

        render(<WalletView />);

        expect(await screen.findAllByText('Minuto')).not.toHaveLength(0);
        expect(screen.queryByTestId('wallet-archive-section')).not.toBeInTheDocument();
    });
});
