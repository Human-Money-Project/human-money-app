// src/components/__tests__/QuickContactModal.test.tsx
import { render, screen, fireEvent, waitFor } from '@testing-library/react';
import { describe, it, expect, vi, beforeEach } from 'vitest';
import { open } from '@tauri-apps/plugin-dialog';
import { readFile } from '@tauri-apps/plugin-fs';
import { normalizeShareLink } from '../../../utils/humocoUri';
import { QuickContactModal } from '../QuickContactModal';
import { UiModeProvider } from '../../../context/UiModeContext';
import { profileService } from '../../../services/profileService';
import { marketService } from '../../../services/marketService';
import * as clipboard from '../../../utils/clipboard';
import * as qrScannerModule from '../../ui/QrScannerModal';

vi.mock('../../../services/profileService', () => ({
    profileService: {
        getMyQuickContact: vi.fn(),
    },
}));

vi.mock('../../../services/marketService', () => ({
    marketService: {
        getMyMarketProfile: vi.fn().mockResolvedValue(null),
        setCardPublished: vi.fn(),
        importContactCard: vi.fn(),
    },
}));

const { mockQuickProtectAction } = vi.hoisted(() => ({
    mockQuickProtectAction: vi.fn(async (action: (pw: string) => Promise<unknown>) => action('pw')),
}));

vi.mock('../../../context/SessionContext', () => ({
    useOptionalSession: () => ({
        protectAction: mockQuickProtectAction,
    }),
}));

vi.mock('../../../utils/clipboard', () => ({
    copyToClipboard: vi.fn().mockResolvedValue(true),
    readFromClipboard: vi.fn().mockResolvedValue({ text: '', error: false }),
}));

