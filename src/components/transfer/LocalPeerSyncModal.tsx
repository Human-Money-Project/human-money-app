import React, { useCallback, useEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import {
    CheckCircle2,
    ClipboardPaste,
    Loader2,
    QrCode,
    Radar,
    ShieldCheck,
    Wifi,
    WifiOff,
} from 'lucide-react';
import { ModalShell } from '../ui/ModalShell';
import { SegmentedTabs, SegmentedTabItem } from '../ui/SegmentedTabs';
import { Button } from '../ui/Button';
import { AlertBanner } from '../ui/AlertBanner';
import { CopyButton } from '../ui/CopyButton';
import { QrCodeDisplay } from '../ui/QrCodeDisplay';
import { QrScannerModal } from '../ui/QrScannerModal';
import { Textarea } from '../ui/Textarea';
import {
    localPeerService,
    type DiscoveredLocalPeer,
    type LocalPeerHostSession,
    type LocalPeerSyncExchangeResult,
} from '../../services/localPeerService';
import { profileService } from '../../services/profileService';
import { protectCommandOptions } from '../../services/commandPolicy';
import { useOptionalSession } from '../../context/SessionContext';
import { APP_EVENTS, emitAppEvent } from '../../utils/appEvents';
import { readFromClipboard } from '../../utils/clipboard';
import { translateError } from '../../utils/errorHelper';

export interface LocalPeerSyncModalProps {
    isOpen: boolean;
    onClose: () => void;
    initialMode?: 'host' | 'connect';
    initialConnectUri?: string;
    onSyncSuccess?: () => void;
}

type SyncTabMode = 'host' | 'connect';

function extractPeerUriFromText(raw: string): string {
    const trimmed = raw.trim();
    const match = trimmed.match(/humoco:\/\/peer\?[^\s<>"']+/i);
    return match ? match[0] : trimmed;
}

function emitPeerRefreshEvents(cardsImported: number, wotListsImported: number): void {
    if (cardsImported > 0) {
        emitAppEvent(APP_EVENTS.MARKET_CARD_UPDATED);
        emitAppEvent(APP_EVENTS.CONTACTS_UPDATED);
    }
    if (wotListsImported > 0) {
        emitAppEvent(APP_EVENTS.WOT_UPDATED);
        emitAppEvent(APP_EVENTS.CONTACTS_UPDATED);
    }
}

export const LocalPeerSyncModal: React.FC<LocalPeerSyncModalProps> = ({
    isOpen,
    onClose,
    initialMode = 'host',
    initialConnectUri = '',
    onSyncSuccess,
}) => {
    const { t } = useTranslation();
    const session = useOptionalSession();

    const [mode, setMode] = useState<SyncTabMode>(initialMode);
    const [shareCards, setShareCards] = useState(true);
    const [shareWot, setShareWot] = useState(true);

    // Host tab state
    const [hostSession, setHostSession] = useState<LocalPeerHostSession | null>(null);
    const [hostQrSvg, setHostQrSvg] = useState<string | null>(null);
    const [isStartingHost, setIsStartingHost] = useState(false);
    const [hostError, setHostError] = useState<string | null>(null);
    const seenHostExchangesRef = useRef(0);

    // Connect tab state
    const [connectUri, setConnectUri] = useState(initialConnectUri);
    const [discoveredPeers, setDiscoveredPeers] = useState<DiscoveredLocalPeer[]>([]);
    const [hasSearchedLan, setHasSearchedLan] = useState(false);
    const [isDiscovering, setIsDiscovering] = useState(false);
    const [isSyncing, setIsSyncing] = useState(false);
    const [connectError, setConnectError] = useState<string | null>(null);
    const [syncResult, setSyncResult] = useState<LocalPeerSyncExchangeResult | null>(null);
    const [isScannerOpen, setIsScannerOpen] = useState(false);

    const runProtected = useCallback(
        async <T,>(
            commandName: 'start_local_peer_session' | 'sync_with_local_peer',
            fn: (pwd: string | null) => Promise<T>,
        ): Promise<T | undefined> => {
            if (!session) {
                return await fn(null);
            }
            const res = await session.protectAction(fn, protectCommandOptions(commandName));
            return res === undefined ? undefined : res;
        },
        [session],
    );

    const stopHostQuietly = useCallback(async () => {
        try {
            await localPeerService.stopSession();
        } catch {
            // Best-effort cleanup on modal close or switch
        }
        setHostSession(null);
        setHostQrSvg(null);
        seenHostExchangesRef.current = 0;
    }, []);

    useEffect(() => {
        if (!isOpen) {
            void stopHostQuietly();
            return;
        }
        setMode(initialMode);
        setConnectUri(initialConnectUri);
        setHostError(null);
        setConnectError(null);
        setSyncResult(null);
        setDiscoveredPeers([]);
        setHasSearchedLan(false);
        setIsScannerOpen(false);
        seenHostExchangesRef.current = 0;
    }, [isOpen, initialMode, initialConnectUri, stopHostQuietly]);

    useEffect(() => {
        return () => {
            void localPeerService.stopSession().catch(() => {});
        };
    }, []);

    // Generate QR SVG whenever active host URI changes
    useEffect(() => {
        const uri = hostSession?.active ? hostSession.connectUri : '';
        if (!uri) {
            setHostQrSvg(null);
            return;
        }
        let active = true;
        profileService
            .encodeTextQrSvg(uri)
            .then((svg) => {
                if (active && typeof svg === 'string' && svg.includes('<svg')) {
                    setHostQrSvg(svg);
                }
            })
            .catch(() => {
                if (active) setHostQrSvg(null);
            });
        return () => {
            active = false;
        };
    }, [hostSession?.active, hostSession?.connectUri]);

    // Poll active host session to surface live incoming exchanges
    useEffect(() => {
        if (!isOpen || !hostSession?.active) return;
        let cancelled = false;
        const timer = window.setInterval(() => {
            void localPeerService
                .getSessionStatus()
                .then((snap) => {
                    if (cancelled) return;
                    if (!snap) {
                        setHostSession(null);
                        return;
                    }
                    setHostSession(snap);
                    const count = snap.receivedExchanges.length;
                    if (count > seenHostExchangesRef.current) {
                        const newItems = snap.receivedExchanges.slice(seenHostExchangesRef.current);
                        seenHostExchangesRef.current = count;
                        let totalCards = 0;
                        let totalWot = 0;
                        for (const ex of newItems) {
                            totalCards += ex.syncSummary?.cardsImported ?? 0;
                            totalWot += ex.syncSummary?.wotListsImported ?? 0;
                        }
                        if (totalCards > 0 || totalWot > 0) {
                            emitPeerRefreshEvents(totalCards, totalWot);
                            onSyncSuccess?.();
                        }
                    }
                })
                .catch(() => {});
        }, 2000);
        return () => {
            cancelled = true;
            window.clearInterval(timer);
        };
    }, [isOpen, hostSession?.active, onSyncSuccess]);

    const handleStartHost = async () => {
        setIsStartingHost(true);
        setHostError(null);
        seenHostExchangesRef.current = 0;
        try {
            const started = await runProtected('start_local_peer_session', async (pwd) =>
                localPeerService.startSession({
                    syncOptions: { shareCards, shareWot },
                    password: pwd || undefined,
                }),
            );
            if (!started) return;
            setHostSession(started);
        } catch (err) {
            setHostError(translateError(err, t));
        } finally {
            setIsStartingHost(false);
        }
    };

    const handleDiscoverPeers = async () => {
        setIsDiscovering(true);
        setConnectError(null);
        try {
            const peers = await localPeerService.discoverPeers(1800);
            setDiscoveredPeers(peers);
            setHasSearchedLan(true);
        } catch (err) {
            setConnectError(translateError(err, t));
        } finally {
            setIsDiscovering(false);
        }
    };

    const handleSyncWithPeer = async (uriOverride?: string) => {
        const targetUri = extractPeerUriFromText(uriOverride ?? connectUri);
        if (!targetUri) {
            setConnectError(
                t(
                    'transfer.localPeer.emptyUriError',
                    'Bitte zuerst den QR-Code vom anderen Gerät scannen oder seinen Verbindungslink einfügen.',
                ),
            );
            return;
        }
        setConnectUri(targetUri);
        setIsSyncing(true);
        setConnectError(null);
        setSyncResult(null);
        try {
            const res = await runProtected('sync_with_local_peer', async (pwd) =>
                localPeerService.syncWithPeer(targetUri, {
                    syncOptions: { shareCards, shareWot },
                    password: pwd || undefined,
                }),
            );
            if (!res) return;
            setSyncResult(res);
            if (res.syncSummary.cardsImported > 0 || res.syncSummary.wotListsImported > 0) {
                emitPeerRefreshEvents(
                    res.syncSummary.cardsImported,
                    res.syncSummary.wotListsImported,
                );
                onSyncSuccess?.();
            }
        } catch (err) {
            setConnectError(translateError(err, t));
        } finally {
            setIsSyncing(false);
        }
    };

    const tabs: SegmentedTabItem<SyncTabMode>[] = [
        {
            id: 'host',
            label: t('transfer.localPeer.tabHost', 'Verbindung anbieten'),
            icon: <Wifi size={15} />,
            testId: 'local-peer-tab-host',
        },
        {
            id: 'connect',
            label: t('transfer.localPeer.tabConnect', 'Verbinden & abgleichen'),
            icon: <QrCode size={15} />,
            testId: 'local-peer-tab-connect',
        },
    ];

    const privacyCheckboxes = (
        <div className="p-3.5 bg-slate-50 border border-theme-subtle rounded-2xl space-y-2.5">
            <div className="flex flex-wrap gap-4">
                <label className="flex items-center gap-2 text-xs font-semibold text-theme-secondary cursor-pointer select-none">
                    <input
                        type="checkbox"
                        checked={shareCards}
                        onChange={(e) => setShareCards(e.target.checked)}
                        className="rounded accent-theme-primary h-4 w-4"
                        data-testid="local-peer-share-cards-checkbox"
                    />
                    <span>{t('transfer.localPeer.shareCardsOption', 'Visitenkarten austauschen')}</span>
                </label>
                <label className="flex items-center gap-2 text-xs font-semibold text-theme-secondary cursor-pointer select-none">
                    <input
                        type="checkbox"
                        checked={shareWot}
                        onChange={(e) => setShareWot(e.target.checked)}
                        className="rounded accent-theme-primary h-4 w-4"
                        data-testid="local-peer-share-wot-checkbox"
                    />
                    <span>{t('transfer.localPeer.shareWotOption', 'Vertrauenslisten austauschen')}</span>
                </label>
            </div>
            <p className="text-[11px] text-theme-light leading-relaxed flex items-start gap-1.5">
                <ShieldCheck size={14} className="shrink-0 mt-0.5 text-emerald-600" />
                <span>
                    {t(
                        'transfer.localPeer.strangerPrivacyHint',
                        'Unbekannte Personen erhalten höchstens deine eigene veröffentlichte Visitenkarte. Nur vertraute Kontakte tauschen zusätzliche Visitenkarten und Vertrauenslisten aus.',
                    )}
                </span>
            </p>
        </div>
    );

    return (
        <>
            <ModalShell
                isOpen={isOpen}
                onClose={() => {
                    void stopHostQuietly();
                    onClose();
                }}
                maxWidth="md"
                title={t('transfer.localPeer.modalTitle', 'Direkt im WLAN abgleichen')}
                description={t(
                    'transfer.localPeer.modalDesc',
                    'Visitenkarten und Vertrauenslisten direkt verschlüsselt von Gerät zu Gerät im selben WLAN austauschen — ganz ohne Umweg.',
                )}
            >
                <div className="space-y-4 py-1">
                    <SegmentedTabs<SyncTabMode>
                        tabs={tabs}
                        activeTab={mode}
                        onChange={setMode}
                        fullWidth
                    />

                    {privacyCheckboxes}

                    {mode === 'host' ? (
                        <div className="space-y-4" data-testid="local-peer-host-panel">
                            {hostError && <AlertBanner variant="error">{hostError}</AlertBanner>}

                            {!hostSession?.active ? (
                                <div className="p-5 bg-white border border-theme-subtle rounded-2xl text-center space-y-3">
                                    <p className="text-xs text-theme-light leading-relaxed">
                                        {t(
                                            'transfer.localPeer.hostIdleHint',
                                            'Starte eine kurze Direkt-Verbindung (5 Minuten gültig). Das andere Gerät scannt danach einfach deinen QR-Code.',
                                        )}
                                    </p>
                                    <Button
                                        type="button"
                                        variant="primary"
                                        disabled={isStartingHost}
                                        onClick={() => void handleStartHost()}
                                        data-testid="local-peer-host-toggle-btn"
                                        className="w-full gap-2"
                                    >
                                        {isStartingHost ? (
                                            <Loader2 size={16} className="animate-spin" />
                                        ) : (
                                            <Wifi size={16} />
                                        )}
                                        <span>
                                            {t('transfer.localPeer.startHostBtn', 'Verbindung anbieten')}
                                        </span>
                                    </Button>
                                </div>
                            ) : (
                                <div className="space-y-3">
                                    <div className="flex flex-col items-center justify-center p-4 bg-white border border-theme-subtle rounded-2xl">
                                        <QrCodeDisplay
                                            svg={hostQrSvg}
                                            value={hostSession.connectUri}
                                            size={220}
                                            includeMargin={false}
                                            renderAs="inline"
                                            qrTestId="local-peer-host-qr"
                                            ariaLabel={t(
                                                'transfer.localPeer.hostQrLabel',
                                                'Direkt-Verbindungs-QR-Code',
                                            )}
                                            caption={t(
                                                'transfer.localPeer.hostQrCaption',
                                                'Im selben WLAN auf „Verbinden & abgleichen“ scannen.',
                                            )}
                                        />
                                    </div>

                                    <div className="flex flex-wrap items-center justify-between gap-2 text-xs text-theme-light px-1">
                                        <span>
                                            {t('transfer.localPeer.localIpLabel', 'WLAN-Adresse')}:{' '}
                                            <strong className="text-theme-secondary font-mono">
                                                {hostSession.localIps[0] ?? 'LAN'}:{hostSession.port}
                                            </strong>
                                        </span>
                                        <Button
                                            type="button"
                                            size="xs"
                                            variant="outline"
                                            onClick={() => void stopHostQuietly()}
                                            data-testid="local-peer-host-toggle-btn"
                                            className="gap-1 text-rose-600 border-rose-200 hover:bg-rose-50"
                                        >
                                            <WifiOff size={13} />
                                            <span>{t('transfer.localPeer.stopHostBtn', 'Beenden')}</span>
                                        </Button>
                                    </div>

                                    <CopyButton
                                        value={hostSession.connectUri}
                                        variant="outline"
                                        size="sm"
                                        label={t('transfer.localPeer.copyLinkBtn', 'Verbindungslink kopieren')}
                                        copiedLabel={t('common.copied', 'Kopiert!')}
                                        className="w-full"
                                        data-testid="local-peer-host-copy-uri"
                                    />

                                    {hostSession.receivedExchanges.length > 0 && (
                                        <div
                                            className="space-y-2 pt-1"
                                            data-testid="local-peer-host-exchanges"
                                        >
                                            {hostSession.receivedExchanges.map((ex, idx) => (
                                                <div
                                                    key={`${ex.peerDid}-${idx}`}
                                                    className="p-3 bg-emerald-50 border border-emerald-200 rounded-2xl text-xs space-y-1"
                                                >
                                                    <div className="flex items-center justify-between gap-2 font-bold text-emerald-900">
                                                        <span className="flex items-center gap-1.5">
                                                            <CheckCircle2 size={15} />
                                                            {ex.peerLabel}
                                                        </span>
                                                        <span className="px-2 py-0.5 rounded-full bg-white border border-emerald-200 font-mono">
                                                            {t('transfer.localPeer.safetyCode', 'Prüfcode')}:{' '}
                                                            {ex.sasCode}
                                                        </span>
                                                    </div>
                                                    {ex.syncSummary && (
                                                        <p className="text-emerald-800">
                                                            {t(
                                                                'transfer.localPeer.hostExchangeSummary',
                                                                'Erhalten: {{cards}} Visitenkarte(n), {{wot}} Vertrauensliste(n).',
                                                                {
                                                                    cards: ex.syncSummary.cardsImported,
                                                                    wot: ex.syncSummary.wotListsImported,
                                                                },
                                                            )}
                                                        </p>
                                                    )}
                                                </div>
                                            ))}
                                        </div>
                                    )}
                                </div>
                            )}
                        </div>
                    ) : (
                        <div className="space-y-3.5" data-testid="local-peer-connect-panel">
                            {connectError && <AlertBanner variant="error">{connectError}</AlertBanner>}

                            <div className="flex flex-wrap gap-2">
                                <Button
                                    type="button"
                                    variant="primary"
                                    size="sm"
                                    onClick={() => setIsScannerOpen(true)}
                                    data-testid="local-peer-scan-btn"
                                    className="flex-1 gap-1.5"
                                >
                                    <QrCode size={15} />
                                    <span>{t('transfer.localPeer.scanQrBtn', 'QR-Code scannen')}</span>
                                </Button>
                                <Button
                                    type="button"
                                    variant="outline"
                                    size="sm"
                                    disabled={isDiscovering}
                                    onClick={() => void handleDiscoverPeers()}
                                    data-testid="local-peer-discover-btn"
                                    className="flex-1 gap-1.5"
                                >
                                    {isDiscovering ? (
                                        <Loader2 size={15} className="animate-spin" />
                                    ) : (
                                        <Radar size={15} />
                                    )}
                                    <span>{t('transfer.localPeer.discoverLanBtn', 'Im WLAN suchen')}</span>
                                </Button>
                            </div>

                            {hasSearchedLan && (
                                <div
                                    className="p-3 bg-slate-50 border border-theme-subtle rounded-2xl text-xs space-y-1.5"
                                    data-testid="local-peer-discovered-list"
                                >
                                    {discoveredPeers.length > 0 ? (
                                        <>
                                            <p className="font-bold text-theme-secondary">
                                                {t(
                                                    'transfer.localPeer.discoveredHeader',
                                                    'Im selben WLAN erreichbar:',
                                                )}
                                            </p>
                                            {discoveredPeers.map((peer) => (
                                                <div
                                                    key={peer.sessionId}
                                                    className="flex items-center justify-between gap-2 px-2.5 py-1.5 bg-white rounded-xl border border-theme-subtle/80"
                                                >
                                                    <span className="font-semibold text-theme-secondary">
                                                        {peer.label}
                                                    </span>
                                                    <span className="font-mono text-theme-light">
                                                        {peer.ip}:{peer.port}
                                                    </span>
                                                </div>
                                            ))}
                                            <p className="text-[11px] text-theme-light">
                                                {t(
                                                    'transfer.localPeer.discoveredScanHint',
                                                    'Zur geschützten Kopplung jetzt kurz den QR-Code vom gefundenen Gerät scannen oder dessen Link einfügen.',
                                                )}
                                            </p>
                                        </>
                                    ) : (
                                        <p className="text-theme-light leading-relaxed">
                                            {t(
                                                'transfer.localPeer.noPeersFoundHint',
                                                'Kein Gerät im WLAN gefunden. Prüfe, ob beide Geräte im selben WLAN sind (manche Gast-WLANs blockieren Direktverbindungen).',
                                            )}
                                        </p>
                                    )}
                                </div>
                            )}

                            <div className="space-y-1.5">
                                <div className="flex items-center justify-between gap-2">
                                    <span className="text-xs font-bold text-theme-secondary">
                                        {t('transfer.localPeer.connectUriLabel', 'Verbindungslink')}
                                    </span>
                                    <Button
                                        type="button"
                                        size="xs"
                                        variant="outline"
                                        onClick={async () => {
                                            const clip = await readFromClipboard();
                                            if (!clip.error && clip.text.trim()) {
                                                setConnectUri(extractPeerUriFromText(clip.text));
                                            }
                                        }}
                                    >
                                        <ClipboardPaste size={12} className="mr-1" />
                                        {t(
                                            'common.pasteFromClipboard',
                                            'Aus Zwischenablage einfügen',
                                        )}
                                    </Button>
                                </div>
                                <Textarea
                                    rows={2}
                                    value={connectUri}
                                    onChange={(e) => setConnectUri(e.target.value)}
                                    placeholder="humoco://peer?..."
                                    data-testid="local-peer-connect-uri-input"
                                />
                            </div>

                            <Button
                                type="button"
                                variant="primary"
                                disabled={isSyncing || !connectUri.trim()}
                                onClick={() => void handleSyncWithPeer()}
                                data-testid="local-peer-sync-submit-btn"
                                className="w-full gap-2"
                            >
                                {isSyncing ? (
                                    <Loader2 size={16} className="animate-spin" />
                                ) : (
                                    <Wifi size={16} />
                                )}
                                <span>{t('transfer.localPeer.syncNowBtn', 'Jetzt abgleichen')}</span>
                            </Button>

                            {syncResult && (
                                <AlertBanner
                                    variant="success"
                                    title={t('transfer.localPeer.syncSuccessTitle', 'Direkt-Abgleich abgeschlossen')}
                                    data-testid="local-peer-sync-result"
                                >
                                    <div className="space-y-1 text-xs">
                                        <div className="flex flex-wrap items-center justify-between gap-2">
                                            <span className="font-bold">
                                                {syncResult.exchange.peerLabel}
                                            </span>
                                            <span className="px-2 py-0.5 rounded-full bg-white border border-emerald-200 font-mono">
                                                {t('transfer.localPeer.safetyCode', 'Prüfcode')}:{' '}
                                                {syncResult.exchange.sasCode}
                                            </span>
                                        </div>
                                        <p>
                                            {t(
                                                'transfer.localPeer.syncResultDetails',
                                                'Übernommen: {{cards}} Visitenkarte(n), {{wot}} Vertrauensliste(n). Gesendet: {{sentCards}} Visitenkarte(n).',
                                                {
                                                    cards: syncResult.syncSummary.cardsImported,
                                                    wot: syncResult.syncSummary.wotListsImported,
                                                    sentCards: syncResult.syncSummary.sentCardsCount,
                                                },
                                            )}
                                        </p>
                                        <p className="text-[11px] opacity-85">
                                            {syncResult.syncSummary.peerTrustLevel >= 1
                                                ? t(
                                                      'transfer.localPeer.trustedSyncBadge',
                                                      'Vertrauter Kontakt: Vollständiger Freundes-Abgleich aktiv.',
                                                  )
                                                : t(
                                                      'transfer.localPeer.strangerSyncBadge',
                                                      'Unbekannter Kontakt: Nur eigene veröffentlichte Visitenkarte geteilt.',
                                                  )}
                                        </p>
                                    </div>
                                </AlertBanner>
                            )}
                        </div>
                    )}
                </div>
            </ModalShell>

            <QrScannerModal
                isOpen={isScannerOpen}
                onClose={() => setIsScannerOpen(false)}
                onScan={(text) => {
                    const uri = extractPeerUriFromText(text);
                    setIsScannerOpen(false);
                    void handleSyncWithPeer(uri);
                }}
                title={t('transfer.localPeer.scanQrTitle', 'Direkt-Verbindung scannen')}
                hint={t(
                    'transfer.localPeer.scanQrHint',
                    'Halte die Kamera auf den Direkt-Verbindungs-QR-Code des anderen Geräts.',
                )}
            />
        </>
    );
};
