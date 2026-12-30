import React, { useState, useEffect } from 'react';
import { useTranslation } from 'react-i18next';
import { Loader2, AlertCircle, HelpCircle, ClipboardPaste, UploadCloud } from 'lucide-react';
import { UserAvatar } from '../ui/UserAvatar';
import { ModalShell } from '../ui/ModalShell';
import { HelpModal } from '../ui/HelpModal';
import { Button } from '../ui/Button';
import { CopyButton } from '../ui/CopyButton';
import { QrCodeDisplay } from '../ui/QrCodeDisplay';
import {
    QrScannerView,
    decodeQrFromBlob,
    detectImageMimeFromBytes,
} from '../ui/QrScannerModal';
import { Disclosure } from '../ui/Disclosure';
import { SegmentedTabs, SegmentedTabItem } from '../ui/SegmentedTabs';
import { Textarea } from '../ui/Textarea';
import { AlertBanner } from '../ui/AlertBanner';
import { AppState, FrontendQuickContact } from '../../types';
import { FrontendMyMarketProfile } from '../../types/market';
import { profileService } from '../../services/profileService';
import { marketService } from '../../services/marketService';
import { backupService } from '../../services/backupService';
import { useOptionalSession } from '../../context/SessionContext';
import { buildContactUri, parseContactCard, wrapShareLink } from '../../utils/humocoUri';
import { readFromClipboard } from '../../utils/clipboard';
import { openFileAsBytes } from '../../utils/fileIo';
import {
    classifyHumocoFile,
    extractHumocoDeepLink,
    formatCardImportStatusFeedback,
    getReceiveFileDialogFilters,
} from '../../utils/humocoFileClassifier';
import { translateError } from '../../utils/errorHelper';

export interface QuickContactModalProps {
    isOpen: boolean;
    onClose: () => void;
    initialMode?: 'share' | 'receive';
    onNavigate?: (state: AppState) => void;
}

type ModalMode = 'share' | 'receive';

