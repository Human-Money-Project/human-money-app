import { describe, it, expect, vi, beforeEach } from 'vitest';
import { render, screen, fireEvent, waitFor } from '@testing-library/react';
import { NetworkAtlasView } from '../NetworkAtlasView';
import { wotService } from '../../../services/wotService';

vi.mock('react-i18next', () => ({
    useTranslation: () => ({
        t: (key: string, opts?: string | Record<string, unknown>) => {
            if (typeof opts === 'string') return opts;
            if (opts && typeof opts.defaultValue === 'string') {
                return opts.defaultValue
                    .replace('{{count}}', String(opts.count ?? ''))
                    .replace('{{depth}}', String(opts.depth ?? ''))
                    .replace('{{shown}}', String(opts.shown ?? ''))
                    .replace('{{total}}', String(opts.total ?? ''));
            }
            return key;
        },
    }),
}));

vi.mock('../../../services/wotService', () => ({
    wotService: {
        getNetworkGraph: vi.fn(),
        getNodeDetails: vi.fn(),
        findPath: vi.fn(),
    },
}));

const mockedGraph = {
    nodes: [
        { nodeKey: 'self', shortId: 'self', isKnownContact: true, distance: 0, trustLevel: 3 },
        { nodeKey: 'bob-key', shortId: '…0001', displayName: 'Bob', isKnownContact: true, distance: 1, trustLevel: 3 },
        { nodeKey: 'clara-key', shortId: '…0002', displayName: 'Clara', isKnownContact: true, distance: 1, trustLevel: 2 },
        { nodeKey: 'str-key', shortId: '…a9f3', isKnownContact: false, distance: 2, trustLevel: 2 },
    ],
    edges: [
        { fromIdx: 0, toIdx: 1, level: 3, isTree: true },
        { fromIdx: 0, toIdx: 2, level: 2, isTree: true },
        { fromIdx: 1, toIdx: 3, level: 2, isTree: true },
        { fromIdx: 2, toIdx: 3, level: 2, isTree: false },
    ],
    totalReachable: 3,
    totalInDepth: 3,
    truncated: false,
    appliedMaxDepth: 2,
};

const mockedDetails = {
    nodeKey: 'str-key',
    shortId: '…a9f3',
    displayName: null,
    isKnownContact: false,
    distance: 2,
    trustLevel: 2,
    path: [
        { nodeKey: 'bob-key', shortId: '…0001', displayName: 'Bob', isKnownContact: true, distance: 1, edgeLevel: 3 },
        { nodeKey: 'str-key', shortId: '…a9f3', displayName: null, isKnownContact: false, distance: 2, edgeLevel: 2 },
    ],
    mutualContacts: [
        { nodeKey: 'bob-key', shortId: '…0001', displayName: 'Bob', ownLevel: 3, targetLevel: 2, onShortestPath: true },
        { nodeKey: 'clara-key', shortId: '…0002', displayName: 'Clara', ownLevel: 2, targetLevel: 2, onShortestPath: false },
    ],
};

describe('NetworkAtlasView', () => {
    beforeEach(() => {
        vi.clearAllMocks();
        vi.mocked(wotService.getNetworkGraph).mockResolvedValue(mockedGraph);
        vi.mocked(wotService.getNodeDetails).mockResolvedValue(mockedDetails);
        vi.mocked(wotService.findPath).mockResolvedValue([]);
    });

    it('keeps detail sidebar closed on node click and opens it only after clicking Details', async () => {
        const { container } = render(<NetworkAtlasView onBack={vi.fn()} />);

        await waitFor(() => {
            expect(screen.getByTestId('atlas-svg').getAttribute('data-testid')).toBe('atlas-svg');
        });

        const strangerNode = container.querySelector('[data-node-idx="3"]');
        expect(strangerNode).not.toBeNull();
        fireEvent.click(strangerNode!);

        // Compact floating pill appears, sidebar stays closed
        await waitFor(() => {
            expect(screen.getByTestId('atlas-selection-pill').textContent).toContain('…a9f3');
        });
        expect(screen.queryByTestId('atlas-detail-drawer')).toBeNull();

        // Clicking Details opens the sidebar with mutual contacts
        fireEvent.click(screen.getByTestId('atlas-open-details-btn'));
        expect(screen.getByTestId('atlas-detail-drawer').textContent).toContain('Gemeinsame Kontakte (2)');
        expect(screen.getByTestId('atlas-detail-drawer').textContent).toContain('Clara');
    });

    it('exposes Gemeinsame, Alle Verbindungen and Alle zeigen toggles in the toolbar', async () => {
        render(<NetworkAtlasView onBack={vi.fn()} />);

        await waitFor(() => {
            expect(screen.getByTestId('atlas-all-edges-toggle').textContent).toBe('Alle Verbindungen');
        });

        const mutualBtn = screen.getByTestId('atlas-mutual-toggle');
        expect(mutualBtn.getAttribute('aria-pressed')).toBe('true');
        fireEvent.click(mutualBtn);
        expect(mutualBtn.getAttribute('aria-pressed')).toBe('false');

        const unlimitedBtn = screen.getByTestId('atlas-unlimited-toggle');
        expect(unlimitedBtn.getAttribute('aria-pressed')).toBe('false');
        fireEvent.click(unlimitedBtn);

        await waitFor(() => {
            expect(wotService.getNetworkGraph).toHaveBeenLastCalledWith(2, true);
        });
    });
});
