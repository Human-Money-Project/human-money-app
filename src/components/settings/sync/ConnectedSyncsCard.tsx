// src/components/settings/sync/ConnectedSyncsCard.tsx
import React, { useState, useEffect, useRef } from 'react';
import { useTranslation } from 'react-i18next';
import { openUrl } from '@tauri-apps/plugin-opener';
import {
    Users,
    Globe,
    RefreshCw,
    CheckCircle2,
    AlertTriangle,
    Trash2,
    Copy,
    Check,
    ExternalLink,
    ArrowUp,
    ArrowDown,
    Pause,
    Play,
    RotateCcw,
    QrCode,
    Share2,
} from 'lucide-react';
import {
    FrontendDiscoveredSync,
    StoredPublicSync,
} from '../../../types';
import { normalizeSyncUrlInput, parseSyncUri } from '../../../utils/humocoUri';
import { formatDisplaySyncUrl, formatSyncHostLabel } from '../../../utils/syncUrl';
import { copyToClipboard } from '../../../utils/clipboard';
import { translateError } from '../../../utils/errorHelper';
import { Button } from '../../ui/Button';
import { Input } from '../../ui/Input';
import { Advanced } from '../../ui/Advanced';
import { ConfirmationModal } from '../../ui/ConfirmationModal';
import { QrScannerModal } from '../../ui/QrScannerModal';
import { SyncChannelPanel } from './SyncChannelPanel';
import { SyncShareModal } from './SyncShareModal';
import { StarterSyncConfirmModal, type SyncListConnectTarget } from './StarterSyncConfirmModal';
import {
    SyncFeedback,
    SyncProbeResult,
    formatAuthorizedChannels,
    getDiscoveredDropBadge,
    isSafeExternalSyncUrl,
    isSameSyncEndpoint,
    mergeUnifiedSyncEntries,
} from './syncHelpers';

export interface ConnectedSyncsCardProps {
    discoveredDrops: FrontendDiscoveredSync[];
    configuredPublicDrops: StoredPublicSync[];
    unifiedSyncs?: FrontendDiscoveredSync[];
    hasCustomPriority?: boolean;
    inputUrl: string;
    onInputUrlChange: (val: string) => void;
    isProbing: boolean;
    isProbingContacts: boolean;
    probeResult: SyncProbeResult | null;
    cooldownSeconds: number;
    isCoolingDown: boolean;
    onProbeAndAdd: () => void;
    onProbeContactSyncs: () => void;
    onToggleDiscoveredDrop?: (drop: FrontendDiscoveredSync) => void;
    onTogglePublicDrop?: (drop: StoredPublicSync) => void;
    onMoveSync?: (index: number, direction: -1 | 1) => void;
    onToggleSyncPause?: (drop: FrontendDiscoveredSync) => void;
    onResetSyncPriority?: () => void;
    onRemovePublicSync: (writeUrl: string, deleteRemote: boolean) => Promise<boolean>;
    onDeletePublicSyncAccount?: (writeUrl: string) => Promise<boolean>;
    onCheckPublicDropAuth: (drop: StoredPublicSync) => void;
    onFeedback: (feedback: SyncFeedback | null) => void;
    checkingPublicUrl: string | null;
    isDeletingPublicDrop: boolean;
    isDeletingPublicAccount?: boolean;
    deletePublicDropError?: string | null;
    onClearDeletePublicDropError?: () => void;
    onAdoptReplacementUrl?: (writeUrl: string) => void;
    onActivateDiscoveredSync?: (writeUrl: string, registerUrl?: string | null) => void;
    pendingListConnect?: SyncListConnectTarget | null;
    onClearPendingListConnect?: () => void;
    pendingSingleConnect?: import('../../../types').FrontendPublicSyncInfo | null;
    onClearPendingSingleConnect?: () => void;
    onStarterConnected?: () => Promise<void> | void;
}

/**
 * Renders channel settings, manual sync URL probing, and one unified ordered sync priority list.
 */
const STALE_UNREACHABLE_SECS = 7 * 86_400;

