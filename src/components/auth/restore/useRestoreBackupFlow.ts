import { useState, useEffect, useCallback, useRef } from 'react';
import { listen } from '@tauri-apps/api/event';
import { useTranslation } from 'react-i18next';
import {
    pickFileOrDirectoryPath,
    readBrowserFileBounded,
    readTauriFileBounded,
} from '../../../utils/fileIo';
import { SeedPhraseValue } from '../SeedPhraseInput';
import { backupService } from '../../../services/backupService';
import { recoveryService } from '../../../services/recoveryService';
import { profileService } from '../../../services/profileService';
import { authService } from '../../../services/authService';
import { protectCommandOptions } from '../../../services/commandPolicy';
import { useOptionalSession } from '../../../context/SessionContext';
import {
    ActiveRecoverySessionDto,
    BackupProbeDto,
    BackupInspectionDto,
    LocalProfileCollisionDto,
    MnemonicLanguage,
    ResolvedSyncTargetDto,
    RestoreOutcomeDto,
    RestoreProbeProgressDto,
    SyncBackupProbeResultDto,
} from '../../../types';
import { translateError, stringifyError } from '../../../utils/errorHelper';
import { extractHumocoDeepLink } from '../../../utils/humocoUri';
import { logger } from '../../../utils/log';
import {
    EMPTY_SEED_STATE,
    RestoreFeedback,
    TopMethod,
    WordsSubPhase,
    buildBackupCredentialArgs,
    parseEffectiveSyncInputsDetailed,
    resolveDefaultCollisionChoice,
    validateDevicePasswordPair,
} from './restoreBackupHelpers';

export interface UseRestoreBackupFlowParams {
    onRestoreSuccess: (outcome: RestoreOutcomeDto) => void;
    onBack: () => void;
    initialPayload?: string;
    initialBackupPath?: string;
    initialMethod?: 'social' | 'words_or_sheet' | 'file_or_folder';
}

/**
 * State and async orchestration hook for the three-branch RestoreBackupView
 * (social recovery, recovery words / emergency sheet / sync, and backup file/folder).
 */
