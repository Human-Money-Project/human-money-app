// src/components/BackupSettingsCard.tsx
import React, { useState, useEffect } from 'react';
import { useTranslation } from 'react-i18next';
import {
    AppConfigDto,
    BackupSummaryDto,
    ExportedBackupFileDto,
    FrontendAutoBackupStatusDto,
    FrontendSyncOverviewStatus,
    RecoveryProtectionStatusDto,
} from '../../types';
import { backupService } from '../../services/backupService';
import { settingsService } from '../../services/settingsService';
import { recoveryService } from '../../services/recoveryService';
import { marketService } from '../../services/marketService';
import { profileService } from '../../services/profileService';
import { useSession } from '../../context/SessionContext';
import { useOptionalNavigation } from '../../context/NavigationContext';
import { evaluateWalletSyncAlert } from '../../utils/walletSyncAlert';
import { Card } from '../ui/Card';
import { Button } from '../ui/Button';
import { Input } from '../ui/Input';
import { Disclosure } from '../ui/Disclosure';
import { translateError, translateErrorList, stringifyError } from '../../utils/errorHelper';
import { logger } from '../../utils/log';
import { BACKUP_UPDATED_EVENT, dispatchBackupUpdated } from '../../sync/syncBridge';
import { notifySyncStatusUpdated, SYNC_STATUS_UPDATED_EVENT } from '../../utils/syncEvents';
import { canRevealInDir, pickDirectoryPath, saveBytesToFile } from '../../utils/fileIo';
import { isAndroidPlatform } from '../../utils/platform';
import {
    Archive,
    KeyRound,
    FolderSync,
    FileArchive,
    CheckCircle2,
    AlertCircle,
    AlertTriangle,
    Clock,
    ShieldCheck,
    Folder,
    RefreshCw,
    Cloud,
    Info,
    X,
} from 'lucide-react';

interface BackupSettingsCardProps {
    config: AppConfigDto | null;
    onConfigUpdated?: (newConfig: AppConfigDto) => void;
}

