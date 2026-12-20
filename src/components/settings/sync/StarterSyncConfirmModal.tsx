import React, { useEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { openUrl } from '@tauri-apps/plugin-opener';
import {
    AlertTriangle,
    CheckCircle2,
    Cpu,
    ExternalLink,
    ListFilter,
    Mail,
    RefreshCw,
    Shield,
} from 'lucide-react';
import { marketService } from '../../../services/marketService';
import { useOptionalSession } from '../../../context/SessionContext';
import {
    FrontendPublicSyncInfo,
    FrontendSyncConnectStatus,
} from '../../../types/market';
import { translateError } from '../../../utils/errorHelper';
import { formatSyncHostLabel } from '../../../utils/syncUrl';
import {
    isSyncConnectActive,
    notifySyncConnectStatus,
    notifySyncStatusUpdated,
    showTransientSyncToast,
} from '../../../utils/syncEvents';
import { Button } from '../../ui/Button';
import { ModalShell } from '../../ui/ModalShell';
import { isSafeExternalSyncUrl } from './syncHelpers';

export interface SyncListConnectTarget {
    listUrl: string;
    title?: string | null;
    serverCount: number;
    verifiedManifest: boolean;
}

export interface StarterSyncConfirmModalProps {
    isOpen: boolean;
    onClose: () => void;
    onConnected?: (info: FrontendPublicSyncInfo) => Promise<void> | void;
    excludeUrls?: string[];
    listMode?: SyncListConnectTarget | null;
    singleTarget?: FrontendPublicSyncInfo | null;
}

export const POW_ELEVATED_HINT_MIN_BITS = 26;

export const StarterSyncConfirmModal: React.FC<StarterSyncConfirmModalProps> = ({
    isOpen,
    onClose,
    onConnected,
    excludeUrls,
    listMode = null,
    singleTarget = null,
}) => {
    const { t } = useTranslation();
    const session = useOptionalSession();

    const [step, setStep] = useState<'confirm' | 'choose'>(singleTarget ? 'choose' : 'confirm');
    const [candidate, setCandidate] = useState<FrontendPublicSyncInfo | null>(singleTarget);
    const [fallbackUrls, setFallbackUrls] = useState<string[]>([]);
    const [isStarterTarget, setIsStarterTarget] = useState<boolean>(
        singleTarget ? Boolean(singleTarget.isStarterSync) : !listMode,
    );
    const [isProbing, setIsProbing] = useState(false);
    const [isSubmitting, setIsSubmitting] = useState(false);
    const [errorMsg, setErrorMsg] = useState<string | null>(null);
    const [activeBgStatus, setActiveBgStatus] = useState<FrontendSyncConnectStatus | null>(null);

    const mountedRef = useRef(true);
    const attemptIdRef = useRef(0);

    useEffect(() => {
        mountedRef.current = true;
        return () => {
            mountedRef.current = false;
        };
    }, []);

    useEffect(() => {
        attemptIdRef.current += 1;
        if (!isOpen) {
            setStep('confirm');
            setCandidate(null);
            setFallbackUrls([]);
            setIsProbing(false);
            setIsSubmitting(false);
            setErrorMsg(null);
            setActiveBgStatus(null);
            return;
        }
        if (singleTarget) {
            setStep('choose');
            setCandidate(singleTarget);
            setFallbackUrls([]);
            setIsStarterTarget(Boolean(singleTarget.isStarterSync));
        } else {
            setStep('confirm');
            setCandidate(null);
            setFallbackUrls([]);
            setIsStarterTarget(!listMode);
        }
        setErrorMsg(null);
        setIsProbing(false);
        setIsSubmitting(false);

        if (typeof marketService?.getSyncConnectStatus === 'function') {
            Promise.resolve(marketService.getSyncConnectStatus())
                .then((st) => {
                    if (mountedRef.current && st && isSyncConnectActive(st)) {
                        setActiveBgStatus(st);
                    }
                })
                .catch(() => {});
        }
    }, [isOpen, singleTarget, listMode]);

    const handleProbeCandidate = async () => {
        if (isProbing || isSubmitting) return;
        const myAttempt = ++attemptIdRef.current;
        setErrorMsg(null);
        setIsProbing(true);

        try {
            const res = await marketService.probeSyncConnectCandidate(
                listMode?.listUrl ?? null,
                listMode ? undefined : excludeUrls,
            );
            if (!mountedRef.current || attemptIdRef.current !== myAttempt) return;

            if ((res.primary.authorizedChannels || []).length > 0) {
                const saveAction = async (pwd?: string | null) =>
                    marketService.savePublicSync(
                        {
                            writeUrl: res.primary.writeUrl,
                            readUrl: res.primary.readUrl,
                            dropPub: res.primary.dropPub,
                            registerUrl: res.primary.registerUrl,
                            enabled: true,
                            isStarterSync: !listMode,
                            registrationMode: res.primary.registrationMode,
                        },
                        pwd || undefined,
                    );
                const saved = session?.protectAction
                    ? await session.protectAction(saveAction, { requireFullAccess: true })
                    : await saveAction();
                if (!mountedRef.current || attemptIdRef.current !== myAttempt) return;
                if (!saved) {
                    setIsProbing(false);
                    return;
                }
                notifySyncStatusUpdated();
                if (onConnected) {
                    await onConnected(saved);
                }
                if (!mountedRef.current || attemptIdRef.current !== myAttempt) return;
                onClose();
                return;
            }

            setCandidate(res.primary);
            setFallbackUrls(res.fallbackUrls || []);
            setIsStarterTarget(!listMode);
            setStep('choose');
        } catch (err) {
            if (!mountedRef.current || attemptIdRef.current !== myAttempt) return;
            setErrorMsg(translateError(err, t));
        } finally {
            if (mountedRef.current && attemptIdRef.current === myAttempt) {
                setIsProbing(false);
            }
        }
    };

    const handleChooseBrowserMethod = async (mode: 'email' | 'web') => {
        if (!candidate || isSubmitting) return;
        if (!isSafeExternalSyncUrl(candidate.registerUrl) || !candidate.registerUrl) return;
        const myAttempt = ++attemptIdRef.current;
        setErrorMsg(null);
        setIsSubmitting(true);

        try {
            const saveAction = async (pwd?: string | null) => {
                const firstSaved = await marketService.savePublicSync(
                    {
                        writeUrl: candidate.writeUrl,
                        readUrl: candidate.readUrl,
                        dropPub: candidate.dropPub,
                        registerUrl: candidate.registerUrl,
                        enabled: false,
                        isStarterSync: isStarterTarget,
                        registrationMode: mode === 'email' ? 'email' : candidate.registrationMode,
                    },
                    pwd || undefined,
                );
                if (firstSaved && (firstSaved.authorizedChannels || []).length > 0) {
                    return await marketService.savePublicSync(
                        {
                            writeUrl: firstSaved.writeUrl,
                            readUrl: firstSaved.readUrl,
                            dropPub: firstSaved.dropPub,
                            registerUrl: firstSaved.registerUrl,
                            enabled: true,
                            isStarterSync: isStarterTarget,
                            registrationMode:
                                mode === 'email' ? 'email' : candidate.registrationMode,
                        },
                        pwd || undefined,
                    );
                }
                return firstSaved;
            };
            const saved = session?.protectAction
                ? await session.protectAction(saveAction, { requireFullAccess: true })
                : await saveAction();
            if (!mountedRef.current || attemptIdRef.current !== myAttempt) return;
            if (!saved) {
                setIsSubmitting(false);
                return;
            }

            notifySyncStatusUpdated();

            if ((saved.authorizedChannels || []).length > 0) {
                if (onConnected) await onConnected(saved);
                if (mountedRef.current) onClose();
                return;
            }

            const accessPubkey = (saved.accessPubkey || '').trim();
            let fullUrl = candidate.registerUrl;
            if (accessPubkey) {
                try {
                    const parsedUrl = new URL(candidate.registerUrl);
                    parsedUrl.searchParams.set('key', accessPubkey);
                    fullUrl = parsedUrl.toString();
                } catch {
                    const sep = candidate.registerUrl.includes('?') ? '&' : '?';
                    fullUrl = `${candidate.registerUrl}${sep}key=${encodeURIComponent(accessPubkey)}`;
                }
            }
            await openUrl(fullUrl);

            const host = formatSyncHostLabel(candidate.writeUrl) || candidate.writeUrl;
            showTransientSyncToast({
                message: t('settings.starterSyncModal.emailOpenedToast', { host }),
                variant: 'info',
            });
            if (onConnected) await onConnected(saved);
            if (mountedRef.current) onClose();
        } catch (err) {
            if (!mountedRef.current || attemptIdRef.current !== myAttempt) return;
            setErrorMsg(translateError(err, t));
        } finally {
            if (mountedRef.current && attemptIdRef.current === myAttempt) {
                setIsSubmitting(false);
            }
        }
    };

    const handleChoosePowMethod = async () => {
        if (!candidate || isSubmitting) return;
        const myAttempt = ++attemptIdRef.current;
        setErrorMsg(null);
        setIsSubmitting(true);

        try {
            const urls = [candidate.writeUrl, ...fallbackUrls];
            const startAction = async (pwd?: string | null) =>
                marketService.startBackgroundPowConnect(urls, isStarterTarget, pwd || undefined);
            const started = session?.protectAction
                ? await session.protectAction(startAction, { requireFullAccess: true })
                : await startAction();
            if (!mountedRef.current || attemptIdRef.current !== myAttempt) return;
            if (!started) {
                setIsSubmitting(false);
                return;
            }
            notifySyncConnectStatus(started);
            onClose();
        } catch (err) {
            if (!mountedRef.current || attemptIdRef.current !== myAttempt) return;
            setErrorMsg(translateError(err, t));
        } finally {
            if (mountedRef.current && attemptIdRef.current === myAttempt) {
                setIsSubmitting(false);
            }
        }
    };

    const busy = isProbing || isSubmitting;
    const hostLabel = candidate ? formatSyncHostLabel(candidate.writeUrl) || candidate.writeUrl : '';
    const gates = candidate?.registrationGates ?? [];
    const hasSafeRegUrl = Boolean(candidate && isSafeExternalSyncUrl(candidate.registerUrl));
    const hasEmailGate = hasSafeRegUrl && gates.includes('email');
    const hasPowGate = gates.includes('pow');
    const hasWebFallbackGate =
        hasSafeRegUrl && (gates.includes('code') || gates.includes('open') || (!hasEmailGate && !hasPowGate));
    const isHighLoadPow = (candidate?.powDifficultyBits ?? 0) >= POW_ELEVATED_HINT_MIN_BITS;

    const title =
        step === 'choose'
            ? t('settings.starterSyncModal.chooseTitle')
            : listMode
              ? t('settings.syncListConfirmModal.title')
              : t('settings.starterSyncModal.title');

    return (
        <ModalShell
            isOpen={isOpen}
            onClose={busy ? undefined : onClose}
            closeOnEscape={!busy}
            closeOnBackdrop={!busy}
            maxWidth="lg"
            title={
                <span className="flex items-center gap-2">
                    {listMode && step === 'confirm' ? (
                        <ListFilter size={18} className="text-theme-primary shrink-0" />
                    ) : (
                        <Shield size={18} className="text-theme-primary shrink-0" />
                    )}
                    <span>{title}</span>
                </span>
            }
            footer={
                <div className="flex items-center justify-end gap-2">
                    <Button
                        type="button"
                        variant="outline"
                        size="sm"
                        disabled={busy}
                        onClick={onClose}
                        data-testid="starter-sync-cancel-btn"
                    >
                        {t('common.cancel')}
                    </Button>
                    {step === 'confirm' && (
                        <Button
                            type="button"
                            variant="primary"
                            size="sm"
                            disabled={busy}
                            onClick={() => void handleProbeCandidate()}
                            data-testid="starter-sync-confirm-btn"
                        >
                            {isProbing ? (
                                <span className="inline-flex items-center gap-1.5">
                                    <RefreshCw size={13} className="animate-spin" />
                                    <span>{t('settings.starterSyncModal.probingCandidate')}</span>
                                </span>
                            ) : (
                                t('settings.starterSyncModal.findPostbox')
                            )}
                        </Button>
                    )}
                </div>
            }
        >
            <div className="space-y-4 text-sm text-theme-secondary">
                {activeBgStatus && (
                    <div
                        data-testid="sync-connect-already-running-hint"
                        className="p-2.5 rounded-xl border border-amber-200 bg-amber-50 text-amber-900 text-xs flex items-center gap-2"
                    >
                        <RefreshCw size={13} className="animate-spin shrink-0" />
                        <span>
                            {t('statusChip.syncConnecting', {
                                host: activeBgStatus.serverHost || '',
                            })}
                        </span>
                    </div>
                )}

                {step === 'confirm' ? (
                    listMode ? (
                        <div className="space-y-3" data-testid="sync-list-confirm-content">
                            <p className="text-xs leading-relaxed">
                                {t('settings.syncListConfirmModal.intro')}
                            </p>
                            <div className="p-3 rounded-xl border border-theme-subtle bg-theme-surface/50 space-y-1.5 text-xs">
                                {listMode.title && (
                                    <div className="font-semibold text-theme-primary">
                                        {listMode.title}
                                    </div>
                                )}
                                <div className="font-mono text-[11px] break-all text-theme-muted">
                                    {listMode.listUrl}
                                </div>
                                <div className="flex flex-wrap items-center gap-2 pt-1">
                                    <span className="px-2 py-0.5 rounded-full bg-white border border-theme-subtle font-medium">
                                        {t('settings.syncListConfirmModal.serverCount', {
                                            count: listMode.serverCount,
                                        })}
                                    </span>
                                    <span
                                        className={`inline-flex items-center gap-1 px-2 py-0.5 rounded-full border font-medium ${
                                            listMode.verifiedManifest
                                                ? 'bg-emerald-50 border-emerald-200 text-emerald-800'
                                                : 'bg-amber-50 border-amber-200 text-amber-900'
                                        }`}
                                    >
                                        {listMode.verifiedManifest ? (
                                            <>
                                                <CheckCircle2 size={12} />
                                                <span>
                                                    {t('settings.syncListConfirmModal.verifiedBadge')}
                                                </span>
                                            </>
                                        ) : (
                                            <span>
                                                {t('settings.syncListConfirmModal.communityBadge')}
                                            </span>
                                        )}
                                    </span>
                                </div>
                            </div>
                        </div>
                    ) : (
                        <div className="space-y-3" data-testid="starter-sync-confirm-content">
                            <p className="text-xs leading-relaxed text-theme-secondary">
                                {t('settings.starterSyncModal.compactNote')}
                            </p>
                        </div>
                    )
                ) : (
                    <div className="space-y-3" data-testid="sync-connect-choose-step">
                        {hostLabel && (
                            <p className="text-xs text-theme-light">
                                <span className="font-semibold text-theme-primary">{hostLabel}</span>
                            </p>
                        )}

                        {hasEmailGate && (
                            <button
                                type="button"
                                disabled={busy}
                                data-testid="sync-connect-method-email"
                                onClick={() => void handleChooseBrowserMethod('email')}
                                className="w-full p-3.5 rounded-2xl border border-theme-subtle bg-white hover:border-theme-primary/60 hover:bg-theme-primary/[0.03] text-left transition-all flex items-start gap-3 cursor-pointer disabled:opacity-50"
                            >
                                <div className="p-2 rounded-xl bg-emerald-50 text-emerald-700 shrink-0">
                                    <Mail size={18} />
                                </div>
                                <div className="space-y-0.5 min-w-0">
                                    <div className="text-sm font-bold text-theme-primary">
                                        {t('settings.starterSyncModal.methodEmailTitle')}
                                    </div>
                                    <p className="text-xs text-theme-light leading-relaxed">
                                        {t('settings.starterSyncModal.methodEmailDesc')}
                                    </p>
                                </div>
                            </button>
                        )}

                        {hasPowGate && (
                            <button
                                type="button"
                                disabled={busy}
                                data-testid="sync-connect-method-pow"
                                onClick={() => void handleChoosePowMethod()}
                                className="w-full p-3.5 rounded-2xl border border-theme-subtle bg-white hover:border-theme-primary/60 hover:bg-theme-primary/[0.03] text-left transition-all flex items-start gap-3 cursor-pointer disabled:opacity-50"
                            >
                                <div className="p-2 rounded-xl bg-sky-50 text-sky-700 shrink-0">
                                    <Cpu size={18} />
                                </div>
                                <div className="space-y-0.5 min-w-0">
                                    <div className="text-sm font-bold text-theme-primary">
                                        {t('settings.starterSyncModal.methodPowTitle')}
                                    </div>
                                    <p className="text-xs text-theme-light leading-relaxed">
                                        {t('settings.starterSyncModal.methodPowDesc')}
                                    </p>
                                    {isHighLoadPow && (
                                        <p className="text-xs font-medium text-amber-800 pt-0.5">
                                            {t('settings.starterSyncModal.methodPowHighLoadHint')}
                                        </p>
                                    )}
                                </div>
                            </button>
                        )}

                        {hasWebFallbackGate && (
                            <button
                                type="button"
                                disabled={busy}
                                data-testid="sync-connect-method-web"
                                onClick={() => void handleChooseBrowserMethod('web')}
                                className="w-full p-3.5 rounded-2xl border border-theme-subtle bg-white hover:border-theme-primary/60 hover:bg-theme-primary/[0.03] text-left transition-all flex items-start gap-3 cursor-pointer disabled:opacity-50"
                            >
                                <div className="p-2 rounded-xl bg-amber-50 text-amber-700 shrink-0">
                                    <ExternalLink size={18} />
                                </div>
                                <div className="space-y-0.5 min-w-0">
                                    <div className="text-sm font-bold text-theme-primary">
                                        {t('settings.starterSyncModal.methodWebTitle')}
                                    </div>
                                    <p className="text-xs text-theme-light leading-relaxed">
                                        {t('settings.starterSyncModal.methodWebDesc')}
                                    </p>
                                </div>
                            </button>
                        )}

                        {!hasEmailGate && !hasPowGate && !hasWebFallbackGate && (
                            <div
                                className="p-3 rounded-xl border border-rose-200 bg-rose-50 text-rose-800 text-xs flex items-start gap-2"
                                data-testid="starter-sync-error-box"
                            >
                                <AlertTriangle size={15} className="shrink-0 mt-0.5" />
                                <span>{t('error.sync.powDifficultyTooHigh')}</span>
                            </div>
                        )}
                    </div>
                )}

                {errorMsg && (
                    <div
                        className="p-3 rounded-xl border border-rose-200 bg-rose-50 text-rose-800 text-xs flex items-start gap-2"
                        data-testid="starter-sync-error-box"
                    >
                        <AlertTriangle size={15} className="shrink-0 mt-0.5" />
                        <span>{errorMsg}</span>
                    </div>
                )}
            </div>
        </ModalShell>
    );
};
