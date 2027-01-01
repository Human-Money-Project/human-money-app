// src/components/transfer/TransferSuccessView.tsx
import { useState, useEffect, useMemo } from 'react';
import { useTranslation } from 'react-i18next';
import { revealItemInDir } from '@tauri-apps/plugin-opener';
import { logger } from '../../utils/log';
import { Button } from '../ui/Button';
import { ConfirmationModal } from '../ui/ConfirmationModal';
import { Advanced } from '../ui/Advanced';
import { Disclosure } from '../ui/Disclosure';
import { TechId, formatShortFingerprint } from '../ui/TechId';
import { AppConfigDto, IntentDispatchObservation } from '../../types';
import { canNativeShareFile, canRevealInDir, saveBytesToFile, shareOrSaveBytes } from '../../utils/fileIo';
import { useSession } from '../../context/SessionContext';
import { settingsService } from '../../services/settingsService';
import { postService } from '../../services/postService';
import { marketService } from '../../services/marketService';
import { transferService } from '../../services/transferService';
import { APP_EVENTS } from '../../utils/appEvents';
import { useContactResolver } from '../../hooks/useContactResolver';
import {
    Download,
    Share2,
    ShieldCheck,
    User,
    ArrowUpRight,
    FolderOpen,
    CheckCircle2,
    AlertTriangle,
    RefreshCw,
    UploadCloud,
    Wifi,
    ExternalLink,
} from 'lucide-react';
import { buildTransferFilename, findContactByDid } from '../../utils/userIdHelper';
import { hasTransferSyncCapability } from '../../utils/syncCapability';
import { stringifyError, translateError } from '../../utils/errorHelper';

interface TransferSuccessViewProps {
    bundleData: number[];
    recipientId: string;
    summary: string;
    l2Dispatch?: IntentDispatchObservation[];
    sourceCount?: number;
    skippedL2PastRetention?: boolean;
    bundleId?: string;
    initialDepositedTo?: number;
    initialRecipientDepositedTo?: number;
    initialDeliveryStatus?: string;
    depositError?: string;
    onOpenContact?: (did: string) => void;
    onDone: () => void;
}

type L2OverallState = 'confirmed' | 'partial' | 'pending' | 'conflicted';

interface L2ServerGroup {
    key: string;
    host: string | null;
    confirmed: number;
    pending: number;
    conflicted: number;
}

