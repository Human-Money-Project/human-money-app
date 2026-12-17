import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { LocalPeerSyncModal } from '../LocalPeerSyncModal';
import { UiModeProvider } from '../../../context/UiModeContext';
import { decodePeerItemBytes, localPeerService } from '../../../services/localPeerService';
import { profileService } from '../../../services/profileService';
import { APP_EVENTS } from '../../../utils/appEvents';

vi.mock('react-i18next', () => ({
    useTranslation: () => ({
        t: (key: string, defaultValueOrOptions?: unknown, maybeOptions?: Record<string, unknown>) => {
            const template =
                typeof defaultValueOrOptions === 'string' ? defaultValueOrOptions : key;
            const opts =
                typeof defaultValueOrOptions === 'object' && defaultValueOrOptions !== null
                    ? (defaultValueOrOptions as Record<string, unknown>)
                    : maybeOptions;
            if (!opts) return template;
            return Object.entries(opts).reduce(
                (acc, [k, v]) => acc.split(`{{${k}}}`).join(String(v)),
                template,
            );
        },
    }),
}));

vi.mock('../../../services/localPeerService', async (importOriginal) => {
    const actual = await importOriginal<typeof import('../../../services/localPeerService')>();
    return {
        ...actual,
        localPeerService: {
            startSession: vi.fn(),
            stopSession: vi.fn().mockResolvedValue(undefined),
            getSessionStatus: vi.fn(),
            syncWithPeer: vi.fn(),
        },
    };
});

vi.mock('../../../services/profileService', () => ({
    profileService: {
        encodeTextQrSvg: vi
            .fn()
            .mockResolvedValue('<svg data-testid="rendered-peer-svg"></svg>'),
    },
}));

