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

    it('allows vertical page scrolling by default and switches to locked touch in fullscreen', async () => {
        render(<NetworkAtlasView onBack={vi.fn()} />);

        await waitFor(() => {
            expect(screen.getByTestId('atlas-svg').getAttribute('data-testid')).toBe('atlas-svg');
        });

        const card = screen.getByTestId('atlas-card');
        const viewport = screen.getByTestId('atlas-viewport');
        expect(card.getAttribute('data-fullscreen')).toBe('false');
        expect(viewport.className).toContain('touch-pan-y');
        expect(viewport.className).not.toContain('touch-none');
        expect(card.className).toContain('-mx-3');

        fireEvent.click(screen.getByTestId('atlas-fullscreen-toggle'));
        expect(card.getAttribute('data-fullscreen')).toBe('true');
        expect(viewport.className).toContain('touch-none');

        fireEvent.keyDown(window, { key: 'Escape' });
        expect(card.getAttribute('data-fullscreen')).toBe('false');
        expect(viewport.className).toContain('touch-pan-y');
    });

    it('uses a tighter square viewBox on depth 1 than depth 2 and displays full name when selected', async () => {
        const longNameGraph = {
            ...mockedGraph,
            nodes: [
                mockedGraph.nodes[0],
                { nodeKey: 'max-key', shortId: '…0001', displayName: 'Maximilian Schneider', isKnownContact: true, distance: 1, trustLevel: 3 },
                mockedGraph.nodes[2],
                mockedGraph.nodes[3],
            ],
        };
        const longNameDetails = {
            ...mockedDetails,
            nodeKey: 'max-key',
            shortId: '…0001',
            displayName: 'Maximilian Schneider',
            isKnownContact: true,
            distance: 1,
            path: [
                { nodeKey: 'max-key', shortId: '…0001', displayName: 'Maximilian Schneider', isKnownContact: true, distance: 1, edgeLevel: 3 },
            ],
            mutualContacts: [],
        };
        vi.mocked(wotService.getNetworkGraph).mockResolvedValue(longNameGraph);
        vi.mocked(wotService.getNodeDetails).mockResolvedValue(longNameDetails);

        const { container } = render(<NetworkAtlasView onBack={vi.fn()} />);

        await waitFor(() => {
            expect(container.querySelector('[data-label-idx="1"]')?.textContent).toBe('Maximilian S.');
        });

        const vbDepth2 = Number(screen.getByTestId('atlas-svg').getAttribute('viewBox')!.split(' ')[2]);

        // Selecting the node reveals its full untruncated name on the graph label
        fireEvent.click(container.querySelector('[data-node-idx="1"]')!);
        await waitFor(() => {
            expect(container.querySelector('[data-label-idx="1"]')?.textContent).toBe('Maximilian Schneider');
        });

        // Switching to depth 1 tightens the square viewBox so the single ring fills the mobile viewport
        fireEvent.click(screen.getByRole('button', { name: 'Ebene 1' }));
        await waitFor(() => {
            const vbDepth1 = Number(screen.getByTestId('atlas-svg').getAttribute('viewBox')!.split(' ')[2]);
            expect(vbDepth1).toBeLessThan(vbDepth2);
        });
    });

    it('shows the two-finger hint on a single-finger touch drag in embedded mode', async () => {
        render(<NetworkAtlasView onBack={vi.fn()} />);

        await waitFor(() => {
            expect(screen.getByTestId('atlas-svg').getAttribute('data-testid')).toBe('atlas-svg');
        });

        const viewport = screen.getByTestId('atlas-viewport');
        const createTouchPointer = (type: string, clientX: number, clientY: number) => {
            const ev = new Event(type, { bubbles: true, cancelable: true });
            Object.defineProperties(ev, {
                pointerId: { value: 1 },
                pointerType: { value: 'touch' },
                clientX: { value: clientX },
                clientY: { value: clientY },
            });
            return ev;
        };
        viewport.dispatchEvent(createTouchPointer('pointerdown', 100, 100));
        viewport.dispatchEvent(createTouchPointer('pointermove', 100, 140));

        await waitFor(() => {
            expect(screen.getByTestId('atlas-two-finger-hint').textContent).toBe('Mit zwei Fingern verschieben & zoomen');
        });

        viewport.dispatchEvent(createTouchPointer('pointerup', 100, 140));
    });

    it('never steals single-finger taps on fullscreen nodes or overlay buttons via pointer capture', async () => {
        const { container } = render(<NetworkAtlasView onBack={vi.fn()} />);

        await waitFor(() => {
            expect(screen.getByTestId('atlas-svg').getAttribute('data-testid')).toBe('atlas-svg');
        });

        fireEvent.click(screen.getByTestId('atlas-fullscreen-toggle'));
        const viewport = screen.getByTestId('atlas-viewport');
        const captureSpy = vi.fn();
        Object.defineProperty(viewport, 'setPointerCapture', { value: captureSpy, configurable: true });

        const createTouchPointer = (type: string, pointerId: number, clientX: number, clientY: number) => {
            const ev = new Event(type, { bubbles: true, cancelable: true });
            Object.defineProperties(ev, {
                pointerId: { value: pointerId },
                pointerType: { value: 'touch' },
                clientX: { value: clientX },
                clientY: { value: clientY },
            });
            return ev;
        };

        // Single-finger tap on node in fullscreen does NOT capture pointer and still selects node
        const node = container.querySelector('[data-node-idx="3"]')!;
        node.dispatchEvent(createTouchPointer('pointerdown', 1, 120, 120));
        node.dispatchEvent(createTouchPointer('pointerup', 1, 120, 120));
        fireEvent.click(node);
        expect(captureSpy).not.toHaveBeenCalled();

        await waitFor(() => {
            expect(screen.getByTestId('atlas-selection-pill').textContent).toContain('…a9f3');
        });

        // Opening details inside fullscreen splits mobile grid into bounded rows
        const openBtn = screen.getByTestId('atlas-open-details-btn');
        openBtn.dispatchEvent(createTouchPointer('pointerdown', 2, 140, 140));
        expect(captureSpy).not.toHaveBeenCalled();
        fireEvent.click(openBtn);
        expect(screen.getByTestId('atlas-body-grid').className).toContain('grid-rows-[minmax(200px,1fr)_auto]');
        expect(screen.getByTestId('atlas-detail-drawer').className).toContain('max-h-[45dvh]');
    });
});