export const ConnectedSyncsCard: React.FC<ConnectedSyncsCardProps> = ({
    discoveredDrops,
    configuredPublicDrops,
    unifiedSyncs: unifiedSyncsProp,
    hasCustomPriority = false,
    inputUrl,
    onInputUrlChange,
    isProbing,
    isProbingContacts,
    probeResult,
    cooldownSeconds,
    isCoolingDown,
    onProbeAndAdd,
    onProbeContactSyncs,
    onToggleDiscoveredDrop,
    onTogglePublicDrop,
    onMoveSync,
    onToggleSyncPause,
    onResetSyncPriority,
    onRemovePublicSync,
    onDeletePublicSyncAccount,
    onCheckPublicDropAuth,
    onFeedback,
    checkingPublicUrl,
    isDeletingPublicDrop,
    isDeletingPublicAccount = false,
    deletePublicDropError = null,
    onClearDeletePublicDropError,
    onAdoptReplacementUrl,
    onActivateDiscoveredSync,
    pendingListConnect = null,
    onClearPendingListConnect,
    pendingSingleConnect = null,
    onClearPendingSingleConnect,
    onStarterConnected,
}) => {
    const { t } = useTranslation();
    const [pendingPublicDelete, setPendingPublicDelete] = useState<StoredPublicSync | null>(null);
    const [deletePublicRemoteData, setDeletePublicRemoteData] = useState(true);
    const [copiedPublicKeyUrl, setCopiedPublicKeyUrl] = useState<string | null>(null);
    const [isQrScannerOpen, setIsQrScannerOpen] = useState(false);
    const [isStarterModalOpen, setIsStarterModalOpen] = useState(false);
    const [shareModalTarget, setShareModalTarget] = useState<{
        url: string;
        isTrustCircle: boolean;
    } | null>(null);

    const activeStarterUrls = configuredPublicDrops
        .filter((d) => d.isStarterSync && d.enabled && d.status !== 'revoked')
        .map((d) => d.writeUrl);
    const hasActiveStarterSync = activeStarterUrls.length > 0;

    const handleOpenRegisterUrl = async (rawRegisterUrl?: string | null, accessPubkey?: string | null) => {
        if (!isSafeExternalSyncUrl(rawRegisterUrl)) return;
        const sep = rawRegisterUrl.includes('?') ? '&' : '?';
        const cleanKey = (accessPubkey || '').trim();
        const fullUrl = cleanKey
            ? `${rawRegisterUrl}${sep}key=${encodeURIComponent(cleanKey)}`
            : rawRegisterUrl;
        try {
            await openUrl(fullUrl);
        } catch (err) {
            onFeedback({ type: 'error', message: translateError(err, t) });
        }
    };

    const handleOpenRegister = async (drop: StoredPublicSync) => {
        await handleOpenRegisterUrl(drop.registerUrl, drop.accessPubkey);
    };

    const handleQrScanSync = (decodedText: string) => {
        const parsedSync = parseSyncUri(decodedText);
        if (parsedSync) {
            onInputUrlChange(parsedSync.url);
            return;
        }
        const normalized = normalizeSyncUrlInput(decodedText);
        onInputUrlChange(normalized || decodedText.trim());
    };

    const handleCopyKey = async (drop: StoredPublicSync) => {
        try {
            await copyToClipboard(drop.accessPubkey);
            setCopiedPublicKeyUrl(drop.writeUrl);
            onFeedback({ type: 'success', message: t('settings.syncPublicKeyCopied') });
            setTimeout(() => {
                setCopiedPublicKeyUrl((prev) => (prev === drop.writeUrl ? null : prev));
            }, 2000);
        } catch (err) {
            onFeedback({ type: 'error', message: translateError(err, t) });
        }
    };

    const clearDeleteErrorRef = useRef(onClearDeletePublicDropError);
    clearDeleteErrorRef.current = onClearDeletePublicDropError;

    useEffect(() => {
        return () => {
            clearDeleteErrorRef.current?.();
        };
    }, []);

    const handleConfirmDelete = async () => {
        if (!pendingPublicDelete || isDeletingPublicDrop || isDeletingPublicAccount) return;
        const ok = await onRemovePublicSync(pendingPublicDelete.writeUrl, deletePublicRemoteData);
        if (ok) setPendingPublicDelete(null);
    };

    const handleConfirmDeleteAccount = async () => {
        if (
            !pendingPublicDelete ||
            !onDeletePublicSyncAccount ||
            isDeletingPublicDrop ||
            isDeletingPublicAccount
        ) {
            return;
        }
        const ok = await onDeletePublicSyncAccount(pendingPublicDelete.writeUrl);
        if (ok) setPendingPublicDelete(null);
    };

    const unifiedList = unifiedSyncsProp ?? mergeUnifiedSyncEntries(discoveredDrops, configuredPublicDrops);
    const showResetPriority =
        hasCustomPriority || unifiedList.some((d) => Boolean(d.hasCustomPriority));

    const resolveMatchingPublicSync = (entry: FrontendDiscoveredSync): StoredPublicSync | null => {
        const matched = (configuredPublicDrops || []).find((p) =>
            isSameSyncEndpoint(p, entry.descriptor)
        );
        if (matched) return matched;
        if (entry.kind === 'public') {
            return {
                writeUrl: entry.descriptor.writeUrl,
                readUrl: entry.descriptor.readUrl,
                dropPub: entry.descriptor.dropPub,
                registerUrl: entry.registerUrl ?? null,
                accessPubkey: entry.accessPubkey || '',
                enabled: !entry.isPaused && entry.isAuthorized,
                authorizedChannels: entry.authorizedChannels || [],
                status: entry.status || entry.descriptor.status,
            };
        }
        return null;
    };

    const hasNoPostbox = unifiedList.length === 0;
    const hasMultiplePostboxes = unifiedList.length >= 2;
    const hasInputUrl = inputUrl.trim().length > 0;

    const urlInputSection = (
        <div className="flex flex-col gap-2">
            <div className="flex flex-col sm:flex-row gap-2">
                <div className="flex items-center gap-2 flex-1 min-w-0">
                    <Input
                        value={inputUrl}
                        onChange={(e) => onInputUrlChange(e.target.value)}
                        placeholder={t('settings.syncAddPlaceholder')}
                        className="text-xs flex-1 min-w-0 font-mono"
                        onKeyDown={(e) => {
                            if (e.key === 'Enter') {
                                e.preventDefault();
                                onProbeAndAdd();
                            }
                        }}
                    />
                    <Button
                        type="button"
                        variant="outline"
                        size="sm"
                        onClick={() => setIsQrScannerOpen(true)}
                        title={t('settings.syncScanQrBtn', 'QR-Code scannen')}
                        aria-label={t('settings.syncScanQrBtn', 'QR-Code scannen')}
                        data-testid="sync-scan-qr-btn"
                        className="shrink-0 px-2.5"
                    >
                        <QrCode size={15} />
                    </Button>
                </div>
                <Button
                    type="button"
                    variant={hasNoPostbox && !hasInputUrl ? 'outline' : 'primary'}
                    size="sm"
                    onClick={onProbeAndAdd}
                    disabled={isProbing || !hasInputUrl || isCoolingDown}
                    className="gap-1.5 shrink-0"
                >
                    <RefreshCw size={13} className={isProbing ? 'animate-spin' : ''} />
                    <span>
                        {isCoolingDown
                            ? t('settings.syncRateLimitWait', { seconds: cooldownSeconds })
                            : isProbing
                            ? t('common.testing')
                            : t('settings.syncAddBtn')}
                    </span>
                </Button>
            </div>

            {hasInputUrl && (
                <div className="flex items-center gap-1.5 text-[11px] text-theme-light pl-1">
                    <span className="font-semibold text-theme-secondary">{t('settings.syncDetectedUrl')}</span>
                    <span className="font-mono text-theme-primary bg-bg-app px-2 py-0.5 rounded-lg border border-theme-subtle break-all">
                        {normalizeSyncUrlInput(inputUrl)}
                    </span>
                </div>
            )}
        </div>
    );

    return (
        <div className="space-y-6 animate-in fade-in duration-200">
            {/* Add Postbox Card: State A (no postbox yet) vs State B (>= 1 postbox) */}
            <div className="p-4 bg-white rounded-2xl border border-theme-subtle shadow-xs space-y-4">
                {hasNoPostbox ? (
                    <>
                        <div className="space-y-2.5" data-testid="starter-postbox-onboarding-box">
                            <div>
                                <h4 className="text-xs font-bold text-theme-secondary uppercase tracking-wider">
                                    {t('settings.syncStarterRecommendedTitle', 'Empfohlen für den Einstieg')}
                                </h4>
                                <p className="text-xs text-theme-light mt-1 leading-relaxed">
                                    {t(
                                        'settings.syncStarterRecommendedDesc',
                                        'Noch keine eigene Adresse? Starte sofort mit einem kostenlosen öffentlichen Starthilfe-Postfach.',
                                    )}
                                </p>
                            </div>
                            <Button
                                type="button"
                                variant="primary"
                                size="md"
                                onClick={() => setIsStarterModalOpen(true)}
                                data-testid="connect-starter-sync-btn"
                                className="w-full sm:w-auto gap-2"
                            >
                                <Globe size={16} />
                                <span>{t('settings.syncConnectStarterBtn', 'Starthilfe-Postfach verbinden')}</span>
                            </Button>
                            <p className="text-[11px] text-theme-light leading-relaxed">
                                {t(
                                    'settings.syncStarterRecommendedNote',
                                    'Ungenutzte Sicherungen werden nach 90 Tagen entfernt – später einfach um ein Gemeinschafts-Postfach ergänzen.',
                                )}
                            </p>
                        </div>

                        <div className="flex items-center gap-3 text-[11px] text-theme-light">
                            <span className="h-px flex-1 bg-theme-subtle" />
                            <span>{t('settings.syncOrCustomAddress', 'oder eigene Adresse eingeben')}</span>
                            <span className="h-px flex-1 bg-theme-subtle" />
                        </div>

                        <div className="space-y-2">
                            <p className="text-[11px] text-theme-light leading-relaxed">
                                {t('settings.syncAddDesc')}
                            </p>
                            {urlInputSection}
                        </div>
                    </>
                ) : (
                    <div className="space-y-3">
                        <div>
                            <h4 className="text-xs font-bold text-theme-secondary uppercase tracking-wider">
                                {t('settings.syncAddTitle')}
                            </h4>
                            <p className="text-[11px] text-theme-light mt-0.5">{t('settings.syncAddDesc')}</p>
                        </div>

                        {urlInputSection}

                        <div className="flex items-center flex-wrap gap-2 pt-0.5">
                            <button
                                type="button"
                                onClick={() => setIsStarterModalOpen(true)}
                                data-testid="connect-starter-sync-btn"
                                className="text-[11px] text-theme-primary hover:underline flex items-center gap-1 font-medium"
                            >
                                <Globe size={12} />
                                <span>
                                    {hasActiveStarterSync
                                        ? t('settings.syncSwitchStarterBtn', 'Anderes Starthilfe-Postfach verbinden')
                                        : t('settings.syncConnectStarterBtn', 'Starthilfe-Postfach verbinden')}
                                </span>
                            </button>
                        </div>
                    </div>
                )}

                {probeResult && (
                    <div
                        role={probeResult.status === 'error' ? 'alert' : 'status'}
                        data-testid="sync-probe-result"
                        className={`p-2.5 rounded-xl border text-xs flex items-start gap-2 ${
                            probeResult.status === 'success'
                                ? 'bg-emerald-50 text-emerald-800 border-emerald-200'
                                : probeResult.status === 'unauthorized'
                                ? 'bg-amber-50 text-amber-800 border-amber-200'
                                : 'bg-rose-50 text-rose-800 border-rose-200'
                        }`}
                    >
                        {probeResult.status === 'success' ? (
                            <CheckCircle2 size={16} className="shrink-0 mt-0.5 text-emerald-600" />
                        ) : (
                            <AlertTriangle size={16} className="shrink-0 mt-0.5 text-amber-600" />
                        )}
                        <span className="leading-relaxed">{probeResult.message}</span>
                    </div>
                )}
            </div>

            {/* Unified Ordered Sync Priority List (shown only once at least 1 postbox exists) */}
            {!hasNoPostbox && (
            <div className="space-y-3" data-testid="unified-sync-priority-list">
                <div className="flex flex-wrap items-start justify-between gap-2">
                    <div className="flex-1 min-w-[min(100%,12rem)]">
                        <h4 className="text-xs font-bold text-theme-secondary uppercase tracking-wider flex items-center gap-1.5">
                            <Users size={14} className="text-theme-primary" />
                            <span>
                                {hasMultiplePostboxes
                                    ? t('settings.syncPriorityListTitle')
                                    : t('settings.syncConnectedListTitle', 'Verbundene Online-Postfächer')}
                            </span>
                        </h4>
                        {hasMultiplePostboxes && (
                            <p className="text-[11px] text-theme-light mt-0.5 leading-snug">
                                {t('settings.syncPriorityListDesc')}
                            </p>
                        )}
                    </div>
                    <Button
                        size="xs"
                        variant="outline"
                        disabled={isProbingContacts}
                        onClick={onProbeContactSyncs}
                        className="text-[11px] h-7 px-2 flex items-center gap-1 shrink-0"
                        data-testid="probe-contact-syncs-btn"
                    >
                        <RefreshCw size={12} className={isProbingContacts ? 'animate-spin' : ''} />
                        <span>{t('settings.syncProbeNow', 'Jetzt prüfen')}</span>
                    </Button>
                </div>

                {showResetPriority && onResetSyncPriority && (
                    <Advanced>
                        <div className="flex justify-end">
                            <button
                                type="button"
                                onClick={onResetSyncPriority}
                                className="inline-flex items-center gap-1 text-[11px] font-semibold text-theme-primary hover:underline"
                                data-testid="reset-sync-priority-btn"
                            >
                                <RotateCcw size={11} />
                                <span>{t('settings.syncPriorityReset')}</span>
                            </button>
                        </div>
                    </Advanced>
                )}

                    <div className="space-y-2">
                        {unifiedList.map((drop, idx) => {
                            const expertBadge = getDiscoveredDropBadge(
                                drop,
                                t,
                                isCoolingDown ? cooldownSeconds : 0,
                                true,
                            );
                            const simpleBadge = getDiscoveredDropBadge(
                                drop,
                                t,
                                isCoolingDown ? cooldownSeconds : 0,
                                false,
                            );
                            const { status } = expertBadge;
                            const displayUrl = drop.descriptor.writeUrl || drop.descriptor.readUrl;
                            const matchingPublic = resolveMatchingPublicSync(drop);
                            const isPublic = drop.kind === 'public' || matchingPublic !== null;
                            const isOwn = drop.kind === 'own';
                            const isChecking = matchingPublic ? checkingPublicUrl === matchingPublic.writeUrl : false;
                            const isCopied = matchingPublic ? copiedPublicKeyUrl === matchingPublic.writeUrl : false;
                            const registerUrl = matchingPublic?.registerUrl ?? drop.registerUrl;
                            const hasRegisterUrl = isSafeExternalSyncUrl(registerUrl);
                            const isManualPrivate =
                                isPublic &&
                                !hasRegisterUrl &&
                                !(matchingPublic?.accessPubkey?.trim());
                            const localizedSourceLabel = (() => {
                                const raw = drop.sourceLabel?.trim();
                                if (!raw) return displayUrl;
                                if (raw === 'Eigenes Online-Postfach') {
                                    return t('settings.syncBadgeKindOwn', 'Eigenes Postfach');
                                }
                                if (raw === 'Öffentliches Online-Postfach' || raw === 'Ausgewähltes Online-Postfach') {
                                    return displayUrl;
                                }
                                if (raw === 'Unbenannter Kontakt' || raw === 'Visitenkarte' || raw === 'Kontakt') {
                                    return t('contacts.unknownPerson', 'Unbekannte Person');
                                }
                                return raw;
                            })();
                            const isRawUrlLabel = drop.sourceLabel?.trim() === 'Ausgewähltes Online-Postfach';
                            const isContactDiscovered = !isOwn && !isPublic && !isRawUrlLabel;
                            const additionalCount = drop.additionalSourceCount ?? 0;
                            const kindLabel = isOwn
                                ? t('settings.syncBadgeKindOwn')
                                : isManualPrivate
                                ? t('settings.syncBadgeKindManual', 'Privat (manuell)')
                                : isPublic
                                ? t('settings.syncBadgeKindPublic')
                                : isContactDiscovered
                                ? (additionalCount > 0
                                    ? t('settings.syncViaContactMultiple', {
                                        name: localizedSourceLabel,
                                        count: additionalCount,
                                    })
                                    : t('settings.syncViaContact', { name: localizedSourceLabel }))
                                : t('settings.syncBadgeKindContact');
                            const canPauseToggle = status !== 'revoked' && status !== 'pending_auth';
                            const titleLabel = formatSyncHostLabel(displayUrl) || localizedSourceLabel;

                            return (
                                <div
                                    key={drop.descriptor.writeUrl || drop.descriptor.readUrl || idx}
                                    data-testid={`unified-sync-row-${idx}`}
                                    className={`p-3 bg-white rounded-xl border border-theme-subtle space-y-2 text-xs ${
                                        drop.isPaused ? 'opacity-75' : ''
                                    }`}
                                >
                                    <div className="flex flex-col sm:flex-row sm:items-start justify-between gap-2.5 sm:gap-2">
                                        <div className="min-w-0 flex-1">
                                            <div className="flex items-center flex-wrap gap-1.5 min-w-0">
                                                <span
                                                    data-testid={`unified-sync-title-${idx}`}
                                                    className="font-bold text-theme-primary truncate"
                                                >
                                                    {titleLabel}
                                                </span>
                                                <span className="px-1.5 py-0.5 rounded bg-slate-100 text-slate-600 text-[10px] font-semibold">
                                                    {kindLabel}
                                                </span>
                                                {typeof drop.trustLevel === 'number' && drop.trustLevel > 0 && (
                                                    <span className="px-1.5 py-0.5 rounded bg-indigo-50 text-indigo-700 text-[10px] font-semibold">
                                                        {t('settings.syncBadgeTrustLevel', { level: drop.trustLevel })}
                                                    </span>
                                                )}
                                                <Advanced
                                                    fallback={
                                                        <span
                                                            className={`px-2 py-0.5 rounded-full text-[10px] font-bold shrink-0 ${simpleBadge.badgeColor}`}
                                                            title={simpleBadge.statusTooltip}
                                                        >
                                                            {simpleBadge.statusText}
                                                        </span>
                                                    }
                                                >
                                                    <span
                                                        className={`px-2 py-0.5 rounded-full text-[10px] font-bold shrink-0 ${expertBadge.badgeColor}`}
                                                        title={expertBadge.statusTooltip}
                                                    >
                                                        {expertBadge.statusText}
                                                    </span>
                                                </Advanced>
                                                {drop.quotaExceeded && (
                                                    <span
                                                        data-testid={`unified-sync-quota-badge-${idx}`}
                                                        className="px-2 py-0.5 rounded-full text-[10px] font-bold shrink-0 bg-amber-100 text-amber-900 border border-amber-300"
                                                    >
                                                        {t('settings.syncQuotaExceededBadge', 'Speicher voll')}
                                                    </span>
                                                )}
                                            </div>
                                            <span className="font-mono text-[10px] text-theme-light truncate block mt-0.5">
                                                {formatDisplaySyncUrl(displayUrl)}
                                            </span>
                                            {matchingPublic && (matchingPublic.authorizedChannels || []).length > 0 && (
                                                <Advanced>
                                                    <span className="text-[10px] text-theme-light block mt-0.5">
                                                        {t('settings.syncPublicChannelsLabel', {
                                                            channels: formatAuthorizedChannels(
                                                                matchingPublic.authorizedChannels || [],
                                                                t,
                                                            ),
                                                        })}
                                                    </span>
                                                </Advanced>
                                            )}
                                            {matchingPublic && status === 'pending_auth' && (matchingPublic.authorizedChannels || []).length === 0 && (
                                                <span className="text-[10px] text-theme-light block mt-0.5">
                                                    {!matchingPublic.accessPubkey && !hasRegisterUrl
                                                        ? t(
                                                              'settings.syncPrivatePendingHint',
                                                              'Privater Dienst: Bitte den Betreiber, dich mit der nötigen Vertrauensstufe einzustufen, und tippe dann auf „Freischaltung prüfen“.',
                                                          )
                                                        : t('settings.syncPublicPendingKey')}
                                                </span>
                                            )}
                                        </div>

                                        <div className="flex items-center justify-end gap-1 shrink-0 pt-1.5 sm:pt-0 border-t sm:border-t-0 border-theme-subtle/40 w-full sm:w-auto">
                                            {status !== 'revoked' && status !== 'pending_auth' && displayUrl && (
                                                <button
                                                    type="button"
                                                    onClick={() =>
                                                        setShareModalTarget({
                                                            url: displayUrl,
                                                            isTrustCircle: isOwn || isContactDiscovered,
                                                        })
                                                    }
                                                    className="p-1 rounded text-theme-light hover:text-theme-primary hover:bg-bg-app"
                                                    title={t('settings.syncShareBtn', 'Teilen')}
                                                    aria-label={t('settings.syncShareBtn', 'Teilen')}
                                                    data-testid={`unified-sync-share-btn-${idx}`}
                                                >
                                                    <Share2 size={13} />
                                                </button>
                                            )}
                                            {onMoveSync && (
                                                <Advanced>
                                                    <button
                                                        type="button"
                                                        disabled={idx === 0}
                                                        onClick={() => onMoveSync(idx, -1)}
                                                        className="p-1 rounded text-theme-light hover:text-theme-primary hover:bg-bg-app disabled:opacity-30 disabled:pointer-events-none"
                                                        title={t('settings.syncMoveUp')}
                                                        aria-label={t('settings.syncMoveUp')}
                                                    >
                                                        <ArrowUp size={13} />
                                                    </button>
                                                    <button
                                                        type="button"
                                                        disabled={idx === unifiedList.length - 1}
                                                        onClick={() => onMoveSync(idx, 1)}
                                                        className="p-1 rounded text-theme-light hover:text-theme-primary hover:bg-bg-app disabled:opacity-30 disabled:pointer-events-none"
                                                        title={t('settings.syncMoveDown')}
                                                        aria-label={t('settings.syncMoveDown')}
                                                    >
                                                        <ArrowDown size={13} />
                                                    </button>
                                                </Advanced>
                                            )}
                                            {canPauseToggle && (onToggleSyncPause || onToggleDiscoveredDrop || onTogglePublicDrop) && (
                                                <Button
                                                    type="button"
                                                    variant="outline"
                                                    size="sm"
                                                    onClick={() => {
                                                        if (onToggleSyncPause) {
                                                            onToggleSyncPause(drop);
                                                        } else if (matchingPublic && onTogglePublicDrop) {
                                                            onTogglePublicDrop(matchingPublic);
                                                        } else if (onToggleDiscoveredDrop) {
                                                            onToggleDiscoveredDrop(drop);
                                                        }
                                                    }}
                                                    className="text-[11px] h-7 px-2 gap-1"
                                                >
                                                    {drop.isPaused ? <Play size={11} /> : <Pause size={11} />}
                                                    <span>
                                                        {drop.isPaused
                                                            ? t('settings.syncResumeBtn')
                                                            : t('settings.syncPauseBtn')}
                                                    </span>
                                                </Button>
                                            )}
                                            {matchingPublic && (
                                                <button
                                                    type="button"
                                                    onClick={() => {
                                                        onClearDeletePublicDropError?.();
                                                        const isOfflineOrClosed =
                                                            status === 'unreachable' ||
                                                            status === 'revoked';
                                                        setDeletePublicRemoteData(
                                                            Boolean(matchingPublic.accessPubkey) &&
                                                                !isOfflineOrClosed,
                                                        );
                                                        setPendingPublicDelete(matchingPublic);
                                                    }}
                                                    className="text-theme-placeholder hover:text-rose-600 p-1 rounded transition-colors"
                                                    title={t('common.delete')}
                                                    aria-label={t('common.delete')}
                                                >
                                                    <Trash2 size={14} />
                                                </button>
                                            )}
                                        </div>
                                    </div>

                                    {matchingPublic && status === 'pending_auth' && (
                                        <div className="flex flex-wrap items-center gap-2 pt-1.5 border-t border-theme-subtle/40">
                                            {hasRegisterUrl && (
                                                <Button
                                                    type="button"
                                                    variant="primary"
                                                    size="sm"
                                                    onClick={() => handleOpenRegister(matchingPublic)}
                                                    className="gap-1.5 text-[11px] h-7 px-2.5"
                                                >
                                                    <ExternalLink size={12} />
                                                    <span>{t('settings.syncPublicOpenRegister')}</span>
                                                </Button>
                                            )}
                                            {matchingPublic.accessPubkey && (
                                                <Button
                                                    type="button"
                                                    variant="outline"
                                                    size="sm"
                                                    onClick={() => handleCopyKey(matchingPublic)}
                                                    className="gap-1.5 text-[11px] h-7 px-2.5"
                                                >
                                                    {isCopied ? <Check size={12} className="text-emerald-600" /> : <Copy size={12} />}
                                                    <span>{t('settings.syncPublicCopyKey')}</span>
                                                </Button>
                                            )}
                                            <Button
                                                type="button"
                                                variant="outline"
                                                size="sm"
                                                onClick={() => onCheckPublicDropAuth(matchingPublic)}
                                                disabled={isChecking}
                                                className="gap-1.5 text-[11px] h-7 px-2.5"
                                            >
                                                <RefreshCw size={12} className={isChecking ? 'animate-spin' : ''} />
                                                <span>{t('settings.syncPublicCheckAuth')}</span>
                                            </Button>
                                        </div>
                                    )}

                                    {matchingPublic && matchingPublic.accessPubkey && status !== 'pending_auth' && (
                                        <Advanced>
                                            <div className="flex flex-wrap items-center justify-between gap-2 pt-1.5 border-t border-theme-subtle/40 text-[11px] text-theme-light">
                                                <div className="flex flex-wrap items-center gap-1.5 min-w-0">
                                                    <code
                                                        className="font-mono text-[10px] bg-bg-app px-1.5 py-0.5 rounded border border-theme-subtle/60 text-theme-secondary"
                                                        data-testid={`public-sync-access-key-preview-${idx}`}
                                                    >
                                                        {`${matchingPublic.accessPubkey.slice(0, 10)}…${matchingPublic.accessPubkey.slice(-6)}`}
                                                    </code>
                                                    <span>{t('settings.syncPublicCopyKeyHint')}</span>
                                                </div>
                                                <Button
                                                    type="button"
                                                    variant="outline"
                                                    size="sm"
                                                    onClick={() => handleCopyKey(matchingPublic)}
                                                    data-testid={`public-sync-copy-key-active-${idx}`}
                                                    className="gap-1.5 text-[11px] h-7 px-2.5 shrink-0"
                                                >
                                                    {isCopied ? <Check size={12} className="text-emerald-600" /> : <Copy size={12} />}
                                                    <span>{t('settings.syncPublicCopyKey')}</span>
                                                </Button>
                                            </div>
                                        </Advanced>
                                    )}

                                    {!matchingPublic && !drop.isAuthorized && hasRegisterUrl && (
                                        <div className="flex flex-wrap items-center gap-2 pt-1.5 border-t border-theme-subtle/40">
                                            <Button
                                                type="button"
                                                variant="primary"
                                                size="sm"
                                                disabled={checkingPublicUrl === drop.descriptor.writeUrl}
                                                onClick={() => {
                                                    if (onActivateDiscoveredSync) {
                                                        void onActivateDiscoveredSync(
                                                            drop.descriptor.writeUrl,
                                                            registerUrl,
                                                        );
                                                    } else {
                                                        void handleOpenRegisterUrl(registerUrl, drop.accessPubkey);
                                                    }
                                                }}
                                                data-testid={`unified-sync-register-btn-${idx}`}
                                                className="gap-1.5 text-[11px] h-7 px-2.5"
                                            >
                                                <ExternalLink size={12} />
                                                <span>{t('settings.syncPublicOpenRegister')}</span>
                                            </Button>
                                        </div>
                                    )}

                                    {matchingPublic &&
                                        (status === 'revoked' ||
                                            (status === 'unreachable' &&
                                                typeof drop.descriptor.lastErrorAt === 'number' &&
                                                drop.descriptor.lastErrorAt > 0 &&
                                                Math.floor(Date.now() / 1000) -
                                                    drop.descriptor.lastErrorAt >=
                                                    STALE_UNREACHABLE_SECS)) && (
                                            <div className="flex flex-wrap items-center justify-between gap-2 pt-1.5 border-t border-rose-200/70 text-[11px] text-rose-800">
                                                <span className="leading-snug">
                                                    {t(
                                                        'settings.syncPublicStaleUnreachableHint',
                                                        'Dieser Dienst ist dauerhaft nicht erreichbar oder geschlossen. Du kannst ihn nur lokal entfernen.',
                                                    )}
                                                </span>
                                                <Button
                                                    type="button"
                                                    variant="outline"
                                                    size="sm"
                                                    data-testid={`unified-sync-remove-stale-btn-${idx}`}
                                                    onClick={() => {
                                                        onClearDeletePublicDropError?.();
                                                        setDeletePublicRemoteData(false);
                                                        setPendingPublicDelete(matchingPublic);
                                                    }}
                                                    className="text-[11px] h-7 px-2.5 shrink-0 border-rose-300 text-rose-800 hover:bg-rose-50"
                                                >
                                                    {t(
                                                        'settings.syncPublicForceLocalRemoveBtn',
                                                        'Nur lokal entfernen',
                                                    )}
                                                </Button>
                                            </div>
                                        )}

                                    {(status === 'revoked' || status === 'deprecating') &&
                                        drop.descriptor.replacement?.writeUrl &&
                                        onAdoptReplacementUrl && (
                                            <div className="flex flex-wrap items-center justify-between gap-2 pt-1.5 border-t border-amber-200/70">
                                                <span className="font-mono text-[10px] text-amber-900 break-all">
                                                    → {formatDisplaySyncUrl(drop.descriptor.replacement.writeUrl)}
                                                </span>
                                                <Button
                                                    type="button"
                                                    variant="secondary"
                                                    size="sm"
                                                    disabled={isProbing}
                                                    onClick={() =>
                                                        onAdoptReplacementUrl(drop.descriptor.replacement!.writeUrl)
                                                    }
                                                    data-testid={`unified-sync-adopt-replacement-btn-${idx}`}
                                                    className="gap-1.5 text-[11px] h-7 px-2.5"
                                                >
                                                    <span>{t('settings.syncUseReplacement', 'Neues Online-Postfach übernehmen')}</span>
                                                </Button>
                                            </div>
                                        )}
                                </div>
                            );
                        })}
                    </div>
            </div>
            )}

            <Advanced>
                <SyncChannelPanel />
            </Advanced>

            <ConfirmationModal
                isOpen={pendingPublicDelete !== null}
                title={t('settings.syncPublicDeleteConfirmTitle')}
                description={
                    <div className="space-y-3 text-sm text-theme-secondary">
                        <p>{t('settings.syncPublicDeleteConfirmDesc')}</p>
                        {pendingPublicDelete && (
                            <p className="font-mono text-xs bg-bg-app px-2.5 py-1.5 rounded-lg border border-theme-subtle break-all">
                                {pendingPublicDelete.writeUrl}
                            </p>
                        )}
                        {pendingPublicDelete?.accessPubkey && (
                            <label className={`flex items-start gap-2 text-xs text-theme-primary pt-1 ${isDeletingPublicDrop || isDeletingPublicAccount ? 'opacity-60 cursor-not-allowed' : 'cursor-pointer'}`}>
                                <input
                                    type="checkbox"
                                    checked={deletePublicRemoteData}
                                    disabled={isDeletingPublicDrop || isDeletingPublicAccount}
                                    onChange={(e) => {
                                        onClearDeletePublicDropError?.();
                                        setDeletePublicRemoteData(e.target.checked);
                                    }}
                                    className="mt-0.5 rounded border-theme-subtle text-theme-primary focus:ring-theme-primary disabled:opacity-50"
                                />
                                <span>{t('settings.syncPublicDeleteRemoteLabel')}</span>
                            </label>
                        )}
                        {pendingPublicDelete?.accessPubkey && onDeletePublicSyncAccount && (
                            <div
                                data-testid="public-sync-account-danger-zone"
                                className="p-3 rounded-xl border border-rose-200 bg-rose-50/70 space-y-2 text-xs"
                            >
                                <p className="font-bold text-rose-800">
                                    {t('settings.syncPublicDangerZoneTitle')}
                                </p>
                                <p className="text-rose-700 leading-snug">
                                    {t('settings.syncPublicDangerZoneDesc')}
                                </p>
                                <Button
                                    type="button"
                                    variant="danger"
                                    size="sm"
                                    data-testid="delete-public-sync-account-btn"
                                    disabled={isDeletingPublicDrop || isDeletingPublicAccount}
                                    onClick={() => void handleConfirmDeleteAccount()}
                                >
                                    {isDeletingPublicAccount
                                        ? t('common.loading')
                                        : t('settings.syncPublicDeleteAccountBtn')}
                                </Button>
                            </div>
                        )}
                        {deletePublicDropError && (
                            <div
                                data-testid="public-sync-delete-error"
                                className="p-2.5 rounded-lg border border-rose-200 bg-rose-50 text-rose-800 text-xs space-y-2"
                            >
                                <div className="flex items-start gap-2">
                                    <AlertTriangle size={14} className="shrink-0 mt-0.5 text-rose-600" />
                                    <span>{deletePublicDropError}</span>
                                </div>
                                {pendingPublicDelete && (
                                    <Button
                                        type="button"
                                        variant="outline"
                                        size="sm"
                                        data-testid="public-sync-force-local-remove-btn"
                                        disabled={isDeletingPublicDrop || isDeletingPublicAccount}
                                        onClick={async () => {
                                            if (
                                                !pendingPublicDelete ||
                                                isDeletingPublicDrop ||
                                                isDeletingPublicAccount
                                            ) {
                                                return;
                                            }
                                            const ok = await onRemovePublicSync(
                                                pendingPublicDelete.writeUrl,
                                                false,
                                            );
                                            if (ok) {
                                                onClearDeletePublicDropError?.();
                                                setPendingPublicDelete(null);
                                            }
                                        }}
                                        className="text-[11px] h-7 px-2.5 border-rose-300 text-rose-800 hover:bg-rose-100/70"
                                    >
                                        {t(
                                            'settings.syncPublicForceLocalRemoveBtn',
                                            'Nur lokal entfernen',
                                        )}
                                    </Button>
                                )}
                            </div>
                        )}
                    </div>
                }
                confirmVariant="danger"
                confirmText={t('common.delete')}
                isProcessing={isDeletingPublicDrop || isDeletingPublicAccount}
                onConfirm={handleConfirmDelete}
                onCancel={() => {
                    if (!isDeletingPublicDrop && !isDeletingPublicAccount) {
                        onClearDeletePublicDropError?.();
                        setPendingPublicDelete(null);
                    }
                }}
            />

            <QrScannerModal
                isOpen={isQrScannerOpen}
                onClose={() => setIsQrScannerOpen(false)}
                onScan={handleQrScanSync}
            />

            <SyncShareModal
                isOpen={shareModalTarget !== null}
                onClose={() => setShareModalTarget(null)}
                syncUrl={shareModalTarget?.url || ''}
                isTrustCircle={shareModalTarget?.isTrustCircle ?? false}
            />

            <StarterSyncConfirmModal
                isOpen={isStarterModalOpen || pendingListConnect !== null || pendingSingleConnect !== null}
                onClose={() => {
                    setIsStarterModalOpen(false);
                    onClearPendingListConnect?.();
                    onClearPendingSingleConnect?.();
                }}
                excludeUrls={
                    !pendingListConnect && !pendingSingleConnect && hasActiveStarterSync
                        ? activeStarterUrls
                        : undefined
                }
                listMode={pendingListConnect}
                singleTarget={pendingSingleConnect}
                onConnected={async () => {
                    setIsStarterModalOpen(false);
                    onClearPendingListConnect?.();
                    onClearPendingSingleConnect?.();
                    await onStarterConnected?.();
                }}
            />
        </div>
    );
};