describe('LocalPeerSyncModal', () => {
    beforeEach(() => {
        vi.clearAllMocks();
        vi.mocked(localPeerService.stopSession).mockResolvedValue(undefined);
        vi.mocked(profileService.encodeTextQrSvg).mockResolvedValue(
            '<svg data-testid="rendered-peer-svg"></svg>',
        );
    });

    it('starts a host session with Disclosure options, surfaces stranger save-contact CTA, and emits refresh events', async () => {
        const hostSession = {
            active: true,
            sessionId: 'sess-01',
            connectUri: 'humoco://peer?v=1&addrs=192.168.2.10:47800&epk=aa&tok=bb&label=Alice',
            localIps: ['192.168.2.10'],
            port: 47800,
            expiresAtUnix: 1800000000,
            receivedExchanges: [],
        };
        const updatedSession = {
            ...hostSession,
            receivedExchanges: [
                {
                    peerDid: 'did:key:z6MkBob',
                    peerLabel: 'Bob Phone',
                    sasCode: '654321',
                    remoteAddr: '192.168.2.199:51000',
                    receivedAtUnix: 1800000002,
                    items: [],
                    syncSummary: {
                        peerDid: 'did:key:z6MkBob',
                        peerTrustLevel: 0,
                        sentOwnCard: true,
                        sentCardsCount: 1,
                        sentWotEntries: 0,
                        cardsImported: 1,
                        wotListsImported: 0,
                        wotEntriesUpdated: 0,
                        warnings: [],
                    },
                },
            ],
        };

        vi.mocked(localPeerService.startSession).mockResolvedValue(hostSession);
        vi.mocked(localPeerService.getSessionStatus).mockResolvedValue(updatedSession);

        const marketHandler = vi.fn();
        const contactsHandler = vi.fn();
        const deepLinkHandler = vi.fn();
        const onSyncSuccess = vi.fn();
        const onClose = vi.fn();
        window.addEventListener(APP_EVENTS.MARKET_CARD_UPDATED, marketHandler);
        window.addEventListener(APP_EVENTS.CONTACTS_UPDATED, contactsHandler);
        window.addEventListener('humoco:deeplink', deepLinkHandler);

        try {
            vi.useFakeTimers({ shouldAdvanceTime: true });
            render(
                <LocalPeerSyncModal
                    isOpen={true}
                    onClose={onClose}
                    onSyncSuccess={onSyncSuccess}
                />,
            );

            // Privacy/options checkboxes are collapsed inside "Was wird getauscht?" Disclosure
            expect(screen.queryByTestId('local-peer-share-wot-checkbox')).not.toBeInTheDocument();
            fireEvent.click(screen.getByTestId('local-peer-options-toggle'));
            fireEvent.click(screen.getByTestId('local-peer-share-wot-checkbox'));
            fireEvent.click(screen.getByTestId('local-peer-host-toggle-btn'));

            await waitFor(() => {
                expect(localPeerService.startSession).toHaveBeenCalledWith({
                    bundleId: undefined,
                    syncOptions: { shareCards: true, shareWot: false },
                    password: undefined,
                });
            });
            await waitFor(() => {
                expect(profileService.encodeTextQrSvg).toHaveBeenCalledWith(hostSession.connectUri);
                expect(screen.getByTestId('local-peer-host-qr')).toBeInTheDocument();
            });
            // IP/Port stays hidden in Simple mode
            expect(screen.queryByText(/192\.168\.2\.10:47800/)).not.toBeInTheDocument();

            await act(async () => {
                await vi.advanceTimersByTimeAsync(2100);
            });

            await waitFor(() => {
                expect(screen.getByTestId('local-peer-host-exchanges')).toBeInTheDocument();
            });
            expect(screen.getByTestId('local-peer-host-exchanges')).toHaveTextContent('654321');
            expect(screen.getByTestId('local-peer-host-exchanges')).toHaveTextContent('Bob Phone');
            expect(marketHandler).toHaveBeenCalledTimes(1);
            expect(contactsHandler).toHaveBeenCalledTimes(1);
            expect(onSyncSuccess).toHaveBeenCalledTimes(1);

            // Stranger exchange offers "Als Kontakt speichern" and triggers humoco:deeplink contact URI
            fireEvent.click(screen.getByTestId('local-peer-save-contact-btn'));
            expect(deepLinkHandler).toHaveBeenCalledTimes(1);
            const dispatched = deepLinkHandler.mock.calls[0][0] as CustomEvent<string>;
            expect(dispatched.detail).toContain('humoco://contact?');
            expect(dispatched.detail).toContain(encodeURIComponent('did:key:z6MkBob'));
            expect(onClose).toHaveBeenCalledTimes(1);
        } finally {
            vi.useRealTimers();
            window.removeEventListener(APP_EVENTS.MARKET_CARD_UPDATED, marketHandler);
            window.removeEventListener(APP_EVENTS.CONTACTS_UPDATED, contactsHandler);
            window.removeEventListener('humoco:deeplink', deepLinkHandler);
        }
    });

    it('extracts URI via manual Disclosure, shows up-to-date message on zero imports, and opens received .transfer consciously', async () => {
        const transferPayload = 'eyJjIjoiVHJhbnNhY3Rpb25CdW5kbGUiLCJ2IjoxfQ==';
        vi.mocked(localPeerService.syncWithPeer).mockResolvedValue({
            exchange: {
                peerDid: 'did:key:z6MkAlice',
                peerLabel: 'Alice Honor',
                sasCode: '123456',
                remoteAddr: '192.168.2.194:47812',
                rttMs: 18,
                sentCount: 1,
                receivedItems: [
                    {
                        filename: 'payment_abc123.transfer',
                        kind: 'transfer',
                        bytes: transferPayload,
                    },
                ],
            },
            syncSummary: {
                peerDid: 'did:key:z6MkAlice',
                peerTrustLevel: 2,
                sentOwnCard: false,
                sentCardsCount: 0,
                sentWotEntries: 0,
                cardsImported: 0,
                wotListsImported: 0,
                wotEntriesUpdated: 0,
                warnings: [],
            },
        });

        const onOpenReceivedFile = vi.fn();
        const onClose = vi.fn();
        render(
            <LocalPeerSyncModal
                isOpen={true}
                onClose={onClose}
                initialMode="connect"
                onOpenReceivedFile={onOpenReceivedFile}
            />,
        );

        // Manual link box is collapsed inside Disclosure by default
        expect(screen.queryByTestId('local-peer-connect-uri-input')).not.toBeInTheDocument();
        expect(screen.getByTestId('local-peer-scan-btn')).toBeInTheDocument();

        fireEvent.click(screen.getByTestId('local-peer-manual-link-toggle'));
        const cleanUri =
            'humoco://peer?v=1&addrs=192.168.2.194:47812&epk=aa&tok=bb&label=Alice';
        fireEvent.change(screen.getByTestId('local-peer-connect-uri-input'), {
            target: { value: `Hallo, verbinde dich: ${cleanUri} bitte!` },
        });
        fireEvent.click(screen.getByTestId('local-peer-sync-submit-btn'));

        await waitFor(() => {
            expect(localPeerService.syncWithPeer).toHaveBeenCalledWith(cleanUri, {
                syncOptions: { shareCards: true, shareWot: true },
                password: undefined,
            });
            expect(screen.getByTestId('local-peer-sync-result')).toBeInTheDocument();
        });

        expect(screen.getByTestId('local-peer-sync-result')).toHaveTextContent(
            /Alles bereits auf dem neuesten Stand/i,
        );
        expect(screen.getByTestId('local-peer-received-transfer-card')).toHaveTextContent(
            'Alice Honor',
        );

        fireEvent.click(screen.getByTestId('local-peer-open-transfer-btn'));
        expect(onClose).toHaveBeenCalledTimes(1);
        expect(onOpenReceivedFile).toHaveBeenCalledWith({
            filename: 'payment_abc123.transfer',
            bytes: decodePeerItemBytes(transferPayload),
        });
        expect(new TextDecoder().decode(new Uint8Array(decodePeerItemBytes(transferPayload)))).toBe(
            '{"c":"TransactionBundle","v":1}',
        );
    });

    it('runs dedicated payment handover mode with bundleId, friendly no-WiFi hint, and Expert IP visibility', async () => {
        vi.mocked(localPeerService.startSession)
            .mockRejectedValueOnce(
                new Error('No active local Wi-Fi or LAN IPv4 address found for direct peer session'),
            )
            .mockResolvedValueOnce({
                active: true,
                sessionId: 'sess-pay',
                connectUri: 'humoco://peer?v=1&addrs=192.168.2.10:47899&epk=cc&tok=dd&label=Alice',
                localIps: ['192.168.2.10'],
                port: 47899,
                expiresAtUnix: 1800000000,
                receivedExchanges: [],
            });
        vi.mocked(localPeerService.getSessionStatus).mockResolvedValue({
            active: true,
            sessionId: 'sess-pay',
            connectUri: 'humoco://peer?v=1&addrs=192.168.2.10:47899&epk=cc&tok=dd&label=Alice',
            localIps: ['192.168.2.10'],
            port: 47899,
            expiresAtUnix: 1800000000,
            receivedExchanges: [
                {
                    peerDid: 'did:key:z6MkBob',
                    peerLabel: 'Bob',
                    sasCode: '998877',
                    remoteAddr: '192.168.2.199:51111',
                    receivedAtUnix: 1800000005,
                    items: [],
                    syncSummary: null,
                },
            ],
        });

        const onHandoverComplete = vi.fn();
        try {
            vi.useFakeTimers({ shouldAdvanceTime: true });
            render(
                <UiModeProvider initialMode="expert">
                    <LocalPeerSyncModal
                        isOpen={true}
                        onClose={vi.fn()}
                        bundleId="bundle-xyz-123"
                        recipientName="Bob"
                        onHandoverComplete={onHandoverComplete}
                    />
                </UiModeProvider>,
            );

            // Handover mode hides tabs and sync options
            expect(screen.queryByTestId('local-peer-tab-connect')).not.toBeInTheDocument();
            expect(screen.queryByTestId('local-peer-options-toggle')).not.toBeInTheDocument();

            // 1. Missing Wi-Fi shows friendly offline fallback hint
            fireEvent.click(screen.getByTestId('local-peer-host-toggle-btn'));
            await waitFor(() => {
                expect(screen.getByText(/Kein gemeinsames WLAN aktiv/i)).toBeInTheDocument();
            });

            // 2. Retry succeeds and exposes IP:Port in Expert mode
            fireEvent.click(screen.getByTestId('local-peer-host-toggle-btn'));
            await waitFor(() => {
                expect(localPeerService.startSession).toHaveBeenLastCalledWith({
                    bundleId: 'bundle-xyz-123',
                    syncOptions: undefined,
                    password: undefined,
                });
                expect(screen.getByTestId('local-peer-host-qr')).toBeInTheDocument();
            });
            expect(screen.getByText(/192\.168\.2\.10:47899/)).toBeInTheDocument();

            await act(async () => {
                await vi.advanceTimersByTimeAsync(2100);
            });
            await waitFor(() => {
                expect(screen.getByTestId('local-peer-host-exchanges')).toHaveTextContent(
                    /Zahlung an Bob übergeben/i,
                );
            });
            expect(onHandoverComplete).toHaveBeenCalledTimes(1);
        } finally {
            vi.useRealTimers();
        }
    });
});