export function useRestoreBackupFlow({
    onRestoreSuccess,
    onBack,
    initialPayload,
    initialBackupPath,
    initialMethod,
}: UseRestoreBackupFlowParams) {
    const { t } = useTranslation();
    const session = useOptionalSession();

    const [method, setMethod] = useState<TopMethod>(() => {
        if (initialMethod) return initialMethod;
        if (initialBackupPath) return 'file_or_folder';
        const normalized = extractHumocoDeepLink(initialPayload)?.toLowerCase() ?? '';
        if (normalized.startsWith('humoco://recovery-reply')) return 'social';
        if (normalized.startsWith('humoco://kit')) return 'words_or_sheet';
        return 'choose';
    });

    const mountedRef = useRef(true);
    const opSeqRef = useRef(0);
    useEffect(() => {
        mountedRef.current = true;
        return () => {
            mountedRef.current = false;
        };
    }, []);

    const [activeSocialSession, setActiveSocialSession] =
        useState<ActiveRecoverySessionDto | null>(null);

    const [wordsPhase, setWordsPhase] = useState<WordsSubPhase>('input');
    const [seedState, setSeedState] = useState<SeedPhraseValue>(EMPTY_SEED_STATE);
    const [syncInput, setSyncInput] = useState<string>('');
    const [syncEdited, setSyncEdited] = useState<boolean>(false);
    const [lastSyncInputs, setLastSyncInputs] = useState<string[]>([]);
    const [syncProbe, setSyncProbe] = useState<SyncBackupProbeResultDto | null>(null);
    const [resolvedSyncTargets, setResolvedSyncTargets] = useState<ResolvedSyncTargetDto[]>([]);
    const [matchedSyncKeyKind, setMatchedSyncKeyKind] = useState<string | null>(null);
    const [takeoverConfirmed, setTakeoverConfirmed] = useState<boolean>(false);

    const [sourcePath, setSourcePath] = useState<string>('');
    const [probe, setProbe] = useState<BackupProbeDto | null>(null);
    const [credentialMode, setCredentialMode] = useState<'password' | 'mnemonic'>('password');
    const [backupPassword, setBackupPassword] = useState<string>('');
    const [fileSeedState, setFileSeedState] = useState<SeedPhraseValue>(EMPTY_SEED_STATE);
    const [isDraggingBackup, setIsDraggingBackup] = useState<boolean>(false);

    const [inspection, setInspection] = useState<BackupInspectionDto | null>(null);
    const [activeCollision, setActiveCollision] = useState<LocalProfileCollisionDto | null>(null);
    const [collisionChoice, setCollisionChoice] = useState<'reset_pw' | 'replace'>('reset_pw');
    const [profileName, setProfileName] = useState<string>('');
    const [newPassword, setNewPassword] = useState<string>('');
    const [confirmNewPassword, setConfirmNewPassword] = useState<string>('');
    const [restoreOutcome, setRestoreOutcome] = useState<RestoreOutcomeDto | null>(null);

    const [isBusy, setIsBusy] = useState<boolean>(false);
    const [probeProgress, setProbeProgress] = useState<RestoreProbeProgressDto | null>(null);
    const [isReconcilingL2, setIsReconcilingL2] = useState<boolean>(false);
    const [feedback, setFeedback] = useState<RestoreFeedback | null>(null);
    const requiresTakeoverConfirmation =
        method === 'words_or_sheet' &&
        (wordsPhase === 'sync_found' || wordsPhase === 'sync_not_found') &&
        !(activeCollision && collisionChoice === 'reset_pw') &&
        Boolean(syncProbe?.remoteSealInfo?.requiresTakeoverConfirmation);

    useEffect(() => {
        if (method !== 'choose' && method !== 'social') return;
        let active = true;
        recoveryService
            .getActiveRecoverySession()
            .then((activeSess) => {
                if (!active) return;
                if (
                    activeSess &&
                    (!activeSess.sessionMode || activeSess.sessionMode === 'restore_new_device')
                ) {
                    setActiveSocialSession(activeSess);
                } else {
                    setActiveSocialSession(null);
                }
            })
            .catch(() => {
                // Ignore session load failure
            });
        return () => {
            active = false;
        };
    }, [method]);

    useEffect(() => {
        const normalized = extractHumocoDeepLink(initialPayload)?.toLowerCase() ?? '';
        if (initialMethod) {
            setMethod(initialMethod);
        } else if (normalized.startsWith('humoco://recovery-reply')) {
            setMethod('social');
        } else if (normalized.startsWith('humoco://kit')) {
            setMethod('words_or_sheet');
        }
    }, [initialMethod, initialPayload]);

    const probeAndAdvanceFile = useCallback(
        async (path: string) => {
            const seq = ++opSeqRef.current;
            setFeedback(null);
            setIsBusy(true);
            try {
                const probeResult = await backupService.probeBackup(path);
                if (!mountedRef.current || seq !== opSeqRef.current) return;
                setSourcePath(path);
                setProbe(probeResult);
                setInspection(null);
                setActiveCollision(null);
                setMatchedSyncKeyKind(null);
                setCredentialMode(probeResult.supportsPasswordRestore ? 'password' : 'mnemonic');
                setMethod('file_or_folder');
            } catch (err) {
                if (!mountedRef.current || seq !== opSeqRef.current) return;
                logger.error('Failed to probe backup', err);
                setFeedback({ type: 'error', message: translateError(err, t) });
            } finally {
                if (mountedRef.current && seq === opSeqRef.current) {
                    setIsBusy(false);
                }
            }
        },
        [t]
    );

    useEffect(() => {
        if (initialBackupPath) {
            void probeAndAdvanceFile(initialBackupPath);
        }
    }, [initialBackupPath, probeAndAdvanceFile]);

    const handleSeedStateChange = useCallback(
        (next: SeedPhraseValue) => {
            setSeedState(next);
            if (!syncEdited && next.detectedKit && next.detectedKit.syncUrls.length > 0) {
                setSyncInput(next.detectedKit.syncUrls.join(', '));
            }
        },
        [syncEdited]
    );

    useEffect(() => {
        if (
            feedback?.message === t('auth.enterValidSeed') &&
            (seedState.isValid || fileSeedState.isValid)
        ) {
            setFeedback(null);
        }
    }, [feedback, seedState.isValid, fileSeedState.isValid, t]);

    const validateSeedSynchronouslyIfNeeded = async (
        seed: SeedPhraseValue,
    ): Promise<SeedPhraseValue | null> => {
        if (seed.isValid) return seed;
        const words = seed.mnemonic.trim().split(/\s+/).filter(Boolean);
        if (words.length !== 12 && words.length !== 24) return null;
        const normalized = words.join(' ');
        const tryLangs: MnemonicLanguage[] = Array.from(
            new Set<MnemonicLanguage>([
                seed.language,
                'english',
                'german',
                'spanish',
                'french',
                'italian',
            ]),
        );
        for (const lang of tryLangs) {
            try {
                await profileService.validateMnemonic(normalized, lang);
                return { ...seed, mnemonic: normalized, language: lang, isValid: true };
            } catch {
                // try next language fallback
            }
        }
        return null;
    };

    const handleHeaderBack = () => {
        setFeedback(null);
        if (method === 'words_or_sheet') {
            if (wordsPhase !== 'input') {
                setWordsPhase('input');
                setInspection(null);
                setActiveCollision(null);
                setTakeoverConfirmed(false);
                return;
            }
            setTakeoverConfirmed(false);
            setMethod('choose');
            return;
        }
        if (method === 'file_or_folder') {
            if (inspection) {
                setInspection(null);
                setActiveCollision(null);
                return;
            }
            if (probe) {
                setProbe(null);
                setSourcePath('');
                return;
            }
            setMethod('choose');
            return;
        }
        if (method === 'social') {
            setMethod('choose');
            return;
        }
        onBack();
    };

    const runSyncProbe = async (inputsToProbe: string[], seedOverride?: SeedPhraseValue) => {
        const activeSeed = seedOverride ?? seedState;
        const seq = ++opSeqRef.current;
        setIsBusy(true);
        setProbeProgress(null);
        setTakeoverConfirmed(false);
        setFeedback(null);
        let unlisten: (() => void) | undefined;
        try {
            if (typeof listen === 'function') {
                unlisten = await listen<RestoreProbeProgressDto>(
                    'humoco://restore-probe-progress',
                    (event) => {
                        if (mountedRef.current && seq === opSeqRef.current) {
                            setProbeProgress(event.payload);
                        }
                    },
                ).catch(() => undefined);
            }
            const probeRes = await backupService.probeSyncBackup({
                syncInputs: inputsToProbe,
                mnemonic: activeSeed.mnemonic,
                passphrase: activeSeed.passphrase || null,
                language: activeSeed.language,
            });
            if (!mountedRef.current || seq !== opSeqRef.current) return;
            setLastSyncInputs(inputsToProbe);
            setSyncProbe(probeRes);
            setResolvedSyncTargets(probeRes.resolvedSyncTargets);
            setNewPassword('');
            setConfirmNewPassword('');

            if (probeRes.status === 'found' && probeRes.stagedPath && probeRes.inspection) {
                setSourcePath(probeRes.stagedPath);
                setInspection(probeRes.inspection);
                setMatchedSyncKeyKind(probeRes.matchedKeyKind);
                setCredentialMode('mnemonic');
                setProbe({
                    sourceKind: 'file',
                    protectionMode: probeRes.inspection.protectionMode,
                    supportsPasswordRestore: false,
                    supportsMnemonicRestore: true,
                    blobCount: probeRes.inspection.blobCount,
                    customStandardCount: probeRes.inspection.customStandardCount,
                });
                const coll = probeRes.inspection.localCollision ?? probeRes.localCollision;
                setActiveCollision(coll);
                if (coll) {
                    setCollisionChoice(resolveDefaultCollisionChoice(coll, probeRes.inspection));
                }
                setWordsPhase('sync_found');
            } else {
                setInspection(null);
                setActiveCollision(probeRes.localCollision);
                setWordsPhase(probeRes.status === 'not_found' ? 'sync_not_found' : 'sync_unreachable');
            }
        } catch (err) {
            if (!mountedRef.current || seq !== opSeqRef.current) return;
            logger.error(`Probe sync backup failed: ${stringifyError(err)}`);
            setFeedback({ type: 'error', message: translateError(err, t) });
        } finally {
            unlisten?.();
            if (mountedRef.current && seq === opSeqRef.current) {
                setProbeProgress(null);
                setIsBusy(false);
            }
        }
    };

    const handleWordsContinue = async (e?: React.FormEvent) => {
        e?.preventDefault();
        setFeedback(null);
        let resolvedSeed = seedState;
        if (!resolvedSeed.isValid) {
            setIsBusy(true);
            const validated = await validateSeedSynchronouslyIfNeeded(seedState);
            setIsBusy(false);
            if (!validated) {
                setFeedback({ type: 'error', message: t('auth.enterValidSeed') });
                return;
            }
            resolvedSeed = validated;
            setSeedState(validated);
        }
        const parsedSyncInputs = parseEffectiveSyncInputsDetailed(
            syncInput,
            syncEdited,
            resolvedSeed.detectedKit
        );
        if (parsedSyncInputs.linkWithoutSync) {
            setFeedback({ type: 'error', message: t('backup.syncLinkMissingAddress') });
            return;
        }
        const effectiveSyncInputs = parsedSyncInputs.inputs;
        if (effectiveSyncInputs.length === 0) {
            setIsBusy(true);
            try {
                const preview = await backupService.previewMnemonicIdentity({
                    mnemonic: resolvedSeed.mnemonic,
                    passphrase: resolvedSeed.passphrase || null,
                    language: resolvedSeed.language,
                });
                setSyncProbe(null);
                setTakeoverConfirmed(false);
                setResolvedSyncTargets([]);
                setInspection(null);
                setActiveCollision(preview.localCollision);
                setNewPassword('');
                setConfirmNewPassword('');
                setWordsPhase('direct_setup');
            } catch (err) {
                setFeedback({ type: 'error', message: translateError(err, t) });
            } finally {
                setIsBusy(false);
            }
            return;
        }
        await runSyncProbe(effectiveSyncInputs, resolvedSeed);
    };

    const handleDirectOpenProfile = async (e: React.FormEvent) => {
        e.preventDefault();
        setFeedback(null);

        const effectiveProfileName = profileName.trim();
        if (!effectiveProfileName) {
            setFeedback({ type: 'error', message: t('profile.profileNameRequired') });
            return;
        }
        const pwErr = validateDevicePasswordPair(newPassword, confirmNewPassword, t);
        if (pwErr) {
            setFeedback({ type: 'error', message: pwErr });
            return;
        }
        if (requiresTakeoverConfirmation && !takeoverConfirmed) {
            return;
        }

        setIsBusy(true);
        try {
            const localInstanceId = await authService.getLocalInstanceId();
            const createdFolder =
                (await profileService.createProfile({
                    profileName: effectiveProfileName,
                    mnemonic: seedState.mnemonic,
                    passphrase: seedState.passphrase || undefined,
                    password: newPassword,
                    localInstanceId,
                    language: seedState.language,
                    retainMnemonic: true,
                    isSeedRecovery: true,
                    initialReachPreset: 'medium',
                    initialSyncTargets:
                        resolvedSyncTargets.length > 0 ? resolvedSyncTargets : undefined,
                    confirmTakeover: requiresTakeoverConfirmation ? takeoverConfirmed : undefined,
                    takeoverRemoteEpoch: requiresTakeoverConfirmation
                        ? syncProbe?.remoteSealInfo?.epoch
                        : undefined,
                })) || '';
            let resolvedFolder = createdFolder;
            if (!resolvedFolder && typeof authService.listProfiles === 'function') {
                const profiles = await authService.listProfiles().catch(() => []);
                const matched = profiles.find((p) => p.profileName === effectiveProfileName);
                resolvedFolder = matched?.folderName || '';
            }
            onRestoreSuccess({
                folderName: resolvedFolder,
                profileName: effectiveProfileName,
                activeVoucherQueriesCount: 0,
                reconciledSpentCount: 0,
                restoredStandardsCount: 0,
                l2ReconciliationStatus: 'no_servers',
            });
        } catch (err) {
            logger.error(`Direct profile open failed: ${stringifyError(err)}`);
            setFeedback({ type: 'error', message: translateError(err, t) });
        } finally {
            setIsBusy(false);
        }
    };

    const handleDirectCollisionResetPassword = async (e: React.FormEvent) => {
        e.preventDefault();
        if (!activeCollision) return;
        setFeedback(null);

        const pwErr = validateDevicePasswordPair(newPassword, confirmNewPassword, t);
        if (pwErr) {
            setFeedback({ type: 'error', message: pwErr });
            return;
        }

        setIsBusy(true);
        try {
            const localInstanceId = await authService.getLocalInstanceId();
            await profileService.recoverWallet({
                folderName: activeCollision.folderName,
                mnemonic: seedState.mnemonic,
                passphrase: seedState.passphrase || undefined,
                newPassword,
                localInstanceId,
                language: seedState.language,
                expectedUserId: activeCollision.userId,
            });
            onRestoreSuccess({
                folderName: activeCollision.folderName,
                profileName: activeCollision.profileName,
                activeVoucherQueriesCount: 0,
                reconciledSpentCount: 0,
                restoredStandardsCount: 0,
                l2ReconciliationStatus: 'reconciled',
            });
        } catch (err) {
            setFeedback({ type: 'error', message: translateError(err, t) });
        } finally {
            setIsBusy(false);
        }
    };

    const handleSelectSource = async (directory: boolean) => {
        setFeedback(null);
        try {
            const path = await pickFileOrDirectoryPath({
                directory,
                ...(directory
                    ? {}
                    : { filters: [{ name: 'Human Money Backup', extensions: ['hmcbackup'] }] }),
            });
            if (path) {
                if (!directory && path.trim().toLowerCase().startsWith('content://')) {
                    const bytes = await readTauriFileBounded(path);
                    const staged = await backupService.stageDroppedBackupBytes(bytes);
                    await probeAndAdvanceFile(staged);
                } else {
                    await probeAndAdvanceFile(path);
                }
            }
        } catch (err) {
            logger.error(
                `Failed to open backup ${directory ? 'folder' : 'file'}: ${stringifyError(err)}`
            );
            setFeedback({ type: 'error', message: translateError(err, t) });
        }
    };

    const handleInlineDrop = async (e: React.DragEvent) => {
        e.preventDefault();
        e.stopPropagation();
        setIsDraggingBackup(false);
        const file = e.dataTransfer?.files?.[0];
        if (!file) return;
        setFeedback(null);
        setIsBusy(true);
        try {
            const bytes = await readBrowserFileBounded(file);
            const staged = await backupService.stageDroppedBackupBytes(bytes);
            await probeAndAdvanceFile(staged);
        } catch (err) {
            setFeedback({ type: 'error', message: translateError(err, t) });
        } finally {
            setIsBusy(false);
        }
    };

    const handleInspectFileBackup = async () => {
        setFeedback(null);
        let resolvedFileSeed = fileSeedState;
        if (credentialMode === 'password') {
            if (!backupPassword) {
                setFeedback({ type: 'error', message: t('settings.backupPasswordMinLength') });
                return;
            }
        } else if (!resolvedFileSeed.isValid) {
            setIsBusy(true);
            const validated = await validateSeedSynchronouslyIfNeeded(fileSeedState);
            if (!validated) {
                setIsBusy(false);
                setFeedback({ type: 'error', message: t('auth.enterValidSeed') });
                return;
            }
            resolvedFileSeed = validated;
            setFileSeedState(validated);
        }

        setIsBusy(true);
        try {
            const result = await backupService.inspectBackup({
                sourcePath,
                ...buildBackupCredentialArgs(credentialMode, backupPassword, resolvedFileSeed),
            });
            setInspection(result);
            setActiveCollision(result.localCollision);
            if (result.localCollision) {
                setCollisionChoice(resolveDefaultCollisionChoice(result.localCollision, result));
            }
        } catch (err) {
            logger.error(`Inspect backup failed: ${stringifyError(err)}`);
            setFeedback({ type: 'error', message: translateError(err, t) });
        } finally {
            setIsBusy(false);
        }
    };

    const handleRestoreFromInspectedBackup = async (e: React.FormEvent) => {
        e.preventDefault();
        setFeedback(null);
        const pwErr = validateDevicePasswordPair(newPassword, confirmNewPassword, t);
        if (pwErr) {
            setFeedback({ type: 'error', message: pwErr });
            return;
        }
        if (requiresTakeoverConfirmation && !takeoverConfirmed) {
            return;
        }

        const activeCredSeed = method === 'words_or_sheet' ? seedState : fileSeedState;
        const effectiveCredMode = method === 'words_or_sheet' ? 'mnemonic' : credentialMode;

        setIsBusy(true);
        try {
            const localInstanceId = await authService.getLocalInstanceId();
            if (activeCollision && collisionChoice === 'reset_pw') {
                await backupService.resetLocalPasswordViaBackup({
                    targetFolderName: activeCollision.folderName,
                    sourcePath,
                    ...buildBackupCredentialArgs(
                        effectiveCredMode,
                        backupPassword,
                        activeCredSeed,
                    ),
                    newPassword,
                    localInstanceId,
                });
                onRestoreSuccess({
                    folderName: activeCollision.folderName,
                    profileName: activeCollision.profileName,
                    activeVoucherQueriesCount: 0,
                    reconciledSpentCount: 0,
                    restoredStandardsCount: 0,
                    l2ReconciliationStatus: 'reconciled',
                });
                return;
            }

            const outcome = await backupService.restoreBackup({
                sourcePath,
                ...buildBackupCredentialArgs(
                    effectiveCredMode,
                    backupPassword,
                    activeCredSeed,
                ),
                newPassword,
                localInstanceId,
                replaceFolderName:
                    activeCollision && collisionChoice === 'replace'
                        ? activeCollision.folderName
                        : null,
                resolvedSyncTargets:
                    resolvedSyncTargets.length > 0 ? resolvedSyncTargets : null,
                confirmTakeover: requiresTakeoverConfirmation ? takeoverConfirmed : undefined,
                takeoverRemoteEpoch: requiresTakeoverConfirmation
                    ? syncProbe?.remoteSealInfo?.epoch
                    : undefined,
            });
            setRestoreOutcome(outcome);
            setMethod('completed');
        } catch (err) {
            logger.error(`Restore backup failed: ${stringifyError(err)}`);
            setFeedback({ type: 'error', message: translateError(err, t) });
        } finally {
            setIsBusy(false);
        }
    };

    const handleReconcileL2 = async () => {
        const seq = ++opSeqRef.current;
        setIsReconcilingL2(true);
        setFeedback(null);
        try {
            const res = newPassword
                ? await backupService.reconcileRestoredWalletL2(newPassword)
                : session?.protectAction
                  ? await session.protectAction(async (pwd) => {
                        return await backupService.reconcileRestoredWalletL2(pwd || undefined);
                    }, protectCommandOptions('reconcile_restored_wallet_l2'))
                  : await backupService.reconcileRestoredWalletL2(undefined);
            if (!mountedRef.current || seq !== opSeqRef.current || !res) return;
            if (restoreOutcome) {
                setRestoreOutcome({
                    ...restoreOutcome,
                    reconciledSpentCount: res.reconciledSpentCount,
                    l2ReconciliationStatus: res.l2ReconciliationStatus,
                });
            }
            const statusSettled =
                res.l2ReconciliationStatus === 'reconciled' ||
                res.l2ReconciliationStatus === 'no_anchored_vouchers';
            const isSettled = !res.pendingRestoreL2Reconciliation && statusSettled;
            setFeedback(
                isSettled
                    ? { type: 'success', message: t('profile.backupRestoreReconcileSuccess') }
                    : {
                          type: 'error',
                          message:
                              res.pendingRestoreL2Reconciliation && statusSettled
                                  ? t('transfer.pendingL2ReconciliationStillBlocked')
                                  : t('profile.backupRestoreReconcileOffline'),
                      }
            );
        } catch (err) {
            if (!mountedRef.current || seq !== opSeqRef.current) return;
            setFeedback({ type: 'error', message: translateError(err, t) });
        } finally {
            if (mountedRef.current && seq === opSeqRef.current) {
                setIsReconcilingL2(false);
            }
        }
    };

    return {
        method,
        setMethod,
        wordsPhase,
        setWordsPhase,
        activeSocialSession,
        seedState,
        syncInput,
        setSyncInput,
        setSyncEdited,
        syncProbe,
        requiresTakeoverConfirmation,
        takeoverConfirmed,
        setTakeoverConfirmed,
        lastSyncInputs,
        setResolvedSyncTargets,
        matchedSyncKeyKind,
        sourcePath,
        probe,
        setProbe,
        setSourcePath,
        credentialMode,
        setCredentialMode,
        backupPassword,
        setBackupPassword,
        setFileSeedState,
        isDraggingBackup,
        setIsDraggingBackup,
        inspection,
        setInspection,
        activeCollision,
        setActiveCollision,
        collisionChoice,
        setCollisionChoice,
        profileName,
        setProfileName,
        newPassword,
        setNewPassword,
        confirmNewPassword,
        setConfirmNewPassword,
        restoreOutcome,
        setRestoreOutcome,
        isBusy,
        probeProgress,
        isReconcilingL2,
        feedback,
        setFeedback,
        handleSeedStateChange,
        handleHeaderBack,
        runSyncProbe,
        handleWordsContinue,
        handleDirectOpenProfile,
        handleDirectCollisionResetPassword,
        handleSelectFile: () => handleSelectSource(false),
        handleSelectFolder: () => handleSelectSource(true),
        handleInlineDrop,
        handleInspectFileBackup,
        handleRestoreFromInspectedBackup,
        handleReconcileL2,
    };
}
