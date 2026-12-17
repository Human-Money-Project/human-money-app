import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { LocalPeerSyncModal } from '../LocalPeerSyncModal';
import { localPeerService } from '../../../services/localPeerService';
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

vi.mock('../../../services/localPeerService', () => ({
    localPeerService: {
        startSession: vi.fn(),
        stopSession: vi.fn().mockResolvedValue(undefined),
        getSessionStatus: vi.fn(),
        discoverPeers: vi.fn(),
        syncWithPeer: vi.fn(),
    },
}));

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

    it('starts a host session, renders QR SVG, surfaces incoming exchanges and emits refresh events', async () => {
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
                        peerTrustLevel: 2,
                        sentOwnCard: true,
                        sentCardsCount: 3,
                        sentWotEntries: 2,
                        cardsImported: 2,
                        wotListsImported: 1,
                        wotEntriesUpdated: 4,
                        warnings: [],
                    },
                },
            ],
        };

        vi.mocked(localPeerService.startSession).mockResolvedValue(hostSession);
        vi.mocked(localPeerService.getSessionStatus).mockResolvedValue(updatedSession);

        const marketHandler = vi.fn();
        const wotHandler = vi.fn();
        const onSyncSuccess = vi.fn();
        const onClose = vi.fn();
        window.addEventListener(APP_EVENTS.MARKET_CARD_UPDATED, marketHandler);
        window.addEventListener(APP_EVENTS.WOT_UPDATED, wotHandler);

        try {
            vi.useFakeTimers({ shouldAdvanceTime: true });
            render(
                <LocalPeerSyncModal
                    isOpen={true}
                    onClose={onClose}
                    onSyncSuccess={onSyncSuccess}
                />,
            );

            fireEvent.click(screen.getByTestId('local-peer-share-wot-checkbox'));
            fireEvent.click(screen.getByTestId('local-peer-host-toggle-btn'));

            await waitFor(() => {
                expect(localPeerService.startSession).toHaveBeenCalledWith({
                    syncOptions: { shareCards: true, shareWot: false },
                    password: undefined,
                });
            });
            await waitFor(() => {
                expect(profileService.encodeTextQrSvg).toHaveBeenCalledWith(hostSession.connectUri);
                expect(screen.getByTestId('local-peer-host-qr')).toBeInTheDocument();
            });
            expect(screen.getByText(/192\.168\.2\.10:47800/)).toBeInTheDocument();

            await act(async () => {
                await vi.advanceTimersByTimeAsync(2100);
            });

            await waitFor(() => {
                expect(screen.getByTestId('local-peer-host-exchanges')).toBeInTheDocument();
            });
            expect(screen.getByTestId('local-peer-host-exchanges')).toHaveTextContent('654321');
            expect(screen.getByTestId('local-peer-host-exchanges')).toHaveTextContent('Bob Phone');
            expect(marketHandler).toHaveBeenCalledTimes(1);
            expect(wotHandler).toHaveBeenCalledTimes(1);
            expect(onSyncSuccess).toHaveBeenCalledTimes(1);

            fireEvent.click(screen.getByLabelText(/Schlie|Close/i));
            expect(localPeerService.stopSession).toHaveBeenCalled();
            expect(onClose).toHaveBeenCalledTimes(1);
        } finally {
            vi.useRealTimers();
            window.removeEventListener(APP_EVENTS.MARKET_CARD_UPDATED, marketHandler);
            window.removeEventListener(APP_EVENTS.WOT_UPDATED, wotHandler);
        }
    });

    it('discovers LAN peers, extracts humoco://peer URI from pasted text, and runs trusted sync', async () => {
        vi.mocked(localPeerService.discoverPeers)
            .mockResolvedValueOnce([])
            .mockResolvedValueOnce([
                {
                    sessionId: 'sess-lan',
                    label: 'Alice Honor',
                    ip: '192.168.2.194',
                    port: 47812,
                    epk: 'abcd',
                },
            ]);
        vi.mocked(localPeerService.syncWithPeer).mockResolvedValue({
            exchange: {
                peerDid: 'did:key:z6MkAlice',
                peerLabel: 'Alice Honor',
                sasCode: '123456',
                remoteAddr: '192.168.2.194:47812',
                rttMs: 18,
                sentCount: 2,
                receivedItems: [],
            },
            syncSummary: {
                peerDid: 'did:key:z6MkAlice',
                peerTrustLevel: 2,
                sentOwnCard: true,
                sentCardsCount: 2,
                sentWotEntries: 1,
                cardsImported: 3,
                wotListsImported: 1,
                wotEntriesUpdated: 2,
                warnings: [],
            },
        });

        const marketHandler = vi.fn();
        const wotHandler = vi.fn();
        const onSyncSuccess = vi.fn();
        window.addEventListener(APP_EVENTS.MARKET_CARD_UPDATED, marketHandler);
        window.addEventListener(APP_EVENTS.WOT_UPDATED, wotHandler);

        try {
            render(
                <LocalPeerSyncModal
                    isOpen={true}
                    onClose={vi.fn()}
                    initialMode="connect"
                    onSyncSuccess={onSyncSuccess}
                />,
            );

            // 1. Empty LAN search shows isolation hint
            fireEvent.click(screen.getByTestId('local-peer-discover-btn'));
            await waitFor(() => {
                expect(screen.getByTestId('local-peer-discovered-list')).toHaveTextContent(
                    /Kein Gerät im WLAN gefunden/i,
                );
            });

            // 2. Populated LAN search displays peer IP/label
            fireEvent.click(screen.getByTestId('local-peer-discover-btn'));
            await waitFor(() => {
                const list = screen.getByTestId('local-peer-discovered-list');
                expect(list).toHaveTextContent('Alice Honor');
                expect(list).toHaveTextContent('192.168.2.194:47812');
            });

            // 3. Pasted message containing URI extracts cleanly and syncs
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
            const resultEl = screen.getByTestId('local-peer-sync-result');
            expect(resultEl).toHaveTextContent('123456');
            expect(resultEl).toHaveTextContent(/Freundes-Abgleich aktiv/i);
            expect(marketHandler).toHaveBeenCalledTimes(1);
            expect(wotHandler).toHaveBeenCalledTimes(1);
            expect(onSyncSuccess).toHaveBeenCalledTimes(1);
        } finally {
            vi.useRealTimers();
            window.removeEventListener(APP_EVENTS.MARKET_CARD_UPDATED, marketHandler);
            window.removeEventListener(APP_EVENTS.WOT_UPDATED, wotHandler);
        }
    });
});