export const BackupSettingsCard: React.FC<BackupSettingsCardProps> = ({
    config,
    onConfigUpdated,
}) => {
    const { t } = useTranslation();
    const { protectAction, notifyLogout } = useSession();
    const optionalNav = useOptionalNavigation();
    const isAndroid = isAndroidPlatform();
    const syncAlertEval = evaluateWalletSyncAlert(config?.lifecycle, t);

    const [protectionMode, setProtectionMode] = useState<'mnemonic_only' | 'custom_password'>(
        config?.securityPolicy.backupProtectionMode === 'custom_password'
            ? 'custom_password'
            : 'mnemonic_only',
    );
    const [backupPassword, setBackupPassword] = useState('');
    const [confirmBackupPassword, setConfirmBackupPassword] = useState('');
    const [syncFolder, setSyncFolder] = useState<string>(config?.securityPolicy.backupSyncFolder || '');
    const [autoBackupEnabled, setAutoBackupEnabled] = useState<boolean>(
        config?.securityPolicy.autoBackupEnabled ?? true,
    );
    const [syncBackupEnabled, setSyncBackupEnabled] = useState<boolean>(
        config?.securityPolicy.syncBackupEnabled ?? true,
    );
    const [backupStatus, setBackupStatus] = useState<FrontendAutoBackupStatusDto | null>(null);
    const [recoveryProtectionStatus, setRecoveryProtectionStatus] = useState<RecoveryProtectionStatusDto | null>(null);
    const [isExporting, setIsExporting] = useState(false);
    const [isSyncing, setIsSyncing] = useState(false);
    const [isSyncingBackup, setIsSyncingBackup] = useState(false);
    const [syncOverview, setSyncOverview] = useState<FrontendSyncOverviewStatus | null>(null);
    const [optionsOpen, setOptionsOpen] = useState(false);
    const [feedback, setFeedback] = useState<{ type: 'success' | 'error'; message: string } | null>(null);

    useEffect(() => {
        let active = true;
        const refreshBackupStatus = () => {
            backupService.getBackupStatus?.()?.then((st) => {
                if (active) setBackupStatus(st);
            })?.catch(() => {});
        };
        const refreshProtection = () => {
            recoveryService.getRecoveryProtectionStatus().then((prot) => {
                if (active) setRecoveryProtectionStatus(prot);
            })?.catch(() => {});
        };
        refreshBackupStatus();
        refreshProtection();

        const refreshOverview = () => {
            if (typeof marketService?.getSyncOverviewStatus === 'function') {
                Promise.resolve(marketService.getSyncOverviewStatus())
                    .then((ov) => {
                        if (active && ov) setSyncOverview(ov);
                    })
                    .catch(() => {});
            }
        };
        refreshOverview();

        const handleSyncStatusUpdated = () => {
            refreshOverview();
            refreshProtection();
        };

        const handleBackupUpdated = (event: Event) => {
            const detail = (event as CustomEvent<FrontendAutoBackupStatusDto | undefined>).detail;
            if (detail) {
                setBackupStatus(detail);
            } else {
                refreshBackupStatus();
            }
        };
        window.addEventListener(BACKUP_UPDATED_EVENT, handleBackupUpdated);
        window.addEventListener(SYNC_STATUS_UPDATED_EVENT, handleSyncStatusUpdated);
        return () => {
            active = false;
            window.removeEventListener(BACKUP_UPDATED_EVENT, handleBackupUpdated);
            window.removeEventListener(SYNC_STATUS_UPDATED_EVENT, handleSyncStatusUpdated);
        };
    }, []);

    useEffect(() => {
        if (config?.securityPolicy.autoBackupEnabled !== undefined) {
            setAutoBackupEnabled(config.securityPolicy.autoBackupEnabled);
        }
        if (config?.securityPolicy.syncBackupEnabled !== undefined) {
            setSyncBackupEnabled(config.securityPolicy.syncBackupEnabled);
        }
        if (config?.securityPolicy.backupSyncFolder !== undefined) {
            setSyncFolder(config.securityPolicy.backupSyncFolder ?? '');
        }
        if (config?.securityPolicy.backupProtectionMode !== undefined) {
            setProtectionMode(
                config.securityPolicy.backupProtectionMode === 'custom_password'
                    ? 'custom_password'
                    : 'mnemonic_only',
            );
        }
    }, [
        config?.securityPolicy.autoBackupEnabled,
        config?.securityPolicy.syncBackupEnabled,
        config?.securityPolicy.backupSyncFolder,
        config?.securityPolicy.backupProtectionMode,
    ]);

    const validateCustomPassword = (): boolean => {
        if (protectionMode !== 'custom_password') return true;
        if (backupPassword.length < 8) {
            setOptionsOpen(true);
            setFeedback({ type: 'error', message: t('settings.backupPasswordMinLength') });
            return false;
        }
        if (backupPassword !== confirmBackupPassword) {
            setOptionsOpen(true);
            setFeedback({ type: 'error', message: t('settings.backupPasswordMismatch') });
            return false;
        }
        return true;
    };

    const refreshAndDispatchBackupStatus = async () => {
        const updatedStatus = await backupService.getBackupStatus?.()?.catch(() => null);
        if (updatedStatus) {
            setBackupStatus(updatedStatus);
            dispatchBackupUpdated(updatedStatus);
        } else {
            dispatchBackupUpdated();
        }
    };

    const handleToggleAutoBackup = async (enabled: boolean) => {
        const prev = autoBackupEnabled;
        setAutoBackupEnabled(enabled);
        let executed = false;
        try {
            const updatedSec = await protectAction(
                async (walletPassword) => {
                    executed = true;
                    return await settingsService.patchSecurityPolicy(
                        { autoBackupEnabled: enabled },
                        walletPassword || undefined,
                    );
                },
                { requireFullAccess: true },
            );
            if (!executed) {
                setAutoBackupEnabled(prev);
                return;
            }
            if (config && onConfigUpdated) {
                onConfigUpdated({
                    ...config,
                    securityPolicy: updatedSec ?? {
                        ...config.securityPolicy,
                        autoBackupEnabled: enabled,
                    },
                });
            }
            await refreshAndDispatchBackupStatus();
        } catch (err) {
            setAutoBackupEnabled(prev);
            setFeedback({ type: 'error', message: translateError(err, t) });
        }
    };

    const handleToggleSyncBackup = async (enabled: boolean) => {
        const prev = syncBackupEnabled;
        setSyncBackupEnabled(enabled);
        let executed = false;
        try {
            const updatedSec = await protectAction(
                async (walletPassword) => {
                    executed = true;
                    return await settingsService.patchSecurityPolicy(
                        { syncBackupEnabled: enabled },
                        walletPassword || undefined,
                    );
                },
                { requireFullAccess: true },
            );
            if (!executed) {
                setSyncBackupEnabled(prev);
                return;
            }
            if (config && onConfigUpdated) {
                onConfigUpdated({
                    ...config,
                    securityPolicy: updatedSec ?? {
                        ...config.securityPolicy,
                        syncBackupEnabled: enabled,
                    },
                });
            }
            await refreshAndDispatchBackupStatus();
        } catch (err) {
            setSyncBackupEnabled(prev);
            setFeedback({ type: 'error', message: translateError(err, t) });
        }
    };

    const handleManualSyncBackup = async () => {
        setIsSyncingBackup(true);
        setFeedback(null);
        try {
            const res = await protectAction(
                async (walletPassword) => {
                    return await backupService.syncBackup(walletPassword || undefined);
                },
                { requireFullAccess: true },
            );
            if (!res) return;
            if (res.uploadedTo > 0) {
                setFeedback({
                    type: 'success',
                    message: t('settings.syncBackupSuccess', { count: res.uploadedTo, size: Math.round(res.paddedBytes / 1024) }),
                });
                const fresh =
                    typeof settingsService.getConfig === 'function'
                        ? await settingsService.getConfig().catch(() => null)
                        : null;
                if (fresh && onConfigUpdated) {
                    onConfigUpdated(fresh);
                } else if (config && onConfigUpdated) {
                    onConfigUpdated({
                        ...config,
                        lifecycle: {
                            ...config.lifecycle,
                            lastSyncBackupAt: res.timestamp ?? new Date().toISOString(),
                        },
                    });
                }
                await refreshAndDispatchBackupStatus();
            } else if (res.authorizedTargets === 0) {
                setFeedback({
                    type: 'error',
                    message: t('settings.noSyncAuthorizedBackup'),
                });
                await refreshAndDispatchBackupStatus();
            } else {
                const hasFork = res.errors.some((e) => e.includes('FORK_DETECTED:'));
                const hasStale = res.errors.some((e) => e.includes('STALE_LOCAL_BACKUP:'));
                if (hasFork || hasStale) {
                    notifySyncStatusUpdated();
                    if (typeof settingsService.getConfig === 'function') {
                        const fresh = await settingsService.getConfig().catch(() => null);
                        if (fresh && onConfigUpdated) {
                            onConfigUpdated(fresh);
                        }
                    }
                }
                setFeedback({
                    type: 'error',
                    message: hasFork
                        ? t(
                              'settings.syncBackupForkDetected',
                              'Abweichender Profilstand auf dem Online-Postfach erkannt. Sicherung wurde zum Schutz vor Überschreiben abgebrochen.',
                          )
                        : hasStale
                          ? t(
                                'settings.syncBackupStaleLocal',
                                'Auf dem Online-Postfach liegt eine neuere Sicherung vor. Upload wurde abgebrochen, um nichts zu überschreiben.',
                            )
                          : t('settings.syncBackupFailed', {
                                error: translateErrorList(res.errors, t, ', '),
                            }),
                });
                await refreshAndDispatchBackupStatus();
            }
        } catch (err) {
            setFeedback({ type: 'error', message: translateError(err, t) });
            await refreshAndDispatchBackupStatus();
        } finally {
            setIsSyncingBackup(false);
        }
    };

    const handleClearFolder = async () => {
        setFeedback(null);
        const prevFolder = syncFolder;
        setSyncFolder('');
        let executed = false;
        try {
            const updatedSec = await protectAction(
                async (walletPassword) => {
                    executed = true;
                    return await settingsService.patchSecurityPolicy(
                        { backupSyncFolder: null },
                        walletPassword || undefined,
                    );
                },
                { requireFullAccess: true },
            );
            if (!executed) {
                setSyncFolder(prevFolder);
                return;
            }
            if (config && onConfigUpdated) {
                onConfigUpdated({
                    ...config,
                    securityPolicy: updatedSec ?? {
                        ...config.securityPolicy,
                        backupSyncFolder: null,
                    },
                });
            }
            await refreshAndDispatchBackupStatus();
        } catch (err) {
            setSyncFolder(prevFolder);
            logger.error(`Clear backup folder failed: ${stringifyError(err)}`);
            setFeedback({ type: 'error', message: translateError(err, t) });
        }
    };

    const handleExportFile = async () => {
        setFeedback(null);
        if (!validateCustomPassword()) return;

        setIsExporting(true);
        try {
            const prepared = (await protectAction(
                async (walletPassword) => {
                    const exported = await backupService.exportBackupFile({
                        protectionMode,
                        backupPassword: protectionMode === 'custom_password' ? backupPassword : null,
                        password: walletPassword,
                    });
                    return { exported, walletPassword };
                },
                { requireFullAccess: true },
            )) as { exported: ExportedBackupFileDto; walletPassword: string | null } | undefined;

            if (!prepared) return;

            const defaultName = `humoco-backup-${new Date().toISOString().slice(0, 10)}.hmcbackup`;
            const saved = await saveBytesToFile(
                new TextEncoder().encode(prepared.exported.containerJson),
                {
                    defaultFilename: defaultName,
                    filters: [{ name: 'HuMoCo Backup', extensions: ['hmcbackup'] }],
                    uiPreferences: config?.uiPreferences,
                    protectAction,
                    mimeType: 'application/json',
                },
            );
            if (!saved) return;

            let markedExported = false;
            const explicitWalletPassword = prepared.walletPassword;
            const exportedSealHash = prepared.exported.exportedSealHash ?? null;
            try {
                if (explicitWalletPassword) {
                    await backupService.markBackupExported(
                        explicitWalletPassword,
                        exportedSealHash,
                    );
                    markedExported = true;
                } else {
                    const marked = await protectAction(
                        async (pw) => {
                            await backupService.markBackupExported(pw || null, exportedSealHash);
                            return true;
                        },
                        { requireFullAccess: true },
                    );
                    markedExported = Boolean(marked);
                }
            } catch (markErr) {
                logger.warn(
                    `Backup file saved, but updating backup status failed: ${stringifyError(markErr)}`,
                );
            }

            const { summary } = prepared.exported;
            const displayPath = canRevealInDir(saved.path) ? saved.path : defaultName;
            const fresh =
                typeof settingsService.getConfig === 'function'
                    ? await settingsService.getConfig().catch(() => null)
                    : null;
            if (fresh && onConfigUpdated) {
                onConfigUpdated(fresh);
            } else if (config && onConfigUpdated && markedExported) {
                onConfigUpdated({
                    ...config,
                    securityPolicy: {
                        ...config.securityPolicy,
                        backupProtectionMode: protectionMode,
                    },
                    lifecycle: {
                        ...config.lifecycle,
                        lastBackupAt: summary.timestamp,
                        backupDirty: false,
                    },
                });
            }

            await refreshAndDispatchBackupStatus();

            setFeedback({
                type: 'success',
                message: t('settings.exportSuccess', { path: displayPath, count: summary.totalBlobs }),
            });
        } catch (err) {
            logger.error(`Backup export failed: ${stringifyError(err)}`);
            setFeedback({ type: 'error', message: translateError(err, t) });
        } finally {
            setIsExporting(false);
        }
    };

    const handleChooseFolder = async () => {
        setFeedback(null);
        try {
            const selected = await pickDirectoryPath(syncFolder || undefined);

            if (selected) {
                const prevFolder = syncFolder;
                setSyncFolder(selected);
                let executed = false;
                try {
                    const updatedSec = await protectAction(
                        async (walletPassword) => {
                            executed = true;
                            return await settingsService.patchSecurityPolicy(
                                {
                                    backupSyncFolder: selected,
                                    autoBackupEnabled,
                                    backupProtectionMode: protectionMode,
                                },
                                walletPassword || undefined,
                            );
                        },
                        { requireFullAccess: true },
                    );
                    if (!executed) {
                        setSyncFolder(prevFolder);
                        return;
                    }
                    if (config && onConfigUpdated) {
                        onConfigUpdated({
                            ...config,
                            securityPolicy: updatedSec ?? {
                                ...config.securityPolicy,
                                backupSyncFolder: selected,
                                autoBackupEnabled,
                                backupProtectionMode: protectionMode,
                            },
                        });
                    }
                    await refreshAndDispatchBackupStatus();
                } catch (patchErr) {
                    setSyncFolder(prevFolder);
                    logger.error(`Save backup folder failed: ${stringifyError(patchErr)}`);
                    setFeedback({ type: 'error', message: translateError(patchErr, t) });
                }
            }
        } catch (err) {
            logger.error(`Choose backup folder failed: ${stringifyError(err)}`);
            setFeedback({ type: 'error', message: translateError(err, t) });
        }
    };

    const handleSyncFolder = async () => {
        setFeedback(null);
        if (!syncFolder) {
            setFeedback({ type: 'error', message: t('settings.noFolderSelected') });
            return;
        }
        if (!validateCustomPassword()) return;

        setIsSyncing(true);
        try {
            const summary = (await protectAction(
                async (walletPassword) => {
                    return await backupService.syncBackupFolder({
                        folderPath: syncFolder,
                        protectionMode,
                        backupPassword: protectionMode === 'custom_password' ? backupPassword : null,
                        password: walletPassword,
                        forceFull: false,
                    });
                },
                { requireFullAccess: true },
            )) as BackupSummaryDto | undefined;

            if (summary) {
                const fresh =
                    typeof settingsService.getConfig === 'function'
                        ? await settingsService.getConfig().catch(() => null)
                        : null;
                if (fresh && onConfigUpdated) {
                    onConfigUpdated(fresh);
                } else if (config && onConfigUpdated) {
                    onConfigUpdated({
                        ...config,
                        securityPolicy: {
                            ...config.securityPolicy,
                            backupSyncFolder: syncFolder,
                            backupProtectionMode: protectionMode,
                            autoBackupEnabled,
                        },
                        lifecycle: {
                            ...config.lifecycle,
                            lastBackupAt: summary.timestamp,
                            backupDirty: false,
                        },
                    });
                }

                await refreshAndDispatchBackupStatus();

                const reused = Math.max(0, summary.totalBlobs - summary.changedBlobs);
                setFeedback({
                    type: 'success',
                    message: t('settings.syncSuccess', {
                        changed: summary.changedBlobs,
                        total: summary.totalBlobs,
                        reused,
                    }),
                });
            }
        } catch (err) {
            logger.error(`Folder sync failed: ${stringifyError(err)}`);
            setFeedback({ type: 'error', message: translateError(err, t) });
        } finally {
            setIsSyncing(false);
        }
    };

    const autoSyncEnabled = config?.securityPolicy.autoSyncEnabled ?? true;
    const effectiveSyncBackup = syncBackupEnabled && autoSyncEnabled;
    const hasAuthorizedPostbox = Boolean(backupStatus?.hasAuthorizedSyncBackupTarget);
    const derivedMode =
        backupStatus?.backupMode ??
        (effectiveSyncBackup && hasAuthorizedPostbox
            ? 'onlinePostbox'
            : syncFolder
            ? 'localFolder'
            : config?.lifecycle.lastBackupAt
            ? 'manualOnly'
            : 'none');
    const rawModeBackupAt =
        derivedMode === 'onlinePostbox'
            ? backupStatus?.lastSyncBackupAt ?? config?.lifecycle.lastSyncBackupAt ?? null
            : derivedMode === 'localFolder' || derivedMode === 'manualOnly'
            ? backupStatus?.lastBackupAt ?? config?.lifecycle.lastBackupAt ?? null
            : null;
    const effectiveBackupAt =
        rawModeBackupAt && !isNaN(new Date(rawModeBackupAt).getTime())
            ? rawModeBackupAt
            : null;

    const lastBackupDisplay = effectiveBackupAt
        ? new Date(effectiveBackupAt).toLocaleString()
        : t('settings.backupNever');

    const isSyncBackupError =
        backupStatus?.status === 'error' && derivedMode === 'onlinePostbox';
    const isSyncBackupOutdated =
        backupStatus?.status === 'outdated' && derivedMode === 'onlinePostbox';
    const isCriticalStatus =
        syncAlertEval.isCriticalLock ||
        isSyncBackupError ||
        backupStatus?.status === 'disconnected' ||
        backupStatus?.status === 'folderDisconnected' ||
        derivedMode === 'none';
    const isWarningStatus =
        !isCriticalStatus &&
        (backupStatus?.status === 'pending' ||
            backupStatus?.status === 'outdated' ||
            backupStatus?.status === 'warning' ||
            Boolean(backupStatus?.hasUnsavedChanges) ||
            Boolean(backupStatus?.backupDirty));
    const isHealthyStatus = backupStatus
        ? !isCriticalStatus && !isWarningStatus && backupStatus.status === 'ok'
        : !isCriticalStatus && !isWarningStatus && Boolean(effectiveBackupAt);

    const canNavigateToSync = Boolean(
        optionalNav && (optionalNav.navigateToSettingsSection || optionalNav.navigate),
    );
    const navigateToSyncSection = () => {
        if (optionalNav?.navigateToSettingsSection) {
            optionalNav.navigateToSettingsSection('sync');
        } else if (optionalNav?.navigate) {
            optionalNav.navigate({ view: 'settings', initialSection: 'sync' });
        }
    };

    const handlePrimaryAction = async () => {
        if (hasAuthorizedPostbox && effectiveSyncBackup) {
            await handleManualSyncBackup();
        } else if (syncFolder) {
            await handleSyncFolder();
        }
    };

    const bannerTitle = (() => {
        if (syncAlertEval.isCriticalLock) {
            return t('settings.syncBackupLockedStatus', 'Sicherheitssperre aktiv');
        }
        if (isSyncBackupError) {
            return backupStatus?.lastSyncErrorCode === 'error.backup.payloadTooLarge'
                ? t(
                      'statusChip.backupSyncTooLarge',
                      'Online-Sicherung ist zu groß für das aktuelle Postfach-Limit.',
                  )
                : t(
                      'statusChip.backupSyncError',
                      'Online-Sicherung im Postfach ist fehlgeschlagen – bitte prüfen.',
                  );
        }
        if (
            backupStatus?.status === 'disconnected' ||
            backupStatus?.status === 'folderDisconnected'
        ) {
            return t('statusChip.backupFolderDisconnected', 'Sicherungsordner ist nicht erreichbar.');
        }
        if (derivedMode === 'none' || (!isHealthyStatus && !effectiveBackupAt)) {
            return t('settings.backupBannerUnprotected');
        }
        if (isWarningStatus) {
            if (derivedMode === 'onlinePostbox') {
                return isSyncBackupOutdated
                    ? t(
                          'statusChip.backupSyncOutdated',
                          'Online-Sicherung ist seit über 14 Tagen nicht aktualisiert worden.',
                      )
                    : t(
                          'statusChip.backupSyncPending',
                          'Änderungen werden im Online-Postfach gesichert oder warten auf Verbindung.',
                      );
            }
            if (derivedMode === 'manualOnly') {
                return t(
                    'statusChip.backupManualDue',
                    'Neue Änderungen noch nicht gesichert – bitte neu sichern oder Online-Postfach einrichten.',
                );
            }
            return t('statusChip.backupDue', 'Sicherung fällig oder neue Änderungen vorhanden.');
        }
        return effectiveBackupAt
            ? t('settings.backupBannerProtected', {
                  time: new Date(effectiveBackupAt).toLocaleString(),
              })
            : t('statusChip.backupOk', 'Profil ist gesichert.');
    })();

    const hasImmediateBackupTarget = (hasAuthorizedPostbox && effectiveSyncBackup) || Boolean(syncFolder);
    const primaryButtonIsPostbox = hasAuthorizedPostbox && effectiveSyncBackup;
    const primaryButtonIsFolder = !primaryButtonIsPostbox && Boolean(syncFolder);

    const primaryButtonLabel = primaryButtonIsPostbox
        ? t('settings.syncBackupNowButton')
        : t('settings.syncFolderNowButton');

    return (
        <Card
            header={
                <div className="flex flex-col sm:flex-row sm:items-center justify-between gap-2 w-full">
                    <div className="flex items-center gap-2.5">
                        <Archive size={18} className="text-theme-primary shrink-0" />
                        <span className="font-black text-xs uppercase tracking-widest">
                            {t('settings.backupCardTitle')}
                        </span>
                    </div>
                    <div className="flex items-center gap-1.5 text-[10px] font-bold text-theme-light bg-slate-50 px-3 py-1 rounded-full border border-theme-subtle/50 self-start sm:self-auto shrink-0">
                        <Clock size={12} className="text-theme-light shrink-0" />
                        <span>{t('settings.lastBackup')}: {lastBackupDisplay}</span>
                    </div>
                </div>
            }
        >
            <div className="space-y-5">
                {/* Honest Top Status Banner */}
                <div
                    data-testid="backup-status-banner"
                    className={`p-4 rounded-2xl border flex flex-col sm:flex-row sm:items-center justify-between gap-4 ${
                        isHealthyStatus
                            ? 'bg-emerald-500/10 border-emerald-500/20 text-emerald-950'
                            : isWarningStatus
                            ? 'bg-amber-500/10 border-amber-500/30 text-amber-950'
                            : 'bg-rose-500/10 border-rose-500/20 text-rose-950'
                    }`}
                >
                    <div className="flex items-start gap-3">
                        {isHealthyStatus ? (
                            <CheckCircle2 size={22} className="text-emerald-600 shrink-0 mt-0.5" />
                        ) : isWarningStatus ? (
                            <AlertTriangle size={22} className="text-amber-600 shrink-0 mt-0.5" />
                        ) : (
                            <AlertCircle size={22} className="text-rose-600 shrink-0 mt-0.5" />
                        )}
                        <div className="space-y-1">
                            <span className="text-sm font-bold block">{bannerTitle}</span>
                        </div>
                    </div>
                    {hasImmediateBackupTarget && (
                        <Button
                            type="button"
                            variant="primary"
                            data-testid="backup-now-button"
                            onClick={handlePrimaryAction}
                            disabled={isExporting || isSyncing || isSyncingBackup}
                            className="shrink-0 gap-2 text-xs"
                        >
                            {isExporting || isSyncing || isSyncingBackup ? (
                                <RefreshCw size={14} className="animate-spin" />
                            ) : primaryButtonIsPostbox ? (
                                <Cloud size={14} />
                            ) : (
                                <FolderSync size={14} />
                            )}
                            <span>{primaryButtonLabel}</span>
                        </Button>
                    )}
                </div>

                {/* Tier 1: Online-Postfach (always visible at top, strongly recommended) */}
                <div
                    data-testid="backup-tier1-postbox"
                    className="p-4 rounded-2xl bg-white border border-theme-subtle flex flex-col justify-between space-y-4 shadow-sm"
                >
                    <div className="space-y-3">
                        <div className="flex flex-col sm:flex-row sm:items-center justify-between gap-1.5 sm:gap-2">
                            <div className="flex items-center gap-2">
                                <Cloud size={16} className="text-theme-primary shrink-0" />
                                <h4 className="font-bold text-xs text-theme-secondary uppercase tracking-wider">
                                    {t('settings.syncBackupTitle')}
                                </h4>
                            </div>
                            {config?.lifecycle.lastSyncBackupAt && (
                                <span className="text-[10px] text-theme-light flex items-center gap-1 font-mono whitespace-nowrap shrink-0">
                                    <Clock size={12} className="shrink-0" />
                                    {new Date(config.lifecycle.lastSyncBackupAt).toLocaleString()}
                                </span>
                            )}
                        </div>
                        <p className="text-[11px] text-theme-light leading-relaxed">
                            {t('settings.syncBackupDesc')}
                        </p>

                        {/* Live Status Indicator */}
                        <div
                            data-testid="sync-backup-status-row"
                            className={`p-3 rounded-xl border text-xs flex items-center justify-between ${
                                syncAlertEval.isCriticalLock || isSyncBackupError
                                    ? 'bg-rose-50/80 border-rose-200'
                                    : isSyncBackupOutdated
                                    ? 'bg-amber-50/80 border-amber-200'
                                    : 'bg-bg-app border-theme-subtle/70'
                            }`}
                        >
                            <span
                                className={`font-medium flex items-center gap-1.5 ${
                                    syncAlertEval.isCriticalLock || isSyncBackupError
                                        ? 'text-rose-800'
                                        : isSyncBackupOutdated
                                        ? 'text-amber-800'
                                        : 'text-theme-light'
                                }`}
                            >
                                <span
                                    className={`w-2 h-2 rounded-full ${
                                        syncAlertEval.isCriticalLock || isSyncBackupError
                                            ? 'bg-rose-500'
                                            : isSyncBackupOutdated
                                            ? 'bg-amber-500'
                                            : effectiveSyncBackup && hasAuthorizedPostbox
                                            ? 'bg-emerald-500'
                                            : 'bg-slate-400'
                                    }`}
                                />
                                {t('settings.syncServiceStatusLabel')}
                            </span>
                            <span
                                className={`font-bold ${
                                    syncAlertEval.isCriticalLock || isSyncBackupError
                                        ? 'text-rose-700'
                                        : isSyncBackupOutdated
                                        ? 'text-amber-700'
                                        : 'text-theme-primary'
                                }`}
                            >
                                {syncAlertEval.isCriticalLock
                                    ? t('settings.syncBackupLockedStatus', 'Sicherheitssperre aktiv')
                                    : isSyncBackupError
                                    ? t('settings.syncBackupErrorStatus', 'Sicherung fehlgeschlagen')
                                    : isSyncBackupOutdated
                                    ? t('settings.syncBackupOutdatedStatus', 'Sicherung veraltet')
                                    : !effectiveSyncBackup
                                    ? t('settings.backupDisabled')
                                    : !hasAuthorizedPostbox
                                    ? t('settings.noSyncBackupTargetWarning')
                                    : t('settings.syncBackupActive')}
                            </span>
                        </div>

                        {!syncAlertEval.isCriticalLock && isSyncBackupError && (
                            <div
                                data-testid="sync-backup-error-banner"
                                className="p-3 bg-rose-50 border border-rose-200 rounded-xl text-xs text-rose-950 flex items-start gap-2"
                            >
                                <AlertCircle size={15} className="text-rose-600 shrink-0 mt-0.5" />
                                <p className="leading-relaxed">
                                    {backupStatus?.lastSyncErrorCode === 'error.backup.payloadTooLarge'
                                        ? t(
                                              'statusChip.backupSyncTooLarge',
                                              'Online-Sicherung ist zu groß für das aktuelle Postfach-Limit.',
                                          )
                                        : t(
                                              'statusChip.backupSyncError',
                                              'Online-Sicherung im Postfach ist fehlgeschlagen – bitte prüfen.',
                                          )}
                                </p>
                            </div>
                        )}

                        {syncAlertEval.isCriticalLock && (
                            <div
                                data-testid="sync-backup-fork-recovery-box"
                                className="p-3.5 bg-rose-50 border border-rose-200 rounded-xl text-xs text-rose-950 space-y-2.5"
                            >
                                <div className="flex items-start gap-2">
                                    <AlertCircle size={15} className="text-rose-600 shrink-0 mt-0.5" />
                                    <p className="leading-relaxed">{syncAlertEval.description}</p>
                                </div>
                                <Button
                                    type="button"
                                    variant="danger"
                                    size="sm"
                                    data-testid="sync-backup-logout-restore-btn"
                                    onClick={async () => {
                                        await profileService.logout().catch((err) => {
                                            void logger.error('Logout before restore failed', err);
                                        });
                                        notifyLogout?.();
                                        optionalNav?.navigate({ view: 'restore_backup' });
                                    }}
                                    className="w-full justify-center text-xs font-semibold"
                                >
                                    {t(
                                        'settings.syncBackupLogoutAndRestoreBtn',
                                        'Abmelden & aus Sicherung wiederherstellen',
                                    )}
                                </Button>
                            </div>
                        )}

                        {recoveryProtectionStatus?.syncBackupCount === 1 && (
                            <div
                                data-testid="backup-redundancy-warning"
                                className="p-3 bg-blue-50/70 border border-blue-200/80 rounded-xl text-xs text-blue-900 flex flex-col sm:flex-row sm:items-center justify-between gap-2.5"
                            >
                                <div className="flex items-start gap-2">
                                    <Info size={15} className="text-blue-600 shrink-0 mt-0.5" />
                                    <span className="leading-relaxed">
                                        {t('settings.syncRedundancyTip')}
                                    </span>
                                </div>
                                {canNavigateToSync && (
                                    <Button
                                        type="button"
                                        size="xs"
                                        variant="outline"
                                        data-testid="backup-add-second-postbox-btn"
                                        onClick={navigateToSyncSection}
                                        className="shrink-0"
                                    >
                                        {t(
                                            'settings.addSecondPostboxBtn',
                                            'Zweites Online-Postfach hinzufügen',
                                        )}
                                    </Button>
                                )}
                            </div>
                        )}

                        {effectiveSyncBackup && syncOverview?.isStarterOnly && (
                            <div
                                data-testid="backup-starter-only-notice"
                                className="p-3 bg-amber-50/80 border border-amber-200 rounded-xl text-xs text-amber-950 flex items-start gap-2"
                            >
                                <AlertCircle size={14} className="text-amber-600 shrink-0 mt-0.5" />
                                <span>
                                    {t('settings.starterOnlyNotice', {
                                        days: syncOverview.starterBackupTtlDays ?? 90,
                                        defaultValue:
                                            'Nur öffentliches Starthilfe-Postfach aktiv – Sicherungen werden nach {{days}} Tagen ohne Nutzung gelöscht. Bitte verbinde bald ein Online-Postfach über Freunde oder eine lokale Gruppe.',
                                    })}
                                </span>
                            </div>
                        )}

                        {effectiveSyncBackup && (syncOverview?.quotaExceededHosts?.length ?? 0) > 0 && (
                            <div
                                data-testid="backup-quota-exceeded-notice"
                                className="p-3 bg-amber-50 border border-amber-300 rounded-xl text-xs text-amber-950 flex items-start gap-2"
                            >
                                <AlertCircle size={14} className="text-amber-600 shrink-0 mt-0.5" />
                                <span>
                                    {t('settings.syncQuotaExceededNotice', {
                                        hosts: syncOverview!.quotaExceededHosts!.join(', '),
                                        defaultValue:
                                            'Speicherplatz beim Online-Postfach voll ({{hosts}}). Bitte nutze oder ergänze ein weiteres Online-Postfach.',
                                    })}
                                </span>
                            </div>
                        )}

                        {hasAuthorizedPostbox ? (
                            <div className="space-y-2 pt-1">
                                <label className="flex items-start gap-2.5 cursor-pointer select-none">
                                    <input
                                        type="checkbox"
                                        aria-label={t('settings.syncBackupToggleLabel')}
                                        checked={syncBackupEnabled}
                                        onChange={(e) => handleToggleSyncBackup(e.target.checked)}
                                        className="mt-0.5 rounded text-theme-primary focus:ring-theme-accent"
                                    />
                                    <div className="text-xs">
                                        <span className="font-bold text-theme-secondary block">
                                            {t('settings.syncBackupToggleLabel')}
                                        </span>
                                        <span className="text-[11px] text-theme-light block leading-relaxed">
                                            {t('settings.syncBackupToggleDesc')}
                                        </span>
                                    </div>
                                </label>
                                {syncBackupEnabled && !autoSyncEnabled && (
                                    <p
                                        data-testid="backup-paused-by-auto-sync-notice"
                                        className="text-[11px] text-amber-800 bg-amber-50 border border-amber-200 rounded-lg px-2.5 py-1.5 leading-relaxed"
                                    >
                                        {t(
                                            'settings.syncBackupPausedByAutoSync',
                                            'Pausiert, solange „Automatisch abgleichen“ unter „Abgleich & Sichtbarkeit“ ausgeschaltet ist.',
                                        )}
                                    </p>
                                )}
                            </div>
                        ) : (
                            <p className="text-[11px] text-theme-light leading-relaxed pt-1">
                                {t('settings.syncBackupAutoAfterConnect')}
                            </p>
                        )}
                    </div>

                    {!hasAuthorizedPostbox && canNavigateToSync && (
                        <Button
                            type="button"
                            variant="primary"
                            data-testid="backup-setup-postbox-btn"
                            onClick={navigateToSyncSection}
                            className="w-full flex items-center justify-center gap-2 text-xs py-2.5"
                        >
                            <Cloud size={14} />
                            <span>
                                {t(
                                    'settings.setupPostboxRecommendedBtn',
                                    'Online-Postfach einrichten',
                                )}
                            </span>
                        </Button>
                    )}

                    {/* Concise stale backup risk explanation below status & CTA */}
                    {(!hasAuthorizedPostbox || !effectiveSyncBackup) && (
                        <div
                            data-testid="backup-stale-risk-warning"
                            className="p-2.5 bg-amber-50/90 border border-amber-300/70 rounded-xl text-[11px] text-amber-950 flex items-start gap-2 leading-relaxed"
                        >
                            <AlertTriangle size={14} className="text-amber-600 shrink-0 mt-0.5" />
                            <p>{t('settings.backupStaleRiskDesc')}</p>
                        </div>
                    )}
                </div>

                {/* Tier 2: PC-only visible automatic backup folder (Dropbox, Nextcloud, Syncthing, USB) */}
                {!isAndroid && (
                    <div
                        data-testid="backup-tier2-local-folder"
                        className="p-4 rounded-2xl bg-white border border-theme-subtle flex flex-col justify-between space-y-4 shadow-sm"
                    >
                        <div className="space-y-3">
                            <div className="flex items-center gap-2">
                                <FolderSync size={16} className="text-theme-primary" />
                                <h4 className="font-bold text-xs text-theme-secondary uppercase tracking-wider">
                                    {t('settings.syncFolderTitle')}
                                </h4>
                            </div>
                            <p className="text-[11px] text-theme-light leading-relaxed">
                                {t('settings.syncFolderDesc')}
                            </p>

                            <div className="p-2.5 rounded-xl bg-blue-50/60 border border-blue-200/50 text-[11px] text-blue-900 leading-relaxed">
                                {t('settings.syncFolderCloudTip')}
                            </div>

                            {!hasAuthorizedPostbox && (
                                <p className="text-[11px] text-amber-800 bg-amber-50/70 border border-amber-200/70 rounded-xl p-2.5 leading-relaxed">
                                    {t(
                                        'settings.syncFolderNoStaleProtectionHint',
                                        'Hinweis: Ein synchronisierter Ordner (z. B. Dropbox oder Nextcloud) ersetzt keinen Online-Abgleich gegen veraltete Stände. Für besten Schutz zusätzlich ein Online-Postfach verbinden.',
                                    )}
                                </p>
                            )}

                            <div className="flex flex-col sm:flex-row sm:items-center gap-2 pt-1">
                                <div className="w-full sm:flex-1 min-w-0 px-3 py-2 bg-slate-50 rounded-xl border border-theme-subtle/50 text-[10px] font-mono text-theme-secondary truncate">
                                    {syncFolder || t('settings.noFolderSelected')}
                                </div>
                                <div className="flex items-center gap-2 shrink-0">
                                    <Button
                                        type="button"
                                        variant="outline"
                                        onClick={handleChooseFolder}
                                        className="flex-1 sm:flex-initial justify-center px-3 py-2 text-xs shrink-0"
                                    >
                                        <Folder size={14} className="mr-1 inline shrink-0" />
                                        {syncFolder ? t('settings.changeFolder') : t('settings.chooseFolderButton')}
                                    </Button>
                                    {syncFolder && (
                                        <Button
                                            type="button"
                                            variant="outline"
                                            onClick={handleClearFolder}
                                            className="p-2 text-xs shrink-0 text-slate-500 hover:text-rose-600"
                                            title={t('settings.clearFolderButton')}
                                            aria-label={t('settings.clearFolderButton')}
                                        >
                                            <X size={14} />
                                        </Button>
                                    )}
                                </div>
                            </div>

                            <div className="pt-2 border-t border-theme-subtle/60 space-y-1.5">
                                {syncFolder ? (
                                    <label className="flex items-start gap-2.5 cursor-pointer select-none">
                                        <input
                                            type="checkbox"
                                            aria-label={t('settings.autoBackupToggleLabel')}
                                            checked={autoBackupEnabled}
                                            onChange={(e) => handleToggleAutoBackup(e.target.checked)}
                                            className="mt-0.5 rounded text-theme-primary focus:ring-theme-accent"
                                        />
                                        <div className="text-xs">
                                            <span className="font-bold text-theme-secondary block">
                                                {t('settings.autoBackupToggleLabel')}
                                            </span>
                                            <span className="text-[11px] text-theme-light block leading-relaxed">
                                                {protectionMode === 'custom_password'
                                                    ? t('settings.autoBackupPasswordNotice')
                                                    : t('settings.autoBackupToggleDesc')}
                                            </span>
                                        </div>
                                    </label>
                                ) : (
                                    <p className="text-[11px] text-theme-light leading-relaxed">
                                        {t('settings.autoBackupAfterFolderSelect')}
                                    </p>
                                )}
                            </div>
                        </div>

                        {syncFolder && !primaryButtonIsFolder && (
                            <Button
                                type="button"
                                onClick={handleSyncFolder}
                                disabled={isSyncing}
                                variant="outline"
                                className="w-full flex items-center justify-center gap-2 text-xs py-2.5"
                            >
                                {isSyncing ? (
                                    <>
                                        <RefreshCw size={14} className="animate-spin" />
                                        {t('settings.syncing')}
                                    </>
                                ) : (
                                    <>
                                        <FolderSync size={14} />
                                        {t('settings.syncFolderNowButton')}
                                    </>
                                )}
                            </Button>
                        )}
                    </div>
                )}

                <p className="text-xs text-theme-secondary/90 leading-relaxed" data-testid="backup-which-help-hint">
                    {t('settings.backupWhichHelpHint')}
                </p>

                {/* Tier 3: Collapsed absolute emergency reserve & encryption options */}
                <Disclosure
                    title={t('settings.emergencyReserveTitle', 'Absolute Notfall-Reserve & weitere Optionen')}
                    open={optionsOpen}
                    onOpenChange={setOptionsOpen}
                    badge={
                        protectionMode !== 'mnemonic_only' || !autoBackupEnabled || !syncBackupEnabled ? (
                            <span className="text-[10px] font-bold uppercase tracking-wider px-2 py-0.5 rounded-full bg-theme-primary/10 text-theme-primary border border-theme-primary/20">
                                {t('common.customized', 'Angepasst')}
                            </span>
                        ) : undefined
                    }
                    toggleTestId="backup-more-options-toggle"
                    contentTestId="backup-more-options-content"
                    className="border border-theme-subtle rounded-2xl overflow-hidden bg-white/50"
                    buttonClassName="w-full flex items-center justify-between gap-3 p-4 bg-slate-50/70 hover:bg-slate-100/70 transition-colors text-left cursor-pointer"
                    contentClassName="p-4 border-t border-theme-subtle bg-white space-y-6"
                >
                    {/* Manual File Export (Emergency Reserve Only) */}
                    <div
                        data-testid="backup-tier3-manual-reserve"
                        className="p-4 rounded-2xl bg-white border border-theme-subtle flex flex-col justify-between space-y-4 shadow-sm"
                    >
                        <div className="space-y-3">
                            <div className="flex items-center gap-2">
                                <FileArchive size={16} className="text-theme-primary" />
                                <h4 className="font-bold text-xs text-theme-secondary uppercase tracking-wider">
                                    {t('settings.exportFileTitle')}
                                </h4>
                            </div>
                            <p className="text-[11px] text-theme-light leading-relaxed">
                                {t('settings.exportFileDesc')}
                            </p>
                            <div
                                data-testid="backup-manual-warning-box"
                                className="p-3 rounded-xl bg-amber-50 border border-amber-300/80 text-[11px] text-amber-950 space-y-1.5 leading-relaxed"
                            >
                                <p className="font-bold flex items-center gap-1.5">
                                    <AlertTriangle size={14} className="text-amber-600 shrink-0" />
                                    <span>
                                        {t(
                                            'settings.manualReserveWarningTitle',
                                            'Wichtige Hinweise zur Notfall-Sicherungsdatei',
                                        )}
                                    </span>
                                </p>
                                <ul className="list-disc pl-5 space-y-1">
                                    <li>
                                        {t(
                                            'settings.manualReservePointDevice',
                                            'Speichere die Datei auf einem zweiten Gerät oder USB-Stick (geht dieses Gerät verloren, ist eine Kopie darauf ebenfalls weg).',
                                        )}
                                    </li>
                                    <li>
                                        {t(
                                            'settings.manualReservePointRenew',
                                            'Erstelle nach jeder wichtigen Zahlung sofort eine neue Datei.',
                                        )}
                                    </li>
                                    <li>
                                        {t(
                                            'settings.manualReservePointStale',
                                            'Spiele niemals eine ältere Datei ein, nachdem du bereits neue Zahlungen gemacht hast – sonst kannst du aus Versehen doppelt ausgeben und wie ein Betrüger dastehen.',
                                        )}
                                    </li>
                                </ul>
                            </div>
                        </div>

                        <Button
                            type="button"
                            onClick={handleExportFile}
                            disabled={isExporting}
                            data-testid="backup-export-file-button"
                            className="w-full flex items-center justify-center gap-2 text-xs py-2.5"
                        >
                            {isExporting ? (
                                <>
                                    <RefreshCw size={14} className="animate-spin" />
                                    {t('settings.exporting')}
                                </>
                            ) : (
                                <>
                                    <FileArchive size={14} />
                                    {t('settings.exportFileButton')}
                                </>
                            )}
                        </Button>
                    </div>

                    {/* Protection Mode Section */}
                    <div className="space-y-3 p-4 bg-slate-50/70 rounded-2xl border border-theme-subtle/60">
                        <div className="space-y-1">
                            <label className="text-[10px] font-black text-theme-light uppercase tracking-widest flex items-center gap-1.5">
                                <ShieldCheck size={13} className="text-theme-primary" />
                                {t('settings.protectionModeTitle')}
                            </label>
                            <p className="text-[11px] text-theme-light leading-relaxed">
                                {t('settings.protectionModeLocalOnlyHint')}
                            </p>
                        </div>

                        <div className="grid grid-cols-1 md:grid-cols-2 gap-3">
                            <label
                                className={`p-3.5 rounded-xl border-2 cursor-pointer transition-all flex flex-col gap-1.5 ${
                                    protectionMode === 'mnemonic_only'
                                        ? 'bg-white border-theme-primary shadow-sm'
                                        : 'bg-white/50 border-theme-subtle/60 hover:border-theme-primary/30'
                                }`}
                            >
                                <div className="flex items-center gap-2">
                                    <input
                                        type="radio"
                                        name="protectionMode"
                                        value="mnemonic_only"
                                        checked={protectionMode === 'mnemonic_only'}
                                        onChange={() => setProtectionMode('mnemonic_only')}
                                        className="h-4 w-4 shrink-0 accent-theme-primary cursor-pointer"
                                    />
                                    <span className="font-bold text-xs text-theme-secondary flex items-center gap-1.5">
                                        <KeyRound size={14} className={protectionMode === 'mnemonic_only' ? 'text-theme-primary' : 'text-theme-light'} />
                                        {t('settings.protectionModeMnemonic')}
                                    </span>
                                </div>
                                <p className="text-[10px] text-theme-light leading-relaxed">
                                    {t('settings.protectionModeMnemonicDesc')}
                                </p>
                            </label>

                            <label
                                className={`p-3.5 rounded-xl border-2 cursor-pointer transition-all flex flex-col gap-1.5 ${
                                    protectionMode === 'custom_password'
                                        ? 'bg-white border-theme-primary shadow-sm'
                                        : 'bg-white/50 border-theme-subtle/60 hover:border-theme-primary/30'
                                }`}
                            >
                                <div className="flex items-center gap-2">
                                    <input
                                        type="radio"
                                        name="protectionMode"
                                        value="custom_password"
                                        checked={protectionMode === 'custom_password'}
                                        onChange={() => setProtectionMode('custom_password')}
                                        className="h-4 w-4 shrink-0 accent-theme-primary cursor-pointer"
                                    />
                                    <span className="font-bold text-xs text-theme-secondary flex items-center gap-1.5">
                                        <ShieldCheck size={14} className={protectionMode === 'custom_password' ? 'text-theme-primary' : 'text-theme-light'} />
                                        {t('settings.protectionModeCustomPassword')}
                                    </span>
                                </div>
                                <p className="text-[10px] text-theme-light leading-relaxed">
                                    {t('settings.protectionModeCustomPasswordDesc')}
                                </p>
                            </label>
                        </div>

                        {protectionMode === 'custom_password' && (
                            <div className="grid grid-cols-1 md:grid-cols-2 gap-3 pt-2 animate-in fade-in duration-300">
                                <div className="space-y-1">
                                    <label className="text-[10px] font-bold text-theme-light uppercase tracking-wider">
                                        {t('settings.backupPasswordLabel')}
                                    </label>
                                    <Input
                                        type="password"
                                        value={backupPassword}
                                        onChange={(e) => setBackupPassword(e.target.value)}
                                        placeholder={t('settings.backupPasswordPlaceholder')}
                                        className="text-xs"
                                    />
                                </div>
                                <div className="space-y-1">
                                    <label className="text-[10px] font-bold text-theme-light uppercase tracking-wider">
                                        {t('settings.backupPasswordConfirmLabel')}
                                    </label>
                                    <Input
                                        type="password"
                                        value={confirmBackupPassword}
                                        onChange={(e) => setConfirmBackupPassword(e.target.value)}
                                        placeholder={t('settings.backupPasswordPlaceholder')}
                                        className="text-xs"
                                    />
                                </div>
                            </div>
                        )}
                    </div>
                </Disclosure>

                {/* Feedback Notification */}
                {feedback && (
                    <div
                        className={`p-4 rounded-2xl border flex items-center gap-3 animate-in fade-in duration-300 ${
                            feedback.type === 'success'
                                ? 'bg-emerald-50 border-emerald-200 text-emerald-800'
                                : 'bg-rose-50 border-rose-200 text-rose-800'
                        }`}
                    >
                        {feedback.type === 'success' ? (
                            <CheckCircle2 size={18} className="text-emerald-600 shrink-0" />
                        ) : (
                            <AlertCircle size={18} className="text-rose-600 shrink-0" />
                        )}
                        <span className="text-xs font-semibold leading-relaxed">{feedback.message}</span>
                    </div>
                )}
            </div>
        </Card>
    );
};

export default BackupSettingsCard;
