import React, { useCallback, useEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import {
    CheckCircle2,
    ClipboardPaste,
    FileCheck,
    Loader2,
    QrCode,
    ShieldCheck,
    UserPlus,
    Wifi,
    WifiOff,
} from 'lucide-react';
import { ModalShell } from '../ui/ModalShell';
import { SegmentedTabs, SegmentedTabItem } from '../ui/SegmentedTabs';
import { Button } from '../ui/Button';
import { AlertBanner } from '../ui/AlertBanner';
import { CopyButton } from '../ui/CopyButton';
import { Disclosure } from '../ui/Disclosure';
import { Advanced } from '../ui/Advanced';
import { QrCodeDisplay } from '../ui/QrCodeDisplay';
import { QrScannerModal } from '../ui/QrScannerModal';
import { Textarea } from '../ui/Textarea';
import {
    decodePeerItemBytes,
    localPeerService,
    type LocalPeerHostSession,
    type LocalPeerSyncExchangeResult,
} from '../../services/localPeerService';
import { profileService } from '../../services/profileService';
import { protectCommandOptions } from '../../services/commandPolicy';
import { useOptionalSession } from '../../context/SessionContext';
import { APP_EVENTS, emitAppEvent } from '../../utils/appEvents';
import { readFromClipboard } from '../../utils/clipboard';
import { translateError } from '../../utils/errorHelper';
import { buildContactUri, extractPeerUri } from '../../utils/humocoUri';

export interface LocalPeerSyncModalProps {
    isOpen: boolean;
    onClose: () => void;
    initialMode?: 'host' | 'connect';
    initialConnectUri?: string;
    bundleId?: string;
    recipientName?: string;
    onHandoverComplete?: () => void;
    onHandoverDismiss?: () => void;
    onOpenReceivedFile?: (item: { filename: string; bytes: number[] }) => void;
    onSyncSuccess?: () => void;
}

type SyncTabMode = 'host' | 'connect';

function extractDisplayUri(raw: string): string {
    return extractPeerUri(raw) ?? raw.trim();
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
    bundleId,
    recipientName,
    onHandoverComplete,
    onHandoverDismiss,
    onOpenReceivedFile,
    onSyncSuccess,
}) => {
    const { t } = useTranslation();
    const session = useOptionalSession();
    const isHandoverMode = Boolean(bundleId);

    const [mode, setMode] = useState<SyncTabMode>(isHandoverMode ? 'host' : initialMode);
    const [shareCards, setShareCards] = useState(true);
    const [shareWot, setShareWot] = useState(true);

    // Host tab state
    const [hostSession, setHostSession] = useState<LocalPeerHostSession | null>(null);
    const [hostQrSvg, setHostQrSvg] = useState<string | null>(null);
    const [isStartingHost, setIsStartingHost] = useState(false);
    const [hostError, setHostError] = useState<string | null>(null);
    const [completedHandover, setCompletedHandover] = useState<{
        peerLabel: string;
        sasCode: string;
    } | null>(null);
    const seenHostExchangesRef = useRef(0);
    const handoverNotifiedRef = useRef(false);
    const isOpenRef = useRef(isOpen);
    isOpenRef.current = isOpen;
    const hostReqSeqRef = useRef(0);
    const syncReqSeqRef = useRef(0);
    const startHostRef = useRef<() => Promise<void>>(async () => {});

    // Connect tab state
    const [connectUri, setConnectUri] = useState(initialConnectUri);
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
        const reqSeq = ++hostReqSeqRef.current;
        setHostSession(null);
        setHostQrSvg(null);
        seenHostExchangesRef.current = 0;
        try {
            await localPeerService.stopSession();
        } catch {
            // Best-effort cleanup on modal close or switch
        }
        if (reqSeq === hostReqSeqRef.current) {
            setHostSession(null);
            setHostQrSvg(null);
            seenHostExchangesRef.current = 0;
        }
    }, []);

    useEffect(() => {
        syncReqSeqRef.current += 1;
        if (!isOpen) {
            void stopHostQuietly();
            setCompletedHandover(null);
            return;
        }
        setMode(bundleId ? 'host' : initialMode);
        setConnectUri(initialConnectUri);
        setHostError(null);
        setConnectError(null);
        setSyncResult(null);
        setCompletedHandover(null);
        setIsScannerOpen(false);
        setIsSyncing(false);
        handoverNotifiedRef.current = false;
        if (bundleId) {
            // Auto-start handover QR session without launching a racing stopHostQuietly();
            // the backend command stops any previous host session before binding.
            hostReqSeqRef.current += 1;
            setHostSession(null);
            setHostQrSvg(null);
            seenHostExchangesRef.current = 0;
            void startHostRef.current();
        } else {
            void stopHostQuietly();
            setIsStartingHost(false);
        }
    }, [isOpen, initialMode, initialConnectUri, bundleId, stopHostQuietly]);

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
        const pollIntervalMs = isHandoverMode ? 750 : 2000;
        const timer = window.setInterval(() => {
            void localPeerService
                .getSessionStatus()
                .then((snap) => {
                    if (cancelled) return;
                    if (!snap) {
                        setHostSession(null);
                        return;
                    }
                    const count = snap.receivedExchanges.length;
                    if (count > seenHostExchangesRef.current) {
                        const newItems = snap.receivedExchanges.slice(seenHostExchangesRef.current);
                        seenHostExchangesRef.current = count;
                        if (isHandoverMode && !handoverNotifiedRef.current) {
                            const delivered = newItems[0];
                            handoverNotifiedRef.current = true;
                            setCompletedHandover({
                                peerLabel: delivered.peerLabel || recipientName || '',
                                sasCode: delivered.sasCode,
                            });
                            onHandoverComplete?.();
                            void stopHostQuietly();
                            return;
                        }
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
                    setHostSession(snap);
                })
                .catch(() => {});
        }, pollIntervalMs);
        return () => {
            cancelled = true;
            window.clearInterval(timer);
        };
    }, [
        isOpen,
        hostSession?.active,
        isHandoverMode,
        recipientName,
        stopHostQuietly,
        onHandoverComplete,
        onSyncSuccess,
    ]);

    const formatHostError = useCallback(
        (err: unknown): string => {
            const raw = translateError(err, t);
            if (/No active local Wi-Fi or LAN IPv4 address/i.test(raw)) {
                return t(
                    'transfer.localPeer.noWifiHint',
                    'Kein gemeinsames WLAN aktiv — nutze einfach Teilen (Quick Share / Bluetooth) oder einen Handy-Hotspot.',
                );
            }
            return raw;
        },
        [t],
    );

    const handleStartHost = async () => {
        const reqSeq = ++hostReqSeqRef.current;
        setIsStartingHost(true);
        setHostError(null);
        seenHostExchangesRef.current = 0;
        try {
            const started = await runProtected('start_local_peer_session', async (pwd) =>
                localPeerService.startSession({
                    bundleId,
                    syncOptions: isHandoverMode ? undefined : { shareCards, shareWot },
                    password: pwd || undefined,
                }),
            );
            if (!isOpenRef.current || reqSeq !== hostReqSeqRef.current) {
                if (started) {
                    void localPeerService.stopSession().catch(() => {});
                }
                return;
            }
            if (!started) return;
            setHostSession(started);
        } catch (err) {
            if (isOpenRef.current && reqSeq === hostReqSeqRef.current) {
                setHostError(formatHostError(err));
            }
        } finally {
            if (reqSeq === hostReqSeqRef.current) {
                setIsStartingHost(false);
            }
        }
    };
    startHostRef.current = handleStartHost;

    const handleSyncWithPeer = async (uriOverride?: string) => {
        const targetUri = extractDisplayUri(uriOverride ?? connectUri);
        if (!targetUri) {
            setConnectError(
                t(
                    'transfer.localPeer.emptyUriError',
                    'Bitte zuerst den QR-Code vom anderen Gerät scannen oder seinen Verbindungslink einfügen.',
                ),
            );
            return;
        }
        const reqSeq = ++syncReqSeqRef.current;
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
            if (!isOpenRef.current || reqSeq !== syncReqSeqRef.current) return;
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
            if (isOpenRef.current && reqSeq === syncReqSeqRef.current) {
                setConnectError(translateError(err, t));
            }
        } finally {
            if (reqSeq === syncReqSeqRef.current) {
                setIsSyncing(false);
            }
        }
    };

    const handleSaveAsContact = (peerDid: string, peerLabel: string) => {
        void stopHostQuietly();
        onClose();
        window.dispatchEvent(
            new CustomEvent('humoco:deeplink', {
                detail: buildContactUri({ did: peerDid, name: peerLabel }),
            }),
        );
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

    const renderZeroOrSummaryText = (
        trustLevel: number,
        cardsImported: number,
        wotListsImported: number,
        sentCardsCount?: number,
    ) => {
        if (cardsImported === 0 && wotListsImported === 0) {
            if (trustLevel >= 1) {
                return t('transfer.localPeer.upToDateHint', 'Alles bereits auf dem neuesten Stand.');
            }
            return t(
                'transfer.localPeer.strangerSaveHint',
                'Verbunden — für den vollen Austausch speichere diese Person zuerst als Kontakt und stufe euer Vertrauen ein.',
            );
        }
        if (sentCardsCount !== undefined) {
            return t(
                'transfer.localPeer.syncResultDetails',
                'Übernommen: {{cards}} Visitenkarte(n), {{wot}} Vertrauensliste(n). Gesendet: {{sentCards}} Visitenkarte(n).',
                {
                    cards: cardsImported,
                    wot: wotListsImported,
                    sentCards: sentCardsCount,
                },
            );
        }
        return t(
            'transfer.localPeer.hostExchangeSummary',
            'Erhalten: {{cards}} Visitenkarte(n), {{wot}} Vertrauensliste(n).',
            {
                cards: cardsImported,
                wot: wotListsImported,
            },
        );
    };

    const handleModalClose = useCallback(() => {
        const shouldDismissParent = isHandoverMode && completedHandover !== null;
        void stopHostQuietly();
        onClose();
        if (shouldDismissParent) {
            onHandoverDismiss?.();
        }
    }, [isHandoverMode, completedHandover, stopHostQuietly, onClose, onHandoverDismiss]);

    const transferItem = syncResult?.exchange.receivedItems.find(
        (item) => item.kind === 'transfer',
    );

    const isHandoverCompleted = isHandoverMode && completedHandover !== null;

    const modalTitle = isHandoverCompleted
        ? t('transfer.localPeer.handoverSuccessTitle', 'Zahlung übergeben')
        : isHandoverMode
          ? t('transfer.localPeer.handoverModalTitle', 'Zahlung direkt im WLAN übergeben')
          : t('transfer.localPeer.modalTitle', 'Direkt im WLAN abgleichen');

    const modalDescription = isHandoverCompleted
        ? undefined
        : isHandoverMode
          ? recipientName
              ? t(
                    'transfer.localPeer.handoverModalDescNamed',
                    'Zeige {{name}} diesen QR-Code im selben WLAN — die Zahlung wird direkt und verschlüsselt übergeben.',
                    { name: recipientName },
                )
              : t(
                    'transfer.localPeer.handoverModalDesc',
                    'Zeige der Person diesen QR-Code im selben WLAN — die Zahlung wird direkt und verschlüsselt übergeben.',
                )
          : t(
                'transfer.localPeer.modalDesc',
                'Visitenkarten und Vertrauenslisten direkt verschlüsselt von Gerät zu Gerät im selben WLAN austauschen — ganz ohne Umweg.',
            );

    return (
        <>
            <ModalShell
                isOpen={isOpen}
                onClose={handleModalClose}
                maxWidth="md"
                title={modalTitle}
                description={modalDescription}
            >
                <div className="space-y-4 py-1">
                    {!isHandoverMode && (
                        <SegmentedTabs<SyncTabMode>
                            tabs={tabs}
                            activeTab={mode}
                            onChange={setMode}
                            fullWidth
                        />
                    )}

                    {mode === 'host' || isHandoverMode ? (
                        <div className="space-y-4" data-testid="local-peer-host-panel">
                            {hostError && <AlertBanner variant="error">{hostError}</AlertBanner>}

                            {isHandoverCompleted ? (
                                <div
                                    className="p-6 bg-emerald-50 border border-emerald-200 rounded-2xl text-center space-y-4"
                                    data-testid="local-peer-handover-success"
                                >
                                    <div className="mx-auto w-14 h-14 rounded-full bg-emerald-100 text-emerald-600 flex items-center justify-center">
                                        <CheckCircle2 size={32} />
                                    </div>
                                    <div className="space-y-1.5">
                                        <h3 className="text-base font-bold text-emerald-950">
                                            {completedHandover.peerLabel
                                                ? t(
                                                      'transfer.localPeer.handoverDelivered',
                                                      'Zahlung an {{name}} übergeben!',
                                                      { name: completedHandover.peerLabel },
                                                  )
                                                : t(
                                                      'transfer.localPeer.handoverDeliveredGeneric',
                                                      'Zahlung erfolgreich übergeben!',
                                                  )}
                                        </h3>
                                        <p className="text-xs text-emerald-900/80 leading-relaxed">
                                            {t(
                                                'transfer.localPeer.handoverSuccessHint',
                                                'Die Zahlung wurde direkt im WLAN übertragen. Die empfangende Person kann sie jetzt prüfen und annehmen.',
                                            )}
                                        </p>
                                    </div>
                                    <div className="inline-flex items-center gap-1.5 px-3 py-1 rounded-full bg-white border border-emerald-200 text-xs font-mono text-emerald-900">
                                        <span>{t('transfer.localPeer.safetyCode', 'Prüfcode')}:</span>
                                        <strong>{completedHandover.sasCode}</strong>
                                    </div>
                                    <Button
                                        type="button"
                                        variant="primary"
                                        size="lg"
                                        onClick={handleModalClose}
                                        data-testid="local-peer-handover-done-btn"
                                        className="w-full"
                                    >
                                        {t(
                                            'transfer.localPeer.handoverFinishBtn',
                                            'Fertig – zum Dashboard',
                                        )}
                                    </Button>
                                </div>
                            ) : !hostSession?.active ? (
                                <div className="p-5 bg-white border border-theme-subtle rounded-2xl text-center space-y-3">
                                    <p className="text-xs text-theme-light leading-relaxed">
                                        {isHandoverMode
                                            ? t(
                                                  'transfer.localPeer.handoverIdleHint',
                                                  'Starte die Direkt-Übergabe (5 Minuten gültig). Nur die empfangende Person kann die Zahlung danach per QR-Code abholen.',
                                              )
                                            : t(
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
                                            {isHandoverMode
                                                ? t(
                                                      'transfer.localPeer.startHandoverBtn',
                                                      'QR-Code für Übergabe anzeigen',
                                                  )
                                                : t(
                                                      'transfer.localPeer.startHostBtn',
                                                      'Verbindung anbieten',
                                                  )}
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
                                            caption={
                                                isHandoverMode
                                                    ? t(
                                                          'transfer.localPeer.handoverQrCaption',
                                                          'Auf dem anderen Gerät über die Kamera oder „Vor Ort abgleichen“ scannen.',
                                                      )
                                                    : t(
                                                          'transfer.localPeer.hostQrCaption',
                                                          'Im selben WLAN auf „Verbinden & abgleichen“ scannen.',
                                                      )
                                            }
                                        />
                                    </div>

                                    <div className="flex flex-wrap items-center justify-between gap-2 text-xs text-theme-light px-1">
                                        <Advanced>
                                            <span>
                                                {t('transfer.localPeer.localIpLabel', 'WLAN-Adresse')}:{' '}
                                                <strong className="text-theme-secondary font-mono">
                                                    {hostSession.localIps[0] ?? 'LAN'}:{hostSession.port}
                                                </strong>
                                            </span>
                                        </Advanced>
                                        <Button
                                            type="button"
                                            size="xs"
                                            variant="outline"
                                            onClick={() => void stopHostQuietly()}
                                            data-testid="local-peer-host-toggle-btn"
                                            className="gap-1 text-rose-600 border-rose-200 hover:bg-rose-50 ml-auto"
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
                                                    className="p-3 bg-emerald-50 border border-emerald-200 rounded-2xl text-xs space-y-2"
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
                                                    {isHandoverMode ? (
                                                        <p className="text-emerald-800 font-medium">
                                                            {t(
                                                                'transfer.localPeer.handoverDelivered',
                                                                'Zahlung an {{name}} übergeben!',
                                                                { name: ex.peerLabel },
                                                            )}
                                                        </p>
                                                    ) : (
                                                        ex.syncSummary && (
                                                            <>
                                                                <p className="text-emerald-800">
                                                                    {renderZeroOrSummaryText(
                                                                        ex.syncSummary.peerTrustLevel,
                                                                        ex.syncSummary.cardsImported,
                                                                        ex.syncSummary.wotListsImported,
                                                                    )}
                                                                </p>
                                                                {ex.syncSummary.peerTrustLevel === 0 && (
                                                                    <Button
                                                                        type="button"
                                                                        size="xs"
                                                                        variant="outline"
                                                                        onClick={() =>
                                                                            handleSaveAsContact(
                                                                                ex.peerDid,
                                                                                ex.peerLabel,
                                                                            )
                                                                        }
                                                                        data-testid="local-peer-save-contact-btn"
                                                                        className="gap-1.5 bg-white border-emerald-300 text-emerald-900 hover:bg-emerald-100"
                                                                    >
                                                                        <UserPlus size={13} />
                                                                        <span>
                                                                            {t(
                                                                                'transfer.localPeer.saveAsContactBtn',
                                                                                'Als Kontakt speichern',
                                                                            )}
                                                                        </span>
                                                                    </Button>
                                                                )}
                                                            </>
                                                        )
                                                    )}
                                                </div>
                                            ))}
                                        </div>
                                    )}
                                </div>
                            )}

                            {!isHandoverMode && (
                                <Disclosure
                                    title={
                                        <span className="text-xs font-bold text-theme-secondary">
                                            {t(
                                                'transfer.localPeer.whatIsSharedTitle',
                                                'Was wird getauscht?',
                                            )}
                                        </span>
                                    }
                                    toggleTestId="local-peer-options-toggle"
                                    className="bg-slate-50 border border-theme-subtle rounded-2xl"
                                    contentClassName="px-4 pb-3.5 space-y-2.5"
                                >
                                    <div className="flex flex-wrap gap-4">
                                        <label className="flex items-center gap-2 text-xs font-semibold text-theme-secondary cursor-pointer select-none">
                                            <input
                                                type="checkbox"
                                                checked={shareCards}
                                                onChange={(e) => setShareCards(e.target.checked)}
                                                className="rounded accent-theme-primary h-4 w-4"
                                                data-testid="local-peer-share-cards-checkbox"
                                            />
                                            <span>
                                                {t(
                                                    'transfer.localPeer.shareCardsOption',
                                                    'Visitenkarten austauschen',
                                                )}
                                            </span>
                                        </label>
                                        <label className="flex items-center gap-2 text-xs font-semibold text-theme-secondary cursor-pointer select-none">
                                            <input
                                                type="checkbox"
                                                checked={shareWot}
                                                onChange={(e) => setShareWot(e.target.checked)}
                                                className="rounded accent-theme-primary h-4 w-4"
                                                data-testid="local-peer-share-wot-checkbox"
                                            />
                                            <span>
                                                {t(
                                                    'transfer.localPeer.shareWotOption',
                                                    'Vertrauenslisten austauschen',
                                                )}
                                            </span>
                                        </label>
                                    </div>
                                    <p className="text-[11px] text-theme-light leading-relaxed flex items-start gap-1.5">
                                        <ShieldCheck
                                            size={14}
                                            className="shrink-0 mt-0.5 text-emerald-600"
                                        />
                                        <span>
                                            {t(
                                                'transfer.localPeer.strangerPrivacyHint',
                                                'Unbekannte Personen erhalten höchstens deine eigene veröffentlichte Visitenkarte. Nur vertraute Kontakte tauschen zusätzliche Visitenkarten und Vertrauenslisten aus.',
                                            )}
                                        </span>
                                    </p>
                                </Disclosure>
                            )}
                        </div>
                    ) : (
                        <div className="space-y-3.5" data-testid="local-peer-connect-panel">
                            {connectError && <AlertBanner variant="error">{connectError}</AlertBanner>}

                            <Button
                                type="button"
                                variant="primary"
                                size="lg"
                                disabled={isSyncing}
                                onClick={() => setIsScannerOpen(true)}
                                data-testid="local-peer-scan-btn"
                                className="w-full gap-2 py-3.5"
                            >
                                {isSyncing ? (
                                    <Loader2 size={18} className="animate-spin" />
                                ) : (
                                    <QrCode size={18} />
                                )}
                                <span>{t('transfer.localPeer.scanQrBtn', 'QR-Code scannen')}</span>
                            </Button>

                            <Disclosure
                                title={
                                    <span className="text-xs font-bold text-theme-secondary">
                                        {t(
                                            'transfer.localPeer.manualLinkToggle',
                                            'Verbindungslink manuell einfügen',
                                        )}
                                    </span>
                                }
                                defaultOpen={Boolean(initialConnectUri)}
                                toggleTestId="local-peer-manual-link-toggle"
                                className="bg-slate-50 border border-theme-subtle rounded-2xl"
                                contentClassName="px-4 pb-4 space-y-2.5"
                            >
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
                                                setConnectUri(extractDisplayUri(clip.text));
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
                                    <span>
                                        {t('transfer.localPeer.syncNowBtn', 'Jetzt verbinden')}
                                    </span>
                                </Button>
                            </Disclosure>

                            {transferItem && (
                                <div
                                    className="p-4 bg-emerald-50 border border-emerald-200 rounded-2xl space-y-3"
                                    data-testid="local-peer-received-transfer-card"
                                >
                                    <div className="flex items-start gap-2.5 text-emerald-900">
                                        <FileCheck size={18} className="shrink-0 mt-0.5 text-emerald-600" />
                                        <div className="space-y-0.5 text-xs">
                                            <p className="font-bold">
                                                {t(
                                                    'transfer.localPeer.receivedTransferTitle',
                                                    'Zahlung von {{name}} empfangen — Jetzt prüfen & öffnen',
                                                    { name: syncResult?.exchange.peerLabel ?? '' },
                                                )}
                                            </p>
                                            <p className="text-emerald-800/90 font-mono text-[11px]">
                                                {transferItem.filename}
                                            </p>
                                        </div>
                                    </div>
                                    <Button
                                        type="button"
                                        variant="primary"
                                        size="sm"
                                        data-testid="local-peer-open-transfer-btn"
                                        onClick={() => {
                                            const decodedBytes = decodePeerItemBytes(
                                                transferItem.bytes,
                                            );
                                            void stopHostQuietly();
                                            onClose();
                                            onOpenReceivedFile?.({
                                                filename: transferItem.filename,
                                                bytes: decodedBytes,
                                            });
                                        }}
                                        className="w-full gap-2"
                                    >
                                        <FileCheck size={15} />
                                        <span>
                                            {t(
                                                'transfer.localPeer.openTransferBtn',
                                                'Zahlung prüfen & öffnen',
                                            )}
                                        </span>
                                    </Button>
                                </div>
                            )}

                            {syncResult && (
                                <AlertBanner
                                    variant="success"
                                    title={t(
                                        'transfer.localPeer.syncSuccessTitle',
                                        'Direkt-Abgleich abgeschlossen',
                                    )}
                                    data-testid="local-peer-sync-result"
                                >
                                    <div className="space-y-2 text-xs">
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
                                            {renderZeroOrSummaryText(
                                                syncResult.syncSummary.peerTrustLevel,
                                                syncResult.syncSummary.cardsImported,
                                                syncResult.syncSummary.wotListsImported,
                                                syncResult.syncSummary.sentCardsCount,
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
                                        {syncResult.syncSummary.peerTrustLevel === 0 && (
                                            <Button
                                                type="button"
                                                size="xs"
                                                variant="outline"
                                                onClick={() =>
                                                    handleSaveAsContact(
                                                        syncResult.exchange.peerDid,
                                                        syncResult.exchange.peerLabel,
                                                    )
                                                }
                                                data-testid="local-peer-save-contact-btn"
                                                className="gap-1.5 bg-white border-emerald-300 text-emerald-900 hover:bg-emerald-100"
                                            >
                                                <UserPlus size={13} />
                                                <span>
                                                    {t(
                                                        'transfer.localPeer.saveAsContactBtn',
                                                        'Als Kontakt speichern',
                                                    )}
                                                </span>
                                            </Button>
                                        )}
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
                    const uri = extractDisplayUri(text);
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