export const QuickContactModal: React.FC<QuickContactModalProps> = ({
    isOpen,
    onClose,
    initialMode = 'share',
    onNavigate,
}) => {
    const { t } = useTranslation();
    const session = useOptionalSession();

    const [modalMode, setModalMode] = useState<ModalMode>(initialMode);
    const [quickContact, setQuickContact] = useState<FrontendQuickContact | null>(null);
    const [marketProfile, setMarketProfile] = useState<FrontendMyMarketProfile | null>(null);
    const [isLoading, setIsLoading] = useState(false);
    const [error, setError] = useState<string | null>(null);
    const [isHelpOpen, setIsHelpOpen] = useState(false);

    const [pasteInput, setPasteInput] = useState('');
    const [pasteError, setPasteError] = useState<string | null>(null);
    const [isProcessingReceive, setIsProcessingReceive] = useState(false);
    const [isManualPasteOpen, setIsManualPasteOpen] = useState(false);
    const [allowOpenToken, setAllowOpenToken] = useState(false);

    useEffect(() => {
        let active = true;
        if (!isOpen) return;
        setModalMode(initialMode);
        setIsLoading(true);
        setError(null);
        setIsHelpOpen(false);
        setPasteInput('');
        setPasteError(null);
        setIsProcessingReceive(false);
        setIsManualPasteOpen(false);
        setAllowOpenToken(false);

        const loadCard = typeof marketService?.getMyMarketProfile === 'function'
            ? marketService.getMyMarketProfile().catch(() => null)
            : Promise.resolve(null);

        Promise.all([profileService.getMyQuickContact(false), loadCard])
            .then(([quickData, cardData]) => {
                if (active) {
                    setQuickContact(quickData);
                    setMarketProfile(cardData);
                }
            })
            .catch(err => {
                if (active) {
                    setError(
                        translateError(err, t) || t('contacts.quickContactLoadError', 'Fehler beim Laden des Schnellkontakts')
                    );
                }
            })
            .finally(() => {
                if (active) setIsLoading(false);
            });

        return () => {
            active = false;
        };
    }, [isOpen, initialMode, t]);

    const runProtected = <T,>(fn: (pwd: string | null) => Promise<T>) =>
        session ? session.protectAction(fn) : fn(null);

    const processIncomingText = async (rawText: string) => {
        const raw = rawText.trim();
        if (!raw) {
            setPasteError(t('common.pasteEmptyInput', 'Bitte zuerst einen Link, Code oder Inhalt einfügen.'));
            setIsManualPasteOpen(true);
            return;
        }
        setPasteError(null);
        setIsProcessingReceive(true);
        try {
            const deepLink = extractHumocoDeepLink(raw);
            if (deepLink) {
                setPasteInput('');
                onClose();
                window.dispatchEvent(new CustomEvent('humoco:deeplink', { detail: deepLink }));
                return;
            }

            const classification = classifyHumocoFile({ text: raw });
            if (classification.kind === 'card') {
                const res = await runProtected(async (pwd) =>
                    marketService.importContactCard(raw, pwd || undefined)
                );
                if (res && res.status === 'accepted' && res.did) {
                    setPasteInput('');
                    onClose();
                    onNavigate?.({ view: 'marketplace', selectedDid: res.did });
                    return;
                }
                if (res) {
                    setPasteError(formatCardImportStatusFeedback(res.status, t));
                    setIsManualPasteOpen(true);
                    return;
                }
                return;
            }
            if (classification.kind !== 'unknown' && classification.kind !== 'backup') {
                const bytes = Array.from(new TextEncoder().encode(raw));
                setPasteInput('');
                onClose();
                onNavigate?.({
                    view: 'receive_bundle',
                    droppedFile: { name: 'eingefuegt.humoco', bytes },
                });
                return;
            }

            const contact = parseContactCard(raw);
            if (contact) {
                setPasteInput('');
                onClose();
                onNavigate?.({ view: 'address_book', initialContactPayload: raw });
                return;
            }

            setPasteError(
                t(
                    'common.pasteUnrecognized',
                    'Kein gültiger Link (humoco://…), Kontakt-Code oder Zahlungs-Inhalt erkannt.'
                )
            );
            setIsManualPasteOpen(true);
        } catch (err) {
            setPasteError(translateError(err, t));
            setIsManualPasteOpen(true);
        } finally {
            setIsProcessingReceive(false);
        }
    };

    const handleSelectIncomingFile = async () => {
        setPasteError(null);
        setIsProcessingReceive(true);
        try {
            const picked = await openFileAsBytes({
                filters: getReceiveFileDialogFilters(t, { includeQrImages: true }),
                protectAction: session?.protectAction,
            });
            if (!picked) return;
            const fileName = picked.path.split(/[\\/]/).pop() || 'eingefuegt.humoco';
            const bytes = picked.bytes;

            // Detect QR images by magic bytes so extensionless Android content:// screenshots work too.
            const imageMime = detectImageMimeFromBytes(bytes);
            if (imageMime) {
                const blob = new Blob([new Uint8Array(bytes)], { type: imageMime });
                const qrResult = await decodeQrFromBlob(blob).catch(() => ({ raw: null }));
                if (qrResult.raw) {
                    setPasteInput(qrResult.raw);
                    await processIncomingText(qrResult.raw);
                    return;
                }
                setPasteError(t('common.qrImageNoCodeFound'));
                return;
            }

            const classification = classifyHumocoFile({ fileName, bytes });
            if (classification.kind === 'deeplink' && classification.deepLink) {
                onClose();
                window.dispatchEvent(new CustomEvent('humoco:deeplink', { detail: classification.deepLink }));
                return;
            }
            if (classification.kind === 'backup') {
                const stagedPath = await backupService.stageDroppedBackupBytes(bytes);
                onClose();
                onNavigate?.({
                    view: 'restore_backup',
                    initialMethod: 'file_or_folder',
                    initialBackupPath: stagedPath,
                });
                return;
            }
            if (classification.kind === 'card') {
                const text = new TextDecoder().decode(new Uint8Array(bytes));
                const res = await runProtected(async (pwd) =>
                    marketService.importContactCard(text, pwd || undefined)
                );
                if (res && res.status === 'accepted' && res.did) {
                    onClose();
                    onNavigate?.({ view: 'marketplace', selectedDid: res.did });
                    return;
                }
                if (res) {
                    setPasteError(formatCardImportStatusFeedback(res.status, t));
                    return;
                }
                return;
            }
            if (classification.kind !== 'unknown') {
                onClose();
                onNavigate?.({
                    view: 'receive_bundle',
                    droppedFile: { name: fileName, bytes },
                });
                return;
            }
            const decodedText = new TextDecoder().decode(new Uint8Array(bytes));
            await processIncomingText(decodedText);
        } catch (err) {
            setPasteError(translateError(err, t));
        } finally {
            setIsProcessingReceive(false);
        }
    };

    const handleReadClipboard = async () => {
        setPasteError(null);
        setIsProcessingReceive(true);
        try {
            const res = await readFromClipboard();
            if (res.error || !res.text.trim()) {
                setPasteError(t('common.pasteClipboardEmpty', 'Zwischenablage ist leer oder nicht lesbar.'));
                setIsManualPasteOpen(true);
                return;
            }
            setPasteInput(res.text);
            await processIncomingText(res.text);
        } finally {
            setIsProcessingReceive(false);
        }
    };

    const modeTabs: SegmentedTabItem<ModalMode>[] = [
        {
            id: 'share',
            label: t('contacts.shareProfileModalTitle', 'Mein Profil teilen'),
            testId: 'quick-modal-mode-share',
        },
        {
            id: 'receive',
            label: t('common.scanAndPasteTab', 'Scannen & Einfügen'),
            testId: 'quick-modal-mode-receive',
        },
    ];

    const parsedQuickContactUri = quickContact?.uri ? parseContactCard(quickContact.uri) : null;
    const canonicalQuickContactUri = quickContact
        ? buildContactUri({
              did: quickContact.did,
              name: quickContact.name || undefined,
              syncUrls: quickContact.syncUrls.length > 0 ? quickContact.syncUrls : undefined,
              postSlotIdB64: parsedQuickContactUri?.postSlotIdB64,
              postOpenTokenB64: allowOpenToken ? parsedQuickContactUri?.postOpenTokenB64 : undefined,
          })
        : '';
    const quickContactCopyText = canonicalQuickContactUri
        ? wrapShareLink(canonicalQuickContactUri) ?? canonicalQuickContactUri
        : '';

    const handleToggleAllowOpenToken = async (checked: boolean) => {
        setAllowOpenToken(checked);
        try {
            const refreshed = await profileService.getMyQuickContact(checked);
            if (refreshed) {
                setQuickContact(refreshed);
            }
        } catch (err) {
            setError(
                translateError(err, t) ||
                    t('contacts.quickContactLoadError', 'Fehler beim Laden des Schnellkontakts'),
            );
        }
    };

    return (
        <>
            <ModalShell
                isOpen={isOpen}
                onClose={onClose}
                closeOnEscape={!isHelpOpen}
                maxWidth="md"
                title={
                    modalMode === 'share'
                        ? t('contacts.shareProfileModalTitle', 'Mein Profil teilen')
                        : t('common.scanAndPasteTab', 'Scannen & Einfügen')
                }
                description={
                    modalMode === 'share' ? (
                        <span className="inline-flex flex-wrap items-center gap-x-2 gap-y-1">
                            <span>
                                {t(
                                    'contacts.shareProfileModalDesc',
                                    'Verbinde dich per QR oder Link – so starten Zahlungen, Vertrauen und Angebote.'
                                )}
                            </span>
                            <button
                                type="button"
                                onClick={() => setIsHelpOpen(true)}
                                data-testid="quick-contact-why-important-btn"
                                className="inline-flex items-center gap-1 text-xs font-semibold text-theme-primary hover:underline cursor-pointer whitespace-nowrap"
                            >
                                <HelpCircle size={13} className="shrink-0" />
                                <span>{t('contacts.shareWhyImportantBtn', 'Warum ist das so wichtig?')}</span>
                            </button>
                        </span>
                    ) : (
                        t('common.pasteModalDesc', 'Scanne einen QR-Code, öffne eine Datei oder füge einen humoco://-Link bzw. eine Nachricht direkt hier ein.')
                    )
                }
            >
                <div className="space-y-4 py-1">
                    <SegmentedTabs<ModalMode>
                        tabs={modeTabs}
                        activeTab={modalMode}
                        onChange={(next) => {
                            setModalMode(next);
                            setPasteError(null);
                            if (next !== 'receive') {
                                setIsManualPasteOpen(false);
                            }
                        }}
                        fullWidth
                    />

                    {modalMode === 'share' ? (
                        isLoading ? (
                            <div className="py-12 flex flex-col items-center justify-center gap-3 text-theme-light">
                                <Loader2 className="animate-spin text-theme-primary" size={32} />
                                <span className="text-xs">{t('common.loading', 'Laden...')}</span>
                            </div>
                        ) : error ? (
                            <div className="p-4 bg-rose-50 border border-rose-200 rounded-2xl flex items-center gap-3 text-rose-700 text-xs">
                                <AlertCircle size={18} className="shrink-0" />
                                <span>{error}</span>
                            </div>
                        ) : quickContact ? (
                            <div className="space-y-4">
                                <div className="flex items-start sm:items-center gap-3 p-3 bg-slate-50 border border-theme-subtle/80 rounded-2xl">
                                    <UserAvatar
                                        size={44}
                                        pictureUrl={marketProfile?.profile?.pictureUrl || session?.userAvatarUrl}
                                        name={quickContact.name || quickContact.did}
                                    />
                                    <div className="min-w-0 flex-1 space-y-1">
                                        <div className="flex flex-wrap items-center gap-x-2 gap-y-1">
                                            <h4 className="text-sm font-extrabold text-theme-secondary truncate max-w-full">
                                                {quickContact.name || t('contacts.unnamedContact', 'Unbenannter Kontakt')}
                                            </h4>
                                            {quickContact.syncUrls.length > 0 && (
                                                <span className="text-[10px] font-bold px-2 py-0.5 rounded-full bg-emerald-100 text-emerald-800 shrink-0">
                                                    {t('contacts.syncAvailable', 'Sync aktiv')}
                                                </span>
                                            )}
                                        </div>
                                    </div>
                                </div>

                                {quickContact.syncUrls.length === 0 && (
                                    <AlertBanner
                                        variant="warning"
                                        role="status"
                                        data-testid="quick-contact-no-sync-banner"
                                        className="p-3 sm:p-3.5"
                                        title={t(
                                            'contacts.shareNoSyncTitle',
                                            'Noch kein Online-Postfach eingerichtet'
                                        )}
                                        actions={
                                            onNavigate ? (
                                                <Button
                                                    type="button"
                                                    variant="primary"
                                                    size="sm"
                                                    data-testid="quick-contact-setup-sync-btn"
                                                    onClick={() => {
                                                        onClose();
                                                        onNavigate({ view: 'settings', initialSection: 'sync' });
                                                    }}
                                                >
                                                    {t('contacts.setupSyncNowBtn', 'Online-Postfach einrichten')}
                                                </Button>
                                            ) : undefined
                                        }
                                    >
                                        <p className="text-xs leading-snug">
                                            {t(
                                                'contacts.shareNoSyncDesc',
                                                'Ohne Online-Postfach können dir Kontakte keine Zahlungen oder Nachrichten automatisch schicken und müssten dich später erneut scannen.'
                                            )}
                                        </p>
                                    </AlertBanner>
                                )}

                                <div className="space-y-4" data-testid="share-qr-panel">
                                    <div className="flex flex-col items-center justify-center p-6 bg-white border border-theme-subtle rounded-3xl shadow-xs">
                                        <QrCodeDisplay
                                            svg={quickContact.qrSvg}
                                            value={quickContact.uri}
                                            size={256}
                                            includeMargin={false}
                                            renderAs="inline"
                                            qrTestId="quick-contact-qr-svg"
                                            ariaLabel={t('contacts.shareProfileModalTitle', 'Mein Profil teilen')}
                                            caption={t('contacts.quickContactScanHint', 'Mit der Human Money App scannen, um den Kontakt direkt ins Adressbuch aufzunehmen.')}
                                        />
                                    </div>

                                    {quickContact.syncUrls.length > 0 && (
                                        <div className="space-y-1 px-1">
                                            <label className="flex items-start gap-2.5 text-xs text-theme-secondary cursor-pointer select-none">
                                                <input
                                                    type="checkbox"
                                                    data-testid="quick-contact-allow-open-token"
                                                    checked={allowOpenToken}
                                                    onChange={(e) => void handleToggleAllowOpenToken(e.target.checked)}
                                                    className="mt-0.5 rounded accent-theme-primary h-4 w-4 shrink-0"
                                                />
                                                <span className="font-medium leading-snug">
                                                    {t('transfer.requestPayment.allowQrOpenToken')}
                                                </span>
                                            </label>
                                            <p className="text-[11px] text-theme-light pl-6 leading-snug">
                                                {t('transfer.requestPayment.allowQrOpenTokenHint')}
                                            </p>
                                        </div>
                                    )}

                                    <CopyButton
                                        value={quickContactCopyText}
                                        variant="primary"
                                        size="md"
                                        label={t('contacts.quickContactCopyBtn', 'Kontaktlink kopieren')}
                                        copiedLabel={t('common.copied', 'Kopiert!')}
                                        className="w-full py-2.5"
                                        data-testid="quick-contact-copy-button"
                                    />

                                    {onNavigate && (
                                        <div className="pt-0.5 text-center">
                                            <button
                                                type="button"
                                                onClick={() => {
                                                    onClose();
                                                    onNavigate({ view: 'marketplace', initialTab: 'mine' });
                                                }}
                                                data-testid="quick-contact-share-card-marketplace-link"
                                                className="text-xs text-theme-light hover:text-theme-primary hover:underline transition-colors cursor-pointer"
                                            >
                                                {t(
                                                    'contacts.shareCardOfflineMarketplaceLink',
                                                    'Offline als Visitenkarte (.hmcard) teilen → Marktplatz'
                                                )}
                                            </button>
                                        </div>
                                    )}
                                </div>
                            </div>
                        ) : null
                    ) : (
                        <div className="space-y-3" data-testid="quick-receive-panel">
                            <QrScannerView
                                active={isOpen && modalMode === 'receive'}
                                paused={isProcessingReceive}
                                compact
                                showFallbackButtons={false}
                                stopOnScan={false}
                                onCameraStateChange={({ unavailable }) => {
                                    if (unavailable) {
                                        setIsManualPasteOpen(true);
                                    }
                                }}
                                onScan={(decodedText) => {
                                    setPasteInput(decodedText);
                                    void processIncomingText(decodedText);
                                }}
                            />

                            <div className="grid grid-cols-1 sm:grid-cols-2 gap-2.5">
                                <Button
                                    type="button"
                                    variant="secondary"
                                    size="sm"
                                    onClick={() => void handleReadClipboard()}
                                    disabled={isProcessingReceive}
                                    data-testid="header-paste-from-clipboard-btn"
                                    className="gap-1.5 justify-center"
                                >
                                    <ClipboardPaste size={15} className="shrink-0" />
                                    <span>{t('common.clipboardShortBtn', 'Zwischenablage')}</span>
                                </Button>
                                <Button
                                    type="button"
                                    variant="outline"
                                    size="sm"
                                    onClick={() => void handleSelectIncomingFile()}
                                    disabled={isProcessingReceive}
                                    data-testid="quick-modal-select-file-btn"
                                    className="gap-1.5 justify-center"
                                >
                                    <UploadCloud size={15} className="shrink-0" />
                                    <span>{t('common.openFileOrQrImage', 'Datei / QR-Bild')}</span>
                                </Button>
                            </div>

                            {pasteError && !isManualPasteOpen && (
                                <AlertBanner variant="error">{pasteError}</AlertBanner>
                            )}

                            <Disclosure
                                open={isManualPasteOpen}
                                onOpenChange={setIsManualPasteOpen}
                                toggleTestId="quick-modal-manual-paste-toggle"
                                title={
                                    <span className="text-xs font-bold text-theme-secondary">
                                        {t('common.manualPasteToggle', 'Link oder Text manuell einfügen')}
                                    </span>
                                }
                                className="bg-slate-50 border border-theme-subtle rounded-2xl"
                                contentClassName="px-4 pb-3.5 space-y-2.5"
                            >
                                <Textarea
                                    rows={3}
                                    value={pasteInput}
                                    onChange={(e) => {
                                        setPasteInput(e.target.value);
                                        if (pasteError) setPasteError(null);
                                    }}
                                    placeholder={t(
                                        'common.pastePlaceholder',
                                        'z. B. humoco://pay?… oder ganze Chat-/E-Mail-Nachricht'
                                    )}
                                    data-testid="header-paste-textarea"
                                />
                                {pasteError && <AlertBanner variant="error">{pasteError}</AlertBanner>}
                                <Button
                                    type="button"
                                    size="sm"
                                    onClick={() => void processIncomingText(pasteInput)}
                                    disabled={isProcessingReceive || !pasteInput.trim()}
                                    data-testid="header-paste-submit-btn"
                                    className="w-full"
                                >
                                    {t('common.pasteOpenBtn', 'Öffnen')}
                                </Button>
                            </Disclosure>
                        </div>
                    )}
                </div>
            </ModalShell>
            <HelpModal
                isOpen={isHelpOpen}
                onClose={() => setIsHelpOpen(false)}
                topic="firstContact"
                onNavigateToHelpCenter={() => {
                    setIsHelpOpen(false);
                    onClose();
                }}
            />
        </>
    );
};
