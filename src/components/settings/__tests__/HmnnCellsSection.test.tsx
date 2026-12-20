import { render, screen, fireEvent, waitFor } from '@testing-library/react';
import { describe, it, expect, vi, beforeEach } from 'vitest';
import { HmnnCellsSection } from '../HmnnCellsSection';
import { hmnnService, type HmnnCellSummaryDto } from '../../../services/hmnnService';
import { HMNN_CELL_DRAFT_KEY, setSessionDraft } from '../sync/syncHelpers';
import { openUrl } from '@tauri-apps/plugin-opener';

vi.mock('../../../services/hmnnService', () => ({
    hmnnService: {
        listHmnnCells: vi.fn(),
        joinHmnnCell: vi.fn(),
        refreshHmnnCell: vi.fn(),
        switchHmnnPrimaryIssuer: vi.fn(),
        removeHmnnCell: vi.fn(),
    },
}));

vi.mock('@tauri-apps/plugin-opener', () => ({
    openUrl: vi.fn(),
}));

vi.mock('react-i18next', () => ({
    useTranslation: () => ({
        t: (key: string, fallback?: string | Record<string, unknown>) =>
            typeof fallback === 'string' ? fallback : key,
    }),
}));

const NET_HEX = 'ab'.repeat(32);

function makeCell(overrides: Partial<HmnnCellSummaryDto> = {}): HmnnCellSummaryDto {
    return {
        networkIdHex: NET_HEX,
        cellName: 'Dorf-Zelle',
        cellTier: 1,
        primaryServerId: 1,
        totalAvailableUnits: 420,
        initialGrantedUnits: 500,
        escrowedUnits: 0,
        overdraftDebtUnits: 0,
        lowBalanceWarning: false,
        activeRoamingPassCount: 1,
        notaryCount: 7,
        certValidUntilMonth: 120,
        primaryTopupUrl: 'https://issuer.example/topup',
        issuers: [
            { serverId: 1, issuerUrl: 'https://i1.example', isPrimary: true, roamingRemainingUnits: 0 },
            { serverId: 2, issuerUrl: 'https://i2.example', isPrimary: false, roamingRemainingUnits: 50 },
        ],
        lastQuotaRefreshUtc: 1_760_000_000,
        ...overrides,
    };
}

describe('HmnnCellsSection', () => {
    const protectActionSpy = vi.fn();
    const mockProtectAction: React.ComponentProps<typeof HmnnCellsSection>['protectAction'] = async (
        fn,
        options,
    ) => {
        protectActionSpy(fn, options);
        return await fn('test-pw');
    };

    beforeEach(() => {
        vi.clearAllMocks();
        protectActionSpy.mockClear();
        sessionStorage.clear();
        vi.mocked(hmnnService.listHmnnCells).mockResolvedValue([]);
    });

    it('prefills join URI from HMNN_CELL_DRAFT_KEY and joins a cell through protectAction', async () => {
        const uri = `humoco://cell?net=${NET_HEX}&url=https://cell.example/v1/onboarding`;
        setSessionDraft(HMNN_CELL_DRAFT_KEY, uri);
        vi.mocked(hmnnService.joinHmnnCell).mockResolvedValue(makeCell());

        render(<HmnnCellsSection protectAction={mockProtectAction} />);
        const input = (await screen.findByTestId('hmnn-join-uri-input')) as HTMLInputElement;
        expect(input.value).toBe(uri);

        fireEvent.click(screen.getByTestId('hmnn-join-submit-btn'));
        await waitFor(() => {
            expect(protectActionSpy).toHaveBeenCalledTimes(1);
            expect(hmnnService.joinHmnnCell).toHaveBeenCalledWith(uri, 'test-pw');
            expect(screen.getByText('Dorf-Zelle')).toBeInTheDocument();
        });
        expect(input.value).toBe('');
    });

    it('wraps quota refresh and issuer switch in protectAction and updates card', async () => {
        vi.mocked(hmnnService.listHmnnCells).mockResolvedValue([makeCell()]);
        vi.mocked(hmnnService.refreshHmnnCell).mockResolvedValue(makeCell({ totalAvailableUnits: 900 }));
        vi.mocked(hmnnService.switchHmnnPrimaryIssuer).mockResolvedValue(makeCell({ primaryServerId: 2 }));

        render(<HmnnCellsSection protectAction={mockProtectAction} />);
        await screen.findByText('Dorf-Zelle');

        fireEvent.click(screen.getByTitle('settings.hmnnRefreshBtn'));
        await waitFor(() => {
            expect(protectActionSpy).toHaveBeenCalledTimes(1);
            expect(hmnnService.refreshHmnnCell).toHaveBeenCalledWith(NET_HEX, 'test-pw');
            expect(screen.getByText(/900/)).toBeInTheDocument();
        });

        fireEvent.change(screen.getByRole('combobox'), { target: { value: '2' } });
        await waitFor(() => {
            expect(hmnnService.switchHmnnPrimaryIssuer).toHaveBeenCalledWith(NET_HEX, 2, 'test-pw');
        });
    });

    it('blocks unsafe external topup URLs and allows https topup URLs', async () => {
        vi.mocked(hmnnService.listHmnnCells).mockResolvedValue([
            makeCell({ primaryTopupUrl: 'javascript:alert(1)' }),
        ]);
        const first = render(<HmnnCellsSection protectAction={mockProtectAction} />);
        fireEvent.click(await screen.findByTestId(`hmnn-topup-btn-${NET_HEX.slice(0, 8)}`));
        expect(openUrl).not.toHaveBeenCalled();
        expect(await screen.findByText('settings.hmnnUnsafeExternalUrl')).toBeInTheDocument();
        first.unmount();

        vi.mocked(hmnnService.listHmnnCells).mockResolvedValue([makeCell()]);
        render(<HmnnCellsSection protectAction={mockProtectAction} />);
        fireEvent.click(await screen.findByTestId(`hmnn-topup-btn-${NET_HEX.slice(0, 8)}`));
        await waitFor(() => {
            expect(openUrl).toHaveBeenCalledWith('https://issuer.example/topup');
        });
    });

    it('confirms removal before calling removeHmnnCell', async () => {
        vi.mocked(hmnnService.listHmnnCells).mockResolvedValue([makeCell()]);
        vi.mocked(hmnnService.removeHmnnCell).mockResolvedValue(undefined);

        render(<HmnnCellsSection protectAction={mockProtectAction} />);
        fireEvent.click(await screen.findByTestId(`hmnn-remove-btn-${NET_HEX.slice(0, 8)}`));
        expect(hmnnService.removeHmnnCell).not.toHaveBeenCalled();

        fireEvent.click(await screen.findByRole('button', { name: 'common.remove' }));
        await waitFor(() => {
            expect(hmnnService.removeHmnnCell).toHaveBeenCalledWith(NET_HEX, 'test-pw');
            expect(screen.queryByText('Dorf-Zelle')).not.toBeInTheDocument();
        });
    });
});