function formatServerHost(rawUrl?: string | null): string | null {
    const trimmed = rawUrl?.trim();
    if (!trimmed) return null;
    try {
        const parsed = new URL(trimmed);
        return parsed.host || null;
    } catch {
        const stripped = trimmed.replace(/^[a-z]+:\/\//i, '').split(/[/?#]/)[0]?.trim();
        return stripped ? stripped.slice(0, 64) : null;
    }
}

function summarizeL2Dispatch(observations: IntentDispatchObservation[]): {
    overall: L2OverallState;
    groups: L2ServerGroup[];
} {
    let hasConfirmed = false;
    let hasPending = false;
    let hasConflicted = false;
    const groupMap = new Map<string, L2ServerGroup>();

    for (const obs of observations) {
        const host = formatServerHost(obs.serverUrl);
        const key = host ?? '__unknown__';
        let group = groupMap.get(key);
        if (!group) {
            group = { key, host, confirmed: 0, pending: 0, conflicted: 0 };
            groupMap.set(key, group);
        }

        if (obs.status === 'conflicted') {
            hasConflicted = true;
            group.conflicted += 1;
        } else if (obs.status === 'confirmed') {
            hasConfirmed = true;
            group.confirmed += 1;
        } else {
            hasPending = true;
            group.pending += 1;
        }
    }

    const overall: L2OverallState = hasConflicted
        ? 'conflicted'
        : hasConfirmed && hasPending
          ? 'partial'
          : hasConfirmed
            ? 'confirmed'
            : 'pending';

    return { overall, groups: Array.from(groupMap.values()) };
}

export function TransferSuccessView({
    bundleData,
    recipientId,
    summary,
    l2Dispatch,
    sourceCount,
    skippedL2PastRetention = false,
    bundleId,
    initialDepositedTo = 0,
    initialRecipientDepositedTo,
    initialDeliveryStatus,
    depositError,
    onOpenContact,
    onDone,
}: TransferSuccessViewProps) {
    const { t } = useTranslation();
    const { protectAction } = useSession();
    const [feedback, setFeedback] = useState('');
    const [isSaving, setIsSaving] = useState(false);
    const [savedFilePath, setSavedFilePath] = useState<string | null>(null);
    const [hasExportedFile, setHasExportedFile] = useState(false);
    const [confirmUnsavedClose, setConfirmUnsavedClose] = useState(false);
    const [config, setConfig] = useState<AppConfigDto | null>(null);
    const [hasOwnSync, setHasOwnSync] = useState(false);

    // Dual-Delivery post state (§6.3): only recipientDepositedTo > 0 means recipient inbox actually received it
    const [retriedDepositedTo, setRetriedDepositedTo] = useState<number | undefined>(undefined);
    const [retriedRecipientDeliveredTo, setRetriedRecipientDeliveredTo] = useState<number | undefined>(undefined);
    const [retriedDeliveryStatus, setRetriedDeliveryStatus] = useState<string | undefined>(undefined);
    const depositedTo = retriedDepositedTo ?? initialDepositedTo;
    const recipientDeliveredTo =
        retriedRecipientDeliveredTo ??
        (initialRecipientDepositedTo !== undefined ? initialRecipientDepositedTo : depositedTo);
    const [isRedepositing, setIsRedepositing] = useState(false);
    const [redepositError, setRedepositError] = useState<string | null>(depositError || null);
    const [liveAcknowledgedAt, setLiveAcknowledgedAt] = useState<number | null>(null);
    const [liveDeposited, setLiveDeposited] = useState(false);

    useEffect(() => {
        setLiveAcknowledgedAt(null);
        setLiveDeposited(false);
        setRetriedDepositedTo(undefined);
        setRetriedRecipientDeliveredTo(undefined);
        setRetriedDeliveryStatus(undefined);
        setRedepositError(depositError || null);
    }, [bundleId, depositError]);

    const { resolveIdentity, contacts } = useContactResolver();
    const resolvedRecipientName = resolveIdentity(recipientId);
    const hasResolvedRecipientName =
        Boolean(recipientId) &&
        resolvedRecipientName !== t('contacts.unknownPerson', 'Unbekannte Person') &&
        resolvedRecipientName !== 'Unknown Sender';
    const safeRecipientDisplayName = hasResolvedRecipientName
        ? resolvedRecipientName
        : formatShortFingerprint(recipientId);

    const recipientContact = findContactByDid(contacts, recipientId);
    const canUseSync = hasTransferSyncCapability(config, recipientContact, hasOwnSync);
    const effectiveDeliveryStatus =
        retriedDeliveryStatus ??
        initialDeliveryStatus ??
        (recipientDeliveredTo > 0 ? 'deposited_direct_contact' : 'not_deposited_or_retrying');
    const isAcknowledged =
        liveAcknowledgedAt != null || effectiveDeliveryStatus === 'acknowledged';
    const effectiveRecipientDelivered =
        isAcknowledged || liveDeposited
            ? Math.max(1, recipientDeliveredTo)
            : recipientDeliveredTo;
    const isMayNeedReview =
        !isAcknowledged && effectiveDeliveryStatus === 'deposited_may_need_review';
    const isSyncedToRecipient =
        isAcknowledged || (effectiveRecipientDelivered > 0 && !isMayNeedReview);
    const isOwnCopyOnly =
        effectiveRecipientDelivered === 0 && depositedTo > 0 && !redepositError && !isMayNeedReview;
    const autoRetryErrorKeys = [
        'error.sync.ticketQuotaExceeded',
        'error.sync.openTokenQuotaExceeded',
        'error.sync.inboxFull',
        'error.sync.rateLimitedDeposit',
        'error.sync.unreachable',
    ];
    const redepositErrorParts = redepositError
        ? redepositError
              .split('; ')
              .map((part) => part.trim())
              .filter(Boolean)
        : [];
    const isAutoRetryPendingError =
        redepositErrorParts.length > 0 &&
        redepositErrorParts.every((part) =>
            autoRetryErrorKeys.some((key) => part === key || part === t(key)),
        );
    const isNotDepositedProminent =
        !isSyncedToRecipient && !isMayNeedReview && !isAutoRetryPendingError;
    const isSafeToLeave =
        isAcknowledged ||
        effectiveRecipientDelivered > 0 ||
        isAutoRetryPendingError ||
        hasExportedFile ||
        Boolean(savedFilePath);
    const showAddressBookLink = Boolean(recipientContact && onOpenContact && isSafeToLeave);
    const isNoRecipientAddressOnly =
        Boolean(redepositError) &&
        (redepositError === t('error.sync.noRecipientAddress') ||
            redepositError === 'error.sync.noRecipientAddress');
    const showPendingSyncCard = Boolean(
        !isAcknowledged &&
            bundleId &&
            (canUseSync ||
                (Boolean(redepositError) && !isNoRecipientAddressOnly) ||
                depositedTo > 0),
    );

    const l2Count = l2Dispatch?.length ?? 0;
    const l2Summary = useMemo(() => summarizeL2Dispatch(l2Dispatch ?? []), [l2Dispatch]);
    const unprotectedCount =
        typeof sourceCount === 'number' && sourceCount > l2Count
            ? sourceCount - l2Count
            : 0;
    const showL2Card =
        l2Count > 0 || (skippedL2PastRetention && unprotectedCount > 0);

    const heroDescription = isSyncedToRecipient
        ? t('transfer.success.descriptionDelivered')
        : isMayNeedReview
          ? t('transfer.depositedMayNeedReviewDesc', 'Im Briefkasten abgelegt – je nach Empfangsregeln oder Offline-Status muss die Person die Zahlung ggf. kurz bestätigen.')
          : isOwnCopyOnly
            ? t('transfer.success.descriptionOwnCopyOnly')
            : t('transfer.success.description');

    const postboxDeliveredText =
        effectiveRecipientDelivered === 1
            ? t('transfer.depositedInPostDescSingle')
            : t('transfer.depositedInPostDesc', { count: effectiveRecipientDelivered });

    const unprotectedNote =
        unprotectedCount > 0
            ? skippedL2PastRetention
                ? t('transfer.l2RetentionOrOfflineNote', { count: unprotectedCount })
                : unprotectedCount === 1
                  ? t('transfer.l2OfflineVoucherSingle')
                  : t('transfer.l2OfflineVouchersNote', { count: unprotectedCount })
            : null;

    useEffect(() => {
        let active = true;
        async function fetchConfig() {
            try {
                const [currentConfig, syncOverview] = await Promise.all([
                    settingsService.getConfig().catch(() => null),
                    typeof marketService?.getSyncOverviewStatus === 'function'
                        ? Promise.resolve(marketService.getSyncOverviewStatus()).catch(() => null)
                        : Promise.resolve(null),
                ]);
                if (!active) return;
                setConfig(currentConfig);
                setHasOwnSync(Boolean(syncOverview?.hasOwnSync));
            } catch (e) {
                void logger.error('Failed to load config in TransferSuccessView', e);
            }
        }
        fetchConfig();
        return () => { active = false; };
    }, []);

    useEffect(() => {
        if (!bundleId || isAcknowledged) return;
        let active = true;
        const checkLiveDeliveryStatus = async () => {
            try {
                const [records, inboxSummary] = await Promise.all([
                    typeof transferService?.getHistory === 'function'
                        ? Promise.resolve(transferService.getHistory()).catch(() => null)
                        : Promise.resolve(null),
                    typeof postService?.getPostInboxSummary === 'function'
                        ? Promise.resolve(postService.getPostInboxSummary()).catch(() => null)
                        : Promise.resolve(null),
                ]);
                if (!active) return;
                const matchedRecord = Array.isArray(records)
                    ? records.find((r) => r.direction === 'sent' && r.bundleId === bundleId)
                    : undefined;
                if (matchedRecord?.acknowledgedAt != null) {
                    setLiveAcknowledgedAt(matchedRecord.acknowledgedAt);
                    setLiveDeposited(true);
                    setRedepositError(null);
                    return;
                }
                if (inboxSummary?.unacknowledgedPayments?.includes(bundleId)) {
                    setLiveDeposited(true);
                    setRedepositError(null);
                }
            } catch (e) {
                void logger.error('Failed to refresh live delivery status in TransferSuccessView', e);
            }
        };
        void checkLiveDeliveryStatus();
        const handleInboxUpdated = () => {
            void checkLiveDeliveryStatus();
        };
        window.addEventListener(APP_EVENTS.POST_INBOX_UPDATED, handleInboxUpdated);
        return () => {
            active = false;
            window.removeEventListener(APP_EVENTS.POST_INBOX_UPDATED, handleInboxUpdated);
        };
    }, [bundleId, isAcknowledged]);

    // SST-V4 Invariant: Retry ONLY calls depositTransferToPost(bundleId), NEVER create_transfer_bundle!
    const handleRetryDeposit = async () => {
        if (!bundleId) return;
        setIsRedepositing(true);
        setRedepositError(null);
        try {
            const res = await protectAction(async (password) => {
                return await postService.depositTransferToPost(bundleId, password || undefined);
            });
            if (res) {
                setRetriedDepositedTo(res.depositedTo);
                const nextRecipientDelivered =
                    res.recipientDepositedTo !== undefined ? res.recipientDepositedTo : res.depositedTo;
                setRetriedRecipientDeliveredTo(nextRecipientDelivered);
                if (res.deliveryStatus) {
                    setRetriedDeliveryStatus(res.deliveryStatus);
                }
                if (res.deliveryStatus === 'acknowledged') {
                    setLiveDeposited(true);
                    setFeedback(t('history.statusSentAcknowledged'));
                } else if (nextRecipientDelivered > 0) {
                    setFeedback(t('transfer.depositedInPostSuccess'));
                } else if (res.depositedTo > 0) {
                    setFeedback(
                        t(
                            'history.redepositOwnCopyOnly',
                            'Nur als eigene Kopie gesichert – Empfänger hat kein aktives Online-Postfach.',
                        ),
                    );
                }
                if (res.errors && res.errors.length > 0) {
                    setRedepositError(res.errors.map((e) => translateError(e, t)).join('; '));
                }
            }
        } catch (e) {
            setRedepositError(translateError(e, t));
        } finally {
            setIsRedepositing(false);
        }
    };

    const [isSharing, setIsSharing] = useState(false);
    const nativeShareAvailable = canNativeShareFile();

    async function handleShareFile() {
        setIsSharing(true);
        setFeedback('');

        try {
            const suggestedFilename = buildTransferFilename(recipientId, new Date(), bundleId);
            const result = await shareOrSaveBytes(bundleData, {
                defaultFilename: suggestedFilename,
                filters: [{
                    name: t('transfer.success.fileFilter'),
                    extensions: ['transfer'],
                }],
                uiPreferences: config?.uiPreferences,
                protectAction,
                preferShare: true,
                shareTitle: t('transfer.success.shareTitle'),
            });

            if (result) {
                setHasExportedFile(true);
                if (result.path) {
                    setSavedFilePath(result.path);
                    logger.info('Successfully saved transfer bundle.');
                    if (config) {
                        settingsService.getConfig().then(setConfig).catch(() => {});
                    }
                    setFeedback(t('transfer.success.synced'));
                } else {
                    setFeedback(t('transfer.success.shared'));
                }
            }
        } catch (e) {
            setFeedback(translateError(e, t));
        } finally {
            setIsSharing(false);
        }
    }

    async function handleSaveFile() {
        setIsSaving(true);
        setFeedback('');

        try {
            const suggestedFilename = buildTransferFilename(recipientId, new Date(), bundleId);

            const saved = await saveBytesToFile(bundleData, {
                defaultFilename: suggestedFilename,
                filters: [{
                    name: t('transfer.success.fileFilter'),
                    extensions: ['transfer'],
                }],
                uiPreferences: config?.uiPreferences,
                protectAction,
            });

            if (saved) {
                setHasExportedFile(true);
                if (saved.path) {
                    setSavedFilePath(saved.path);
                    logger.info('Successfully saved transfer bundle.');
                    if (config) {
                        settingsService.getConfig().then(setConfig).catch(() => {});
                    }
                }
                setFeedback(t('transfer.success.synced'));
            }
        } catch (e) {
            setFeedback(translateError(e, t));
        } finally {
            setIsSaving(false);
        }
    }

    const handleFinishClick = () => {
        if (!isSafeToLeave) {
            setConfirmUnsavedClose(true);
            return;
        }
        onDone();
    };

    const handoverContent = (
        <div className="space-y-3 w-full flex flex-col items-center">
            <div className="w-full p-4 bg-blue-50/50 border border-blue-100 rounded-2xl flex items-start gap-3 text-left">
                <div className="p-1.5 bg-white rounded-lg shadow-sm text-blue-500 shrink-0">
                    <Share2 size={16} />
                </div>
                <div className="space-y-0.5">
                    <h4 className="text-xs font-black text-blue-900 uppercase tracking-wider">
                        {isSyncedToRecipient
                            ? t('transfer.success.optionalFileTitle')
                            : t('transfer.success.nextStep')}
                    </h4>
                    <p className="text-xs text-blue-800/80 font-medium leading-relaxed">
                        {isSyncedToRecipient
                            ? t('transfer.success.optionalFileDesc')
                            : t('transfer.success.nextStepDesc')}
                    </p>
                </div>
            </div>

            {nativeShareAvailable ? (
                <>
                    <Button
                        size="lg"
                        onClick={handleShareFile}
                        disabled={isSharing || isSaving}
                        data-testid="share-transfer-file-button"
                        className="w-full max-w-sm py-3.5 rounded-2xl shadow-premium-lg text-sm font-bold gap-2"
                    >
                        <Share2 size={18} />
                        {isSharing ? t('transfer.success.sharingFile') : t('transfer.success.shareFile')}
                    </Button>

                    <Button
                        variant="outline"
                        size="lg"
                        onClick={handleSaveFile}
                        disabled={isSaving || isSharing}
                        data-testid="save-transfer-file-button"
                        className="w-full max-w-sm py-2.5 rounded-2xl text-sm font-bold gap-2"
                    >
                        {isSaving ? <Download className="animate-bounce" size={18} /> : <Download size={18} />}
                        {isSaving ? t('transfer.success.savingFile') : t('transfer.success.saveFileFallback')}
                    </Button>
                </>
            ) : (
                <Button
                    size="lg"
                    onClick={handleSaveFile}
                    disabled={isSaving}
                    data-testid="save-transfer-file-button"
                    className="w-full max-w-sm py-3.5 rounded-2xl shadow-premium-lg text-sm font-bold gap-2"
                >
                    {isSaving ? <Download className="animate-bounce" size={18} /> : <Download size={18} />}
                    {isSaving ? t('transfer.success.savingFile') : t('transfer.success.saveFile')}
                </Button>
            )}

            {bundleId && (
                <Button
                    variant="outline"
                    size="lg"
                    onClick={() =>
                        window.dispatchEvent(
                            new CustomEvent('humoco:open-local-peer', {
                                detail: {
                                    mode: 'host',
                                    bundleId,
                                    recipientName: safeRecipientDisplayName,
                                    onHandoverComplete: () => {
                                        setHasExportedFile(true);
                                        setFeedback(
                                            t(
                                                'transfer.localPeer.handoverDoneFeedback',
                                                'Zahlung direkt im WLAN übergeben.',
                                            ),
                                        );
                                    },
                                    onHandoverDismiss: onDone,
                                },
                            }),
                        )
                    }
                    data-testid="transfer-local-peer-handover-btn"
                    className="w-full max-w-sm py-2.5 rounded-2xl text-sm font-bold gap-2"
                >
                    <Wifi size={18} />
                    {t('transfer.localPeer.handoverCtaBtn', 'Direkt im WLAN übergeben')}
                </Button>
            )}

            {canRevealInDir(savedFilePath) && (
                <Button
                    variant="secondary"
                    onClick={() => {
                        revealItemInDir(savedFilePath).catch((err) => {
                            logger.error(`Failed to reveal item in dir: ${stringifyError(err)}`);
                        });
                    }}
                    className="w-full max-w-sm py-2.5 rounded-2xl text-xs font-bold gap-2 animate-in fade-in duration-200"
                >
                    <FolderOpen size={16} />
                    {t('transfer.success.revealInFolder')}
                </Button>
            )}
        </div>
    );

    const renderL2Card = () => {
        if (!showL2Card) return null;

        if (l2Count === 0) {
            return (
                <div
                    data-testid="l2-protection-card"
                    data-l2-state="pending"
                    className="px-4 py-3 bg-slate-50 border border-slate-200 rounded-2xl flex items-start gap-2"
                >
                    <ShieldCheck size={14} className="text-theme-light shrink-0 mt-0.5" />
                    {unprotectedNote && (
                        <p data-testid="l2-unprotected-note" className="text-xs text-theme-secondary/85 font-medium">
                            {unprotectedNote}
                        </p>
                    )}
                </div>
            );
        }

        const styleByState: Record<
            L2OverallState,
            { container: string; title: string; icon: string; badge: string; label: string; desc: string }
        > = {
            confirmed: {
                container: 'bg-emerald-50/60 border-emerald-200',
                title: 'text-emerald-900',
                icon: 'text-emerald-600',
                badge: 'bg-emerald-100 text-emerald-800',
                label: t('transfer.l2DispatchedTitle'),
                desc: t('transfer.l2DispatchedDesc'),
            },
            partial: {
                container: 'bg-amber-50/70 border-amber-200',
                title: 'text-amber-900',
                icon: 'text-amber-600',
                badge: 'bg-amber-100 text-amber-800',
                label: t('transfer.l2PartialTitle'),
                desc: t('transfer.l2PreparedOfflineDesc'),
            },
            pending: {
                container: 'bg-slate-50 border-slate-200',
                title: 'text-theme-secondary',
                icon: 'text-theme-light',
                badge: 'bg-slate-200 text-slate-700',
                label: isNotDepositedProminent
                    ? t('transfer.l2PreparedOfflineTitle')
                    : t('transfer.l2PendingTitle'),
                desc: t('transfer.l2PreparedOfflineDesc'),
            },
            conflicted: {
                container: 'bg-red-50/80 border-red-200',
                title: 'text-red-900',
                icon: 'text-red-600',
                badge: 'bg-red-100 text-red-800',
                label: t('transfer.l2ConflictedTitle'),
                desc: '',
            },
        };

        const s = styleByState[l2Summary.overall];

        return (
            <div
                data-testid="l2-protection-card"
                data-l2-state={l2Summary.overall}
                className={`p-4 border rounded-2xl space-y-2.5 ${s.container}`}
            >
                <div className="flex items-center justify-between gap-2">
                    <span className={`text-[11px] font-black uppercase tracking-wider flex items-center gap-1.5 ${s.title}`}>
                        {l2Summary.overall === 'conflicted' || l2Summary.overall === 'partial' ? (
                            <AlertTriangle size={14} className={`${s.icon} shrink-0`} />
                        ) : (
                            <ShieldCheck size={14} className={`${s.icon} shrink-0`} />
                        )}
                        {s.label}
                    </span>
                    <span className={`text-[10px] font-bold px-2 py-0.5 rounded-full shrink-0 ${s.badge}`}>
                        {l2Count}{' '}
                        {l2Count === 1 ? t('transfer.l2ProtectionEntry') : t('transfer.l2ProtectionEntries')}
                    </span>
                </div>

                {l2Summary.overall !== 'conflicted' && (
                    <p className="text-xs text-theme-secondary/85 font-medium leading-relaxed">{s.desc}</p>
                )}

                <div className="space-y-1.5">
                    {l2Summary.groups.map((group) => {
                        const total = group.confirmed + group.pending + group.conflicted;
                        const statusParts: { text: string; className: string }[] = [];
                        if (group.conflicted > 0) {
                            statusParts.push({
                                text:
                                    total === 1
                                        ? t('transfer.l2StatusConflicted')
                                        : t('transfer.l2StatusConflictedCount', { count: group.conflicted }),
                                className: 'bg-red-100 text-red-800',
                            });
                        }
                        if (group.pending > 0) {
                            statusParts.push({
                                text:
                                    total === 1
                                        ? t('transfer.l2StatusPending')
                                        : t('transfer.l2StatusPendingCount', { count: group.pending }),
                                className: 'bg-amber-100 text-amber-800',
                            });
                        }
                        if (group.confirmed > 0) {
                            statusParts.push({
                                text:
                                    total === 1
                                        ? t('transfer.l2StatusConfirmed')
                                        : t('transfer.l2StatusConfirmedCount', { count: group.confirmed }),
                                className: 'bg-emerald-100 text-emerald-800',
                            });
                        }

                        return (
                            <div
                                key={group.key}
                                className="flex flex-wrap items-center justify-between gap-2 text-xs px-3 py-2 bg-white/85 rounded-xl border border-theme-subtle/40"
                            >
                                <span
                                    className={`font-mono text-[11px] truncate max-w-[260px] ${group.host ? 'text-theme-secondary' : 'text-theme-light italic'}`}
                                    title={group.host ?? undefined}
                                >
                                    {group.host ?? t('transfer.l2UnknownServer')}
                                </span>
                                <span className="flex items-center gap-1 shrink-0">
                                    {statusParts.map((part) => (
                                        <span
                                            key={part.text}
                                            className={`text-[10px] font-bold px-2 py-0.5 rounded-full ${part.className}`}
                                        >
                                            {part.text}
                                        </span>
                                    ))}
                                </span>
                            </div>
                        );
                    })}
                </div>

                {unprotectedNote && (
                    <p
                        data-testid="l2-unprotected-note"
                        className="text-xs text-theme-secondary/80 font-medium pt-0.5"
                    >
                        {unprotectedNote}
                    </p>
                )}

                <p className="text-[11px] text-theme-light/80 italic border-t border-theme-subtle/40 pt-2 leading-snug">
                    {t('transfer.l2TransportDisclaimer')}
                </p>
            </div>
        );
    };

    const heroBadgeClass =
        isNotDepositedProminent && !hasExportedFile
            ? 'bg-amber-500 text-white'
            : isMayNeedReview && !hasExportedFile
              ? 'bg-blue-500 text-white'
              : 'bg-emerald-500 text-white';

    return (
        <div className="flex flex-col items-center py-6 sm:py-8 px-4 animate-in fade-in zoom-in-95 duration-300">
            <div className="w-full max-w-xl space-y-5">
                {/* Compact Status Header */}
                <div className="flex items-start gap-3.5 px-1">
                    <div
                        data-testid="transfer-hero-icon"
                        className={`shrink-0 mt-0.5 w-11 h-11 rounded-2xl flex items-center justify-center shadow-sm ${heroBadgeClass}`}
                    >
                        {isNotDepositedProminent && !hasExportedFile ? (
                            <AlertTriangle size={22} />
                        ) : (
                            <ArrowUpRight size={22} />
                        )}
                    </div>
                    <div className="min-w-0 space-y-1">
                        {isSyncedToRecipient ? (
                            <h1
                                data-testid="delivered-to-heading"
                                className="text-2xl font-black text-theme-primary tracking-tight leading-tight"
                            >
                                {t('transfer.success.deliveredTo', { name: safeRecipientDisplayName })}
                            </h1>
                        ) : (
                            <h1 className="text-2xl font-black text-theme-primary tracking-tight leading-tight">
                                {t('transfer.success.title')}
                            </h1>
                        )}
                        <p data-testid="transfer-hero-subtitle" className="text-sm text-theme-light font-medium leading-snug">
                            {heroDescription}
                        </p>
                    </div>
                </div>

                {/* Prominent primary share CTA at top whenever deposit did not directly reach recipient inbox (§6.3) */}
                {isNotDepositedProminent && (
                    <div
                        data-testid="not-deposited-prominent-share"
                        className="w-full bg-white border border-amber-200 rounded-3xl p-5 shadow-premium"
                    >
                        {handoverContent}
                    </div>
                )}

                {/* Transfer Info Card */}
                <div className="bg-white border border-theme-subtle rounded-3xl p-6 shadow-premium space-y-5">
                    {/* Amount Hero */}
                    <div className="text-center space-y-1 pb-1">
                        <span className="text-[10px] font-black uppercase tracking-[0.2em] text-theme-light">
                            {t('transfer.success.totalAmount')}
                        </span>
                        <div className="text-3xl sm:text-4xl font-black text-theme-primary tracking-tighter">
                            {summary}
                        </div>
                    </div>

                    <div className="space-y-3.5">
                        {/* Compact Recipient Row */}
                        <div className="space-y-1.5">
                            <span className="text-[10px] font-black uppercase tracking-widest text-theme-light flex items-center gap-1.5 px-1">
                                <User size={11} /> {t('transfer.confirmRecipient')}
                            </span>
                            <div className="px-4 py-3 bg-theme-subtle/10 rounded-2xl border border-theme-subtle/20 flex flex-wrap items-center justify-between gap-2">
                                <p className="text-sm font-bold text-theme-secondary truncate min-w-0">
                                    {resolvedRecipientName}
                                </p>
                                <Advanced>
                                    <div className="flex items-center gap-2 shrink-0 max-w-full">
                                        {showAddressBookLink ? (
                                            <button
                                                type="button"
                                                data-testid="recipient-address-book-link"
                                                onClick={() => onOpenContact?.(recipientId)}
                                                className="inline-flex items-center gap-1 text-xs font-bold text-theme-primary hover:underline cursor-pointer"
                                            >
                                                {t('transfer.success.openAddressBook')}
                                                <ExternalLink size={12} />
                                            </button>
                                        ) : (
                                            <TechId value={recipientId} kind="did" compact />
                                        )}
                                    </div>
                                </Advanced>
                            </div>
                        </div>

                        {/* Dual-Delivery Post Sync Status (§6.3) */}
                        {isSyncedToRecipient ? (
                            <div
                                data-testid="post-deposit-success-card"
                                className="p-4 bg-emerald-50/80 border border-emerald-200 rounded-2xl space-y-1.5"
                            >
                                <div className="flex items-center gap-2 text-emerald-800 font-bold text-sm">
                                    <CheckCircle2 size={18} className="text-emerald-600 shrink-0" />
                                    <span>
                                        {isAcknowledged
                                            ? t('history.statusSentAcknowledged')
                                            : t('transfer.depositedInPostSuccess')}
                                    </span>
                                </div>
                                <p className="text-xs text-emerald-700 font-medium leading-relaxed">
                                    {postboxDeliveredText}
                                </p>
                                {redepositError && (
                                    <p className="text-xs text-amber-800 font-medium leading-relaxed">
                                        {t('transfer.depositedPartialWarning', { details: redepositError })}
                                    </p>
                                )}
                            </div>
                        ) : isMayNeedReview ? (
                            <div
                                data-testid="post-deposit-may-need-review-card"
                                className="p-4 bg-blue-50/80 border border-blue-200 rounded-2xl space-y-1.5"
                            >
                                <div className="flex items-center gap-2 text-blue-900 font-bold text-sm">
                                    <CheckCircle2 size={18} className="text-blue-600 shrink-0" />
                                    <span>{t('transfer.depositedMayNeedReviewTitle', 'Im Briefkasten abgelegt')}</span>
                                </div>
                                <p className="text-xs text-blue-800/90 font-medium leading-relaxed">
                                    {t('transfer.depositedMayNeedReviewDesc', 'Im Briefkasten abgelegt – je nach Empfangsregeln oder Offline-Status muss die Person die Zahlung ggf. kurz bestätigen.')}
                                </p>
                                {redepositError && (
                                    <p className="text-xs text-amber-800 font-medium leading-relaxed">
                                        {t('transfer.depositedPartialWarning', { details: redepositError })}
                                    </p>
                                )}
                            </div>
                        ) : showPendingSyncCard ? (
                            <div
                                data-testid="post-deposit-retry-card"
                                className="p-4 bg-amber-50/80 border border-amber-200 rounded-2xl space-y-2.5"
                            >
                                <div className="flex items-center gap-2 text-amber-900 font-bold text-sm">
                                    <AlertTriangle size={18} className="text-amber-600 shrink-0" />
                                    <span>
                                        {isOwnCopyOnly
                                            ? t('transfer.depositOwnCopyOnlyTitle')
                                            : t('transfer.depositPendingTitle')}
                                    </span>
                                </div>
                                <p className="text-xs text-amber-800/80 font-medium leading-relaxed">
                                    {redepositError ||
                                        (isOwnCopyOnly
                                            ? t('transfer.depositOwnCopyOnlyDesc')
                                            : t('transfer.depositPendingDesc'))}
                                </p>
                                <Button
                                    variant="outline"
                                    size="sm"
                                    disabled={isRedepositing}
                                    onClick={handleRetryDeposit}
                                    data-testid="retry-deposit-button"
                                    className="w-full text-xs font-bold gap-2 border-amber-300 text-amber-900 hover:bg-amber-100/50"
                                >
                                    {isRedepositing ? <RefreshCw size={14} className="animate-spin" /> : <UploadCloud size={14} />}
                                    {isRedepositing ? t('transfer.depositing') : t('transfer.retryDepositButton')}
                                </Button>
                            </div>
                        ) : null}

                        <Advanced>{renderL2Card()}</Advanced>
                    </div>
                </div>

                {/* Primary done action sits right below the card (above collapsed optional handover) */}
                <div className="flex flex-col items-center gap-3">
                    <Button
                        variant={isSafeToLeave ? 'primary' : 'secondary'}
                        onClick={handleFinishClick}
                        data-testid="transfer-finish-button"
                        className="w-full max-w-sm py-3 rounded-2xl text-sm font-bold tracking-wide"
                    >
                        {isSafeToLeave
                            ? t('transfer.success.finish')
                            : t('transfer.success.finishLater')}
                    </Button>

                    {feedback && (
                        <p className="text-xs font-bold text-emerald-600 flex items-center gap-2 animate-in slide-in-from-bottom-2">
                            <ShieldCheck size={14} />
                            {feedback}
                        </p>
                    )}

                    {/* Optional direct handover stays collapsed in BOTH simple and expert mode when deposited */}
                    {!isNotDepositedProminent && (
                        <div className="w-full">
                            <Disclosure
                                defaultOpen={false}
                                title={
                                    <span className="text-xs font-bold text-theme-secondary">
                                        {t('transfer.directHandoverTitle')}
                                    </span>
                                }
                                subtitle={
                                    <span className="text-[11px] text-theme-light">
                                        {isAutoRetryPendingError
                                            ? t('transfer.directHandoverAutoRetrySubtitle')
                                            : t('transfer.directHandoverOptionalSubtitle')}
                                    </span>
                                }
                                toggleTestId="direct-handover-toggle"
                                className="border border-theme-subtle rounded-2xl overflow-hidden bg-white/60"
                                buttonClassName="w-full flex items-center justify-between gap-3 px-4 py-3 hover:bg-slate-50 transition-colors text-left cursor-pointer"
                                contentClassName="p-4 border-t border-theme-subtle bg-white"
                            >
                                {handoverContent}
                            </Disclosure>
                        </div>
                    )}
                </div>
            </div>

            <ConfirmationModal
                isOpen={confirmUnsavedClose}
                onCancel={() => setConfirmUnsavedClose(false)}
                onConfirm={() => {
                    setConfirmUnsavedClose(false);
                    onDone();
                }}
                title={t('transfer.success.unsavedCloseTitle', 'Zahlungsdatei noch nicht gespeichert')}
                description={t(
                    'transfer.success.unsavedCloseDesc',
                    'Das Empfänger-Postfach wurde nicht automatisch erreicht und du hast die .transfer-Datei noch nicht gespeichert. Du findest den Vorgang zwar jederzeit wieder in der Transaktionshistorie, solltest die Datei aber an den Empfänger weitergeben. Trotzdem schließen?',
                )}
                confirmText={t('transfer.success.unsavedCloseConfirm', 'Verstanden & schließen')}
                confirmVariant="danger"
            />
        </div>
    );
}