describe('QuickContactModal Component', () => {
    beforeEach(() => {
        vi.clearAllMocks();
        mockQuickProtectAction.mockImplementation(
            async (action: (pw: string) => Promise<unknown>) => action('pw')
        );
        localStorage.clear();
        vi.mocked(marketService.getMyMarketProfile).mockResolvedValue(
            null as unknown as Awaited<ReturnType<typeof marketService.getMyMarketProfile>>
        );
    });

    it('renders loading state initially and never displays raw DID key in Simple or Expert mode', async () => {
        let resolveQuickContact!: (val: Awaited<ReturnType<typeof profileService.getMyQuickContact>>) => void;
        vi.mocked(profileService.getMyQuickContact).mockImplementationOnce(
            () =>
                new Promise((resolve) => {
                    resolveQuickContact = resolve;
                })
        );

        const { unmount } = render(
            <QuickContactModal
                isOpen={true}
                onClose={vi.fn()}
            />
        );

        expect(screen.getByText('Loading...')).toBeInTheDocument();

        resolveQuickContact({
            did: 'did:key:z6MkpTHR8VNsBxYqzFoH1oMrY',
            name: 'Alice Example',
            syncUrls: ['https://sync1.example.org/sync.php'],
            uri: 'humoco://contact?did=did%3Akey%3Az6MkpTHR8VNsBxYqzFoH1oMrY&name=Alice%20Example&sync=https%3A%2F%2Fsync1.example.org%2Fsync.php',
            qrSvg: '<svg data-testid="qr-svg-mock"></svg>',
        });

        await waitFor(() => {
            expect(screen.getByText('Alice Example')).toBeInTheDocument();
        });

        expect(screen.queryByText('Loading...')).not.toBeInTheDocument();
        expect(screen.getByText('Sync available')).toBeInTheDocument();
        expect(screen.getByTestId('quick-contact-qr-svg')).toBeInTheDocument();
        expect(screen.queryByTestId('tech-id-value')).not.toBeInTheDocument();
        expect(screen.queryByText(/did:…oMrY/)).not.toBeInTheDocument();
        expect(screen.queryByText(/did:key:z6MkpTHR8VNs/)).not.toBeInTheDocument();
        expect(screen.getByTestId('quick-contact-copy-button')).toBeInTheDocument();
        unmount();

        vi.mocked(profileService.getMyQuickContact).mockResolvedValueOnce({
            did: 'did:key:z6MkpTHR8VNsBxYqzFoH1oMrY',
            name: 'Alice Example',
            syncUrls: ['https://sync1.example.org/sync.php'],
            uri: 'humoco://contact?did=did%3Akey%3Az6MkpTHR8VNsBxYqzFoH1oMrY&name=Alice%20Example&sync=https%3A%2F%2Fsync1.example.org%2Fsync.php',
            qrSvg: '<svg data-testid="qr-svg-mock"></svg>',
        });

        render(
            <UiModeProvider initialMode="expert">
                <QuickContactModal
                    isOpen={true}
                    onClose={vi.fn()}
                />
            </UiModeProvider>
        );

        await waitFor(() => {
            expect(screen.getByText('Alice Example')).toBeInTheDocument();
        });
        expect(screen.queryByTestId('tech-id-value')).not.toBeInTheDocument();
        expect(screen.queryByText(/did:key:z6MkpTHR8VNs/)).not.toBeInTheDocument();
    });

    it('copies contact text with URI to clipboard when clicking copy button', async () => {
        vi.mocked(profileService.getMyQuickContact).mockResolvedValueOnce({
            did: 'did:key:z6MkpTHR8VNsBxYqzFoH1oMrY',
            name: 'Bob Test',
            syncUrls: [],
            uri: 'humoco://contact?did=did%3Akey%3Az6MkpTHR8VNsBxYqzFoH1oMrY&name=Bob%20Test',
            qrSvg: '<svg></svg>',
        });

        render(
            <QuickContactModal
                isOpen={true}
                onClose={vi.fn()}
            />
        );

        await waitFor(() => {
            expect(screen.getByText('Bob Test')).toBeInTheDocument();
        });

        const copyBtn = screen.getByTestId('quick-contact-copy-button');
        fireEvent.click(copyBtn);

        await waitFor(() => {
            expect(clipboard.copyToClipboard).toHaveBeenCalledTimes(1);
        });
        const copied = vi.mocked(clipboard.copyToClipboard).mock.calls[0][0];
        expect(copied.startsWith('https://hmon.me/contact#')).toBe(true);
        expect(normalizeShareLink(copied)).toContain(
            'humoco://contact?did=did%3Akey%3Az6MkpTHR8VNsBxYqzFoH1oMrY',
        );
    });

    it('omits the second business card tab and routes the subtle marketplace link to own card', async () => {
        vi.mocked(profileService.getMyQuickContact).mockResolvedValueOnce({
            did: 'did:key:z6MkpTHR8VNsBxYqzFoH1oMrY',
            name: 'Charlie',
            syncUrls: [],
            uri: 'humoco://contact?did=did%3Akey%3Az6MkpTHR8VNsBxYqzFoH1oMrY',
            qrSvg: '<svg></svg>',
        });
        const onClose = vi.fn();
        const onNavigate = vi.fn();

        render(
            <QuickContactModal
                isOpen={true}
                onClose={onClose}
                onNavigate={onNavigate}
            />
        );

        await screen.findByTestId('quick-contact-qr-svg');
        expect(screen.queryByTestId('share-tab-card')).not.toBeInTheDocument();
        expect(screen.queryByTestId('share-tab-qr')).not.toBeInTheDocument();
        expect(screen.getByTestId('quick-contact-copy-button')).toBeInTheDocument();

        fireEvent.click(screen.getByTestId('quick-contact-share-card-marketplace-link'));
        expect(onClose).toHaveBeenCalledTimes(1);
        expect(onNavigate).toHaveBeenCalledWith({ view: 'marketplace', initialTab: 'mine' });
    });

    it('opens firstContact help modal cleanly: Escape closes only help, Help Center button closes both', async () => {
        vi.mocked(profileService.getMyQuickContact).mockResolvedValueOnce({
            did: 'did:key:z6MkpTHR8VNsBxYqzFoH1oMrY',
            name: 'Charlie',
            syncUrls: [],
            uri: 'humoco://contact?did=did%3Akey%3Az6MkpTHR8VNsBxYqzFoH1oMrY',
            qrSvg: '<svg></svg>',
        });
        const onClose = vi.fn();
        const helpNavEvents: Array<{ topic: string }> = [];
        const listener = (ev: Event) => {
            helpNavEvents.push((ev as CustomEvent<{ topic: string }>).detail);
        };
        window.addEventListener('humoco:navigate-help-center', listener);

        try {
            render(
                <QuickContactModal
                    isOpen={true}
                    onClose={onClose}
                />
            );

            await screen.findByTestId('quick-contact-qr-svg');
            fireEvent.click(screen.getByTestId('quick-contact-why-important-btn'));
            expect(await screen.findByText('Connect first, then get started')).toBeInTheDocument();

            // Pressing Escape while HelpModal is open must NOT close QuickContactModal underneath.
            fireEvent.keyDown(window, { key: 'Escape' });
            await waitFor(() => {
                expect(screen.queryByText('Connect first, then get started')).not.toBeInTheDocument();
            });
            expect(onClose).not.toHaveBeenCalled();

            // Opening help again and clicking "Open in Help Center" closes both modals and dispatches topic navigation.
            fireEvent.click(screen.getByTestId('quick-contact-why-important-btn'));
            const openCenterBtn = await screen.findByText('Open in Help Center');
            fireEvent.click(openCenterBtn);

            await waitFor(() => {
                expect(screen.queryByText('Connect first, then get started')).not.toBeInTheDocument();
                expect(onClose).toHaveBeenCalledTimes(1);
            });
            expect(helpNavEvents).toEqual([{ topic: 'firstContact' }]);
        } finally {
            window.removeEventListener('humoco:navigate-help-center', listener);
        }
    });

    it('translates structured BackendError codes when loading quick contact fails', async () => {
        vi.mocked(profileService.getMyQuickContact).mockRejectedValueOnce({
            code: 'error.auth.sessionTimeout',
            message: 'raw session timeout backend text',
        });

        render(
            <QuickContactModal
                isOpen={true}
                onClose={vi.fn()}
            />
        );

        await waitFor(() => {
            expect(
                screen.getByText('Session timed out. Please provide your password.')
            ).toBeInTheDocument();
        });
        expect(screen.queryByText('raw session timeout backend text')).not.toBeInTheDocument();
    });

    it('does not load quick contact or render modal when isOpen is false', () => {
        render(
            <QuickContactModal
                isOpen={false}
                onClose={vi.fn()}
            />
        );

        expect(profileService.getMyQuickContact).not.toHaveBeenCalled();
        expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    });

    it('omits Sync available badge when syncUrls is empty', async () => {
        vi.mocked(profileService.getMyQuickContact).mockResolvedValueOnce({
            did: 'did:key:z6MkpTHR8VNsBxYqzFoH1oMrY',
            name: 'Offline Alice',
            syncUrls: [],
            uri: 'humoco://contact?did=did%3Akey%3Az6MkpTHR8VNsBxYqzFoH1oMrY',
            qrSvg: '<svg></svg>',
        });

        render(
            <QuickContactModal
                isOpen={true}
                onClose={vi.fn()}
            />
        );

        await waitFor(() => {
            expect(screen.getByText('Offline Alice')).toBeInTheDocument();
        });
        expect(screen.queryByText('Sync available')).not.toBeInTheDocument();
    });

    it('switches to Scan & Paste tab and routes recognized humoco://pay deep links', async () => {
        vi.mocked(profileService.getMyQuickContact).mockResolvedValueOnce({
            did: 'did:key:z6MkpTHR8VNsBxYqzFoH1oMrY',
            name: 'Alice',
            syncUrls: [],
            uri: 'humoco://contact?did=did%3Akey%3Az6MkpTHR8VNsBxYqzFoH1oMrY',
            qrSvg: '<svg></svg>',
        });
        const onClose = vi.fn();
        const dispatched: string[] = [];
        const onDeepLink = (ev: Event) => {
            dispatched.push((ev as CustomEvent<string>).detail);
        };
        window.addEventListener('humoco:deeplink', onDeepLink);

        try {
            render(
                <QuickContactModal
                    isOpen={true}
                    onClose={onClose}
                />
            );

            fireEvent.click(await screen.findByTestId('quick-modal-mode-receive'));
            // Inline scanner replaces popup button; no camera in jsdom auto-opens manual paste disclosure
            expect(screen.getByTestId('qr-scanner-view')).toBeInTheDocument();
            expect(screen.getByTestId('qr-scanner-camera-error')).toBeInTheDocument();
            expect(screen.getByTestId('quick-modal-select-file-btn')).toBeInTheDocument();
            expect(screen.getByTestId('header-paste-from-clipboard-btn')).toBeInTheDocument();

            const textarea = await screen.findByTestId('header-paste-textarea');
            fireEvent.change(textarea, {
                target: { value: 'Bitte zahlen: humoco://pay?to=did:key:z6MkuT52y5aBqB9R5e6v18c8P4h5M8Z7v&amount=12&unit=Taler&std=FreeTaler' },
            });
            fireEvent.click(screen.getByTestId('header-paste-submit-btn'));

            await waitFor(() => {
                expect(onClose).toHaveBeenCalledTimes(1);
            });
            expect(dispatched).toEqual([
                'humoco://pay?to=did:key:z6MkuT52y5aBqB9R5e6v18c8P4h5M8Z7v&amount=12&unit=Taler&std=FreeTaler',
            ]);
        } finally {
            window.removeEventListener('humoco:deeplink', onDeepLink);
        }
    });

    it('opens recognized clipboard links in one tap and decodes extensionless PNG QR screenshots via magic bytes', async () => {
        vi.mocked(profileService.getMyQuickContact).mockResolvedValueOnce({
            did: 'did:key:z6MkpTHR8VNsBxYqzFoH1oMrY',
            name: 'Alice',
            syncUrls: [],
            uri: 'humoco://contact?did=did%3Akey%3Az6MkpTHR8VNsBxYqzFoH1oMrY',
            qrSvg: '<svg></svg>',
        });
        const onClose = vi.fn();
        const dispatched: string[] = [];
        const onDeepLink = (ev: Event) => {
            dispatched.push((ev as CustomEvent<string>).detail);
        };
        window.addEventListener('humoco:deeplink', onDeepLink);
        const qrUri = 'humoco://contact?did=did%3Akey%3Az6MkBob&name=Bob';
        const decodeSpy = vi
            .spyOn(qrScannerModule, 'decodeQrFromBlob')
            .mockResolvedValueOnce({ raw: qrUri, canvas: null })
            .mockResolvedValueOnce({ raw: null, canvas: null });
        const pngHeaderBytes = new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00]);

        try {
            vi.mocked(clipboard.readFromClipboard).mockResolvedValueOnce({
                text: 'humoco://pay?to=did:key:z6MkBob&amount=5&unit=Taler',
                error: false,
            });
            const { unmount } = render(<QuickContactModal isOpen={true} onClose={onClose} />);
            fireEvent.click(await screen.findByTestId('quick-modal-mode-receive'));
            fireEvent.click(screen.getByTestId('header-paste-from-clipboard-btn'));

            await waitFor(() => {
                expect(onClose).toHaveBeenCalledTimes(1);
            });
            expect(dispatched).toEqual(['humoco://pay?to=did:key:z6MkBob&amount=5&unit=Taler']);
            unmount();

            // Extensionless Android content:// PNG QR screenshot decoded via magic bytes
            vi.mocked(profileService.getMyQuickContact).mockResolvedValueOnce({
                did: 'did:key:z6MkpTHR8VNsBxYqzFoH1oMrY',
                name: 'Alice',
                syncUrls: [],
                uri: 'humoco://contact?did=did%3Akey%3Az6MkpTHR8VNsBxYqzFoH1oMrY',
                qrSvg: '<svg></svg>',
            });
            vi.mocked(open).mockResolvedValueOnce('content://media/external/images/media/42');
            vi.mocked(readFile).mockResolvedValueOnce(pngHeaderBytes);
            render(<QuickContactModal isOpen={true} onClose={onClose} />);
            fireEvent.click(await screen.findByTestId('quick-modal-mode-receive'));
            fireEvent.click(screen.getByTestId('quick-modal-select-file-btn'));

            await waitFor(() => {
                expect(decodeSpy).toHaveBeenCalledTimes(1);
                expect(onClose).toHaveBeenCalledTimes(2);
            });
            expect(dispatched).toContain(qrUri);

            // Second PNG with no QR code surfaces error instead of misclassifying as text
            vi.mocked(open).mockResolvedValueOnce('content://media/external/images/media/43');
            vi.mocked(readFile).mockResolvedValueOnce(pngHeaderBytes);
            fireEvent.click(screen.getByTestId('quick-modal-select-file-btn'));
            await waitFor(() => {
                expect(decodeSpy).toHaveBeenCalledTimes(2);
                expect(
                    screen.getByText('No QR code was detected in the selected image.'),
                ).toBeInTheDocument();
            });
        } finally {
            decodeSpy.mockRestore();
            window.removeEventListener('humoco:deeplink', onDeepLink);
        }
    });

    it('keeps modal open and never routes .hmcard to receive_bundle when auth is cancelled', async () => {
        vi.mocked(profileService.getMyQuickContact).mockResolvedValueOnce({
            did: 'did:key:z6MkpTHR8VNsBxYqzFoH1oMrY',
            name: 'Alice',
            syncUrls: [],
            uri: 'humoco://contact?did=did%3Akey%3Az6MkpTHR8VNsBxYqzFoH1oMrY',
            qrSvg: '<svg></svg>',
        });
        mockQuickProtectAction.mockResolvedValueOnce(undefined);
        const onClose = vi.fn();
        const onNavigate = vi.fn();

        render(
            <QuickContactModal
                isOpen={true}
                onClose={onClose}
                onNavigate={onNavigate}
            />
        );

        fireEvent.click(await screen.findByTestId('quick-modal-mode-receive'));
        fireEvent.change(screen.getByTestId('header-paste-textarea'), {
            target: { value: '{"card_wire":"header.payload.sig"}' },
        });
        fireEvent.click(screen.getByTestId('header-paste-submit-btn'));

        await waitFor(() => {
            expect(mockQuickProtectAction).toHaveBeenCalledTimes(1);
        });
        expect(onClose).not.toHaveBeenCalled();
        expect(onNavigate).not.toHaveBeenCalledWith(
            expect.objectContaining({ view: 'receive_bundle' }),
        );

        // File-select .hmcard via Tauri file dialog (openFileAsBytes) with cancelled auth must remain in modal
        mockQuickProtectAction.mockResolvedValueOnce(undefined);
        const cardBytes = new TextEncoder().encode('{"card_wire":"file.payload.sig"}');
        vi.mocked(open).mockResolvedValueOnce('/tmp/alice.hmcard');
        vi.mocked(readFile).mockResolvedValueOnce(cardBytes);

        fireEvent.click(screen.getByTestId('quick-modal-select-file-btn'));

        await waitFor(() => {
            expect(open).toHaveBeenCalledTimes(1);
            expect(mockQuickProtectAction).toHaveBeenCalledTimes(2);
        });
        expect(onClose).not.toHaveBeenCalled();
        expect(onNavigate).not.toHaveBeenCalledWith(
            expect.objectContaining({ view: 'receive_bundle' }),
        );

        // Selecting a .wot package via openFileAsBytes closes modal and forwards droppedFile to receive_bundle
        const wotBytes = new TextEncoder().encode(JSON.stringify({ lists: ['did:key:z1'] }));
        vi.mocked(open).mockResolvedValueOnce('/tmp/friends.wot');
        vi.mocked(readFile).mockResolvedValueOnce(wotBytes);

        fireEvent.click(screen.getByTestId('quick-modal-select-file-btn'));

        await waitFor(() => {
            expect(onNavigate).toHaveBeenCalledWith({
                view: 'receive_bundle',
                droppedFile: {
                    name: 'friends.wot',
                    bytes: Array.from(wotBytes),
                },
            });
            expect(onClose).toHaveBeenCalledTimes(1);
        });
    });

    it('shows compact postbox warning banner when sharing without own postbox and lets user navigate to sync settings or still share QR', async () => {
        vi.mocked(profileService.getMyQuickContact).mockResolvedValueOnce({
            did: 'did:key:z6MkpTHR8VNsBxYqzFoH1oMrY',
            name: 'Alice Offline',
            syncUrls: [],
            uri: 'humoco://contact?did=did%3Akey%3Az6MkpTHR8VNsBxYqzFoH1oMrY&name=Alice%20Offline',
            qrSvg: '<svg data-testid="qr-svg-offline"></svg>',
        });
        const onClose = vi.fn();
        const onNavigate = vi.fn();

        const { unmount } = render(
            <QuickContactModal
                isOpen={true}
                onClose={onClose}
                onNavigate={onNavigate}
            />
        );

        const banner = await screen.findByTestId('quick-contact-no-sync-banner');
        expect(banner).toHaveAttribute('role', 'status');
        expect(screen.getByTestId('quick-contact-qr-svg')).toBeInTheDocument();
        expect(screen.getByTestId('quick-contact-copy-button')).toBeInTheDocument();

        fireEvent.click(screen.getByTestId('quick-contact-setup-sync-btn'));
        expect(onClose).toHaveBeenCalledTimes(1);
        expect(onNavigate).toHaveBeenCalledWith({ view: 'settings', initialSection: 'sync' });
        unmount();

        // Negative case: when an own postbox is configured, the warning banner must not render
        vi.mocked(profileService.getMyQuickContact).mockResolvedValueOnce({
            did: 'did:key:z6MkpTHR8VNsBxYqzFoH1oMrY',
            name: 'Alice Online',
            syncUrls: ['https://sync1.example.org/sync.php'],
            uri: 'humoco://contact?did=did%3Akey%3Az6MkpTHR8VNsBxYqzFoH1oMrY&name=Alice%20Online&sync=https%3A%2F%2Fsync1.example.org%2Fsync.php',
            qrSvg: '<svg data-testid="qr-svg-online"></svg>',
        });

        render(
            <QuickContactModal
                isOpen={true}
                onClose={vi.fn()}
                onNavigate={vi.fn()}
            />
        );

        await screen.findByText('Alice Online');
        expect(screen.queryByTestId('quick-contact-no-sync-banner')).not.toBeInTheDocument();
    });

    it('preserves ps and omits pt in copied URI when allowOpenToken is unchecked', async () => {
        const validDid = 'did:key:z6MkhaXgBZDvotDkL5257faiztiGiC2QtKLGpbnnEGta2doK';
        const ps = 'A'.repeat(43);
        const pt = 'B'.repeat(22);
        const fullUri = `humoco://contact?did=${encodeURIComponent(validDid)}&name=Alice+Slot&sync=sync1.example.org&ps=${ps}&pt=${pt}`;
        vi.mocked(profileService.getMyQuickContact).mockResolvedValue({
            did: validDid,
            name: 'Alice Slot',
            syncUrls: ['sync1.example.org'],
            uri: fullUri,
            qrSvg: '<svg data-testid="qr-svg-ps"></svg>',
        });

        render(
            <UiModeProvider initialMode="expert">
                <QuickContactModal
                    isOpen={true}
                    onClose={vi.fn()}
                />
            </UiModeProvider>
        );

        await screen.findByTestId('quick-contact-qr-svg');
        const copyBtn = screen.getByTestId('quick-contact-copy-button');
        fireEvent.click(copyBtn);

        await waitFor(() => {
            expect(clipboard.copyToClipboard).toHaveBeenCalledTimes(1);
        });
        const copied = vi.mocked(clipboard.copyToClipboard).mock.calls[0][0];
        expect(copied.startsWith('https://hmon.me/contact#')).toBe(true);
        const canonical = normalizeShareLink(copied);
        expect(canonical).not.toBeNull();
        const parsed = new URL(canonical!);
        expect(parsed.searchParams.get('ps')).toBe(ps);
        expect(parsed.searchParams.get('pt')).toBeNull();
    });
});
