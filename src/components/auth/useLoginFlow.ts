import { useState, useEffect, useRef, useCallback } from 'react';
import { useTranslation } from 'react-i18next';
import {
    authService,
    buildBiometricPromptStrings,
    isBiometricFatalFallbackError,
    ProfilePinStatusDto,
} from '../../services/authService';
import { recoveryService } from '../../services/recoveryService';
import { profileService } from '../../services/profileService';
import { ActiveRecoverySessionDto, ProfileInfo } from '../../types';
import { translateError, isBackendError, stringifyError } from '../../utils/errorHelper';
import { logger } from '../../utils/log';
import { clearFirstStepsDismissed } from '../wallet/FirstStepsChecklist';

export interface UseLoginFlowParams {
    onLoginSuccess: (profileName: string, folderName?: string) => void;
    onSwitchToCreate: () => void;
    initialNotice?: string;
}

/**
 * Manages profile loading, PIN vs master password login, device handover,
 * clone alerts, and two-step profile deletion state for the Login view.
 */
export function useLoginFlow({
    onLoginSuccess,
    onSwitchToCreate: _onSwitchToCreate,
    initialNotice,
}: UseLoginFlowParams) {
    const { t } = useTranslation();

    const [profiles, setProfiles] = useState<ProfileInfo[]>([]);
    const [selectedProfile, setSelectedProfile] = useState<string>('');
    const selectedProfileRef = useRef(selectedProfile);
    selectedProfileRef.current = selectedProfile;
    const [password, setPassword] = useState('');
    const [pinStatus, setPinStatus] = useState<ProfilePinStatusDto | null>(null);
    const [authMethod, setAuthMethod] = useState<'pin' | 'biometric' | 'password'>('password');
    const [pin, setPin] = useState('');
    const [feedbackMsg, setFeedbackMsg] = useState(initialNotice ?? '');
    const [feedbackType, setFeedbackType] = useState<'error' | 'success' | 'info' | null>(
        initialNotice ? 'success' : null
    );

    const [isLoading, setIsLoading] = useState(false);
    const [isLoggingIn, setIsLoggingIn] = useState(false);
    const [showHandoverUI, setShowHandoverUI] = useState(false);
    const [showPostHandoverWarning, setShowPostHandoverWarning] = useState(false);
    const [handoverUserId, setHandoverUserId] = useState('');
    const [showSupersededUI, setShowSupersededUI] = useState(false);
    const [reclaimError, setReclaimError] = useState('');
    const [supersededTargetEpoch, setSupersededTargetEpoch] = useState<number | undefined>(
        undefined
    );
    const [showCloneUI, setShowCloneUI] = useState(false);
    const [showForkUI, setShowForkUI] = useState(false);

    const [showDeleteConfirm, setShowDeleteConfirm] = useState(false);
    const [showDeletePasswordPrompt, setShowDeletePasswordPrompt] = useState(false);
    const [deletePassword, setDeletePassword] = useState('');
    const [deleteUserId, setDeleteUserId] = useState('');
    const [isDeleting, setIsDeleting] = useState(false);
    const [isVerifyingDelete, setIsVerifyingDelete] = useState(false);
    const [deleteError, setDeleteError] = useState('');
    const [showRenameModal, setShowRenameModal] = useState(false);
    const [renameValue, setRenameValue] = useState('');
    const [renameError, setRenameError] = useState('');
    const [isRenaming, setIsRenaming] = useState(false);
    const [activeSocialSession, setActiveSocialSession] =
        useState<ActiveRecoverySessionDto | null>(null);

    const passwordInputRef = useRef<HTMLInputElement>(null);
    const pinInputRef = useRef<HTMLInputElement>(null);
    const isVerifyingDeleteRef = useRef(false);
    const isDeletingRef = useRef(false);

    const setFeedback = useCallback((msg: string, type: 'error' | 'success' | 'info' | null) => {
        setFeedbackMsg(msg);
        setFeedbackType(type);
    }, []);

    useEffect(() => {
        if (initialNotice) {
            setFeedback(initialNotice, 'success');
        }
    }, [initialNotice, setFeedback]);

    useEffect(() => {
        let active = true;
        logger.info('Login component displayed');
        (async () => {
            setIsLoading(true);
            try {
                const availableProfiles = await authService.listProfiles();
                if (!active) return;
                setProfiles(availableProfiles);
                if (availableProfiles.length > 0) {
                    setSelectedProfile((prev) => prev || availableProfiles[0].folderName);
                }
            } catch (e) {
                if (!active) return;
                setFeedback(`${t('profile.accessError')}: ${translateError(e, t)}`, 'error');
            } finally {
                if (active) setIsLoading(false);
            }
        })();
        return () => {
            active = false;
        };
        // eslint-disable-next-line react-hooks/exhaustive-deps
    }, []);

    useEffect(() => {
        let active = true;
        recoveryService
            .getActiveRecoverySession?.()
            ?.then((session) => {
                if (active && session) {
                    setActiveSocialSession(session);
                }
            })
            ?.catch(() => {});
        return () => {
            active = false;
        };
    }, []);

    useEffect(() => {
        if (!selectedProfile) {
            setPinStatus(null);
            setAuthMethod('password');
            setPin('');
            return;
        }
        let active = true;
        Promise.resolve(authService.getProfilePinStatus?.(selectedProfile))
            .then((dto) => {
                if (!active) return;
                if (dto && dto.enabled) {
                    setPinStatus(dto);
                    if (dto.passwordCheckDue) {
                        setAuthMethod('password');
                    } else {
                        setAuthMethod(dto.method === 'biometric' ? 'biometric' : 'pin');
                    }
                } else {
                    setPinStatus(dto ?? null);
                    setAuthMethod('password');
                }
                setPin('');
            })
            .catch(() => {
                if (!active) return;
                setPinStatus(null);
                setAuthMethod('password');
            });
        return () => {
            active = false;
        };
    }, [selectedProfile]);

    const handleSharedLoginError = useCallback(
        (e: unknown) => {
            const msg = stringifyError(e);
            const code = isBackendError(e) ? e.code : '';
            if (
                code === 'error.security.supersededByHandover' ||
                msg.includes('transferred to another device') ||
                msg.includes('SupersededByHandover')
            ) {
                const epoch =
                    isBackendError(e) && e.details?.targetEpoch
                        ? parseInt(e.details.targetEpoch, 10)
                        : undefined;
                setSupersededTargetEpoch(epoch);
                setShowSupersededUI(true);
            } else if (
                code === 'error.security.concurrentCloneDetected' ||
                msg.includes('Concurrent clone detected') ||
                msg.includes('WalletConcurrentCloneDetected')
            ) {
                setShowCloneUI(true);
            } else if (
                code === 'error.security.walletLockedDueToFork' ||
                msg.includes('WalletLockedDueToFork') ||
                msg.includes('SealForkDetected')
            ) {
                setShowForkUI(true);
            } else if (
                code === 'error.auth.deviceMismatch' ||
                msg.includes('Device Mismatch') ||
                msg.includes('different device')
            ) {
                setFeedback(translateError(e, t), 'error');
                setShowHandoverUI(true);
            } else {
                setFeedback(`${t('profile.verificationFailure')}: ${translateError(e, t)}`, 'error');
            }
        },
        [setFeedback, t]
    );

    const handlePinLogin = async () => {
        if (!selectedProfile || pin.length < 6) {
            setFeedback(t('settings.pinValidationDigits'), 'error');
            return;
        }

        setIsLoggingIn(true);
        setFeedback('', null);
        const profileToLogin = selectedProfile;

        setTimeout(async () => {
            try {
                const localInstanceId = await authService.getLocalInstanceId();
                await authService.loginWithPin({
                    folderName: profileToLogin,
                    pin,
                    cleanupOnLogin: true,
                    localInstanceId,
                });
                const loggedInProfile = profiles.find((p) => p.folderName === profileToLogin);
                if (loggedInProfile) {
                    onLoginSuccess(loggedInProfile.profileName, loggedInProfile.folderName);
                }
            } catch (e) {
                const msg = stringifyError(e);
                const code = isBackendError(e) ? e.code : '';
                if (
                    code === 'error.auth.pinWipedMaxAttempts' ||
                    msg.includes('PIN slot wiped') ||
                    msg.includes('pinWipedMaxAttempts')
                ) {
                    setPinStatus((prev) =>
                        prev
                            ? {
                                  ...prev,
                                  enabled: false,
                                  remainingAttempts: 0,
                                  failedAttempts: prev.maxAttempts,
                              }
                            : null
                    );
                    setAuthMethod('password');
                    setPin('');
                    setFeedback(translateError(e, t), 'error');
                    passwordInputRef.current?.focus();
                } else if (
                    code === 'error.auth.invalidPin' ||
                    msg.includes('Invalid PIN') ||
                    msg.includes('invalidPin')
                ) {
                    setPinStatus((prev) => {
                        if (!prev) return prev;
                        const nextFailed = prev.failedAttempts + 1;
                        return {
                            ...prev,
                            failedAttempts: nextFailed,
                            remainingAttempts: Math.max(0, prev.maxAttempts - nextFailed),
                        };
                    });
                    setPin('');
                    setFeedback(translateError(e, t), 'error');
                    pinInputRef.current?.focus();
                } else {
                    handleSharedLoginError(e);
                }
            } finally {
                setIsLoggingIn(false);
            }
        }, 150);
    };

    const handleBiometricLogin = async () => {
        if (!selectedProfile || isLoggingIn) return;
        setIsLoggingIn(true);
        setFeedback('', null);
        const profileToLogin = selectedProfile;
        try {
            const localInstanceId = await authService.getLocalInstanceId();
            await authService.loginWithBiometric({
                folderName: profileToLogin,
                cleanupOnLogin: true,
                localInstanceId,
                ...buildBiometricPromptStrings(t),
            });
            const loggedInProfile = profiles.find((p) => p.folderName === profileToLogin);
            if (loggedInProfile) {
                onLoginSuccess(loggedInProfile.profileName, loggedInProfile.folderName);
            }
        } catch (e) {
            const code = isBackendError(e) ? e.code : '';
            if (isBiometricFatalFallbackError(e)) {
                setPinStatus((prev) =>
                    prev ? { ...prev, enabled: false, method: 'none' } : null
                );
                setAuthMethod('password');
                setFeedback(translateError(e, t), 'error');
                passwordInputRef.current?.focus();
            } else if (code === 'error.auth.biometricCancelled') {
                setFeedback('', null);
                // Refresh strike count immediately so remainingAttempts stays honest after failed scans
                Promise.resolve(authService.getProfilePinStatus?.(profileToLogin))
                    .then((dto) => {
                        if (dto && selectedProfileRef.current === profileToLogin) {
                            setPinStatus(dto);
                        }
                    })
                    .catch(() => {});
            } else {
                handleSharedLoginError(e);
            }
        } finally {
            setIsLoggingIn(false);
        }
    };

    const handleLogin = async () => {
        if (!selectedProfile || !password) {
            setFeedback(t('profile.loginSelectProfile'), 'error');
            return;
        }

        setIsLoggingIn(true);
        setFeedback('', null);
        const profileToLogin = selectedProfile;

        setTimeout(async () => {
            try {
                const localInstanceId = await authService.getLocalInstanceId();
                await authService.login({
                    folderName: profileToLogin,
                    password,
                    cleanupOnLogin: true,
                    localInstanceId,
                });
                const loggedInProfile = profiles.find((p) => p.folderName === profileToLogin);
                if (loggedInProfile) {
                    onLoginSuccess(loggedInProfile.profileName, loggedInProfile.folderName);
                }
            } catch (e) {
                handleSharedLoginError(e);
                const errStr = stringifyError(e);
                const errCode = isBackendError(e) ? e.code : '';
                const isDeviceMismatch =
                    errCode === 'error.auth.deviceMismatch' ||
                    errStr.includes('Device Mismatch') ||
                    errStr.includes('different device');
                if (!isDeviceMismatch) {
                    setPassword('');
                    passwordInputRef.current?.focus();
                }
            } finally {
                setIsLoggingIn(false);
            }
        }, 150);
    };

    const handleHandover = async (allowFromLock = false): Promise<boolean> => {
        if (!selectedProfile || !password.trim()) {
            const msg = t('auth.enterPasswordToContinue');
            setFeedback(msg, 'error');
            setReclaimError(msg);
            return false;
        }
        setIsLoggingIn(true);
        setReclaimError('');
        setFeedback(t('profile.linkingDevice'), 'info');
        try {
            const localInstanceId = await authService.getLocalInstanceId();
            await authService.handoverToThisDevice({
                folderName: selectedProfile,
                password,
                targetInstanceId: localInstanceId,
                allowFromLock,
            });
            const userId = await profileService.getUserId();
            setHandoverUserId(userId);
            setShowPostHandoverWarning(true);
            return true;
        } catch (e) {
            const errMsg = `${t('profile.handoverFailure')}: ${translateError(e, t)}`;
            setFeedback(errMsg, 'error');
            setReclaimError(errMsg);
            return false;
        } finally {
            setIsLoggingIn(false);
        }
    };

    const handleVerifyDeletePassword = async () => {
        if (isVerifyingDeleteRef.current || !selectedProfile || !deletePassword) return;
        isVerifyingDeleteRef.current = true;
        setIsVerifyingDelete(true);
        setDeleteError('');
        try {
            const userId = await authService.verifyProfilePassword({
                folderName: selectedProfile,
                password: deletePassword,
            });
            setDeleteUserId(userId);
            setShowDeletePasswordPrompt(false);
            setShowDeleteConfirm(true);
        } catch (e) {
            setDeleteError(`${t('profile.authenticationError')}: ${translateError(e, t)}`);
        } finally {
            isVerifyingDeleteRef.current = false;
            setIsVerifyingDelete(false);
        }
    };

    const handleDeleteProfile = async () => {
        if (isDeletingRef.current || !selectedProfile || !deletePassword) return;
        isDeletingRef.current = true;
        const targetFolder = selectedProfile;
        const targetUserId =
            deleteUserId || profiles.find((p) => p.folderName === targetFolder)?.userId;
        setIsDeleting(true);
        setDeleteError('');
        setFeedback(t('profile.deleting'), 'info');
        try {
            await authService.deleteProfile({
                folderName: targetFolder,
                password: deletePassword,
            });
            clearFirstStepsDismissed(targetUserId);
            clearFirstStepsDismissed(targetFolder);
            setShowDeleteConfirm(false);
            setDeletePassword('');
            setDeleteUserId('');
            setPassword('');
            setPin('');
            setPinStatus(null);
            setAuthMethod('password');
            setShowHandoverUI(false);
            setShowSupersededUI(false);
            setShowCloneUI(false);
            setShowForkUI(false);
            setReclaimError('');
            setActiveSocialSession((prev) =>
                prev?.targetFolderName === targetFolder ? null : prev
            );
            setFeedback(t('profile.deletedSuccess'), 'success');
            try {
                const availableProfiles = await authService.listProfiles();
                setProfiles(availableProfiles);
                setSelectedProfile(availableProfiles[0]?.folderName ?? '');
            } catch (listErr) {
                logger.warn(`Failed to refresh profiles after delete: ${stringifyError(listErr)}`);
                const remaining = profiles.filter((p) => p.folderName !== targetFolder);
                setProfiles(remaining);
                setSelectedProfile(remaining[0]?.folderName ?? '');
            }
        } catch (e) {
            const errorMsg = `${t('profile.purgeFailure')}: ${translateError(e, t)}`;
            setDeleteError(errorMsg);
            setFeedback(errorMsg, 'error');
        } finally {
            isDeletingRef.current = false;
            setIsDeleting(false);
        }
    };

    const handleOpenRename = () => {
        const currentName = profiles.find((p) => p.folderName === selectedProfile)?.profileName ?? '';
        setRenameValue(currentName);
        setRenameError('');
        setShowRenameModal(true);
    };

    const handleRenameProfile = async () => {
        if (!selectedProfile) return;
        const trimmed = renameValue.trim();
        if (!trimmed) {
            setRenameError(t('profile.renameFailure'));
            return;
        }
        setIsRenaming(true);
        setRenameError('');
        try {
            const updated = await authService.renameProfile({
                folderName: selectedProfile,
                newName: trimmed,
            });
            setProfiles((prev) =>
                prev.map((p) => (p.folderName === updated.folderName ? updated : p))
            );
            setShowRenameModal(false);
            setFeedback(t('profile.renamedSuccess'), 'success');
        } catch (e) {
            const errorMsg = `${t('profile.renameFailure')}: ${translateError(e, t)}`;
            setRenameError(errorMsg);
        } finally {
            setIsRenaming(false);
        }
    };

    const activeProfile = profiles.find((p) => p.folderName === selectedProfile);
    const activeProfileName = activeProfile?.profileName || t('profile.unknown');

    return {
        profiles,
        selectedProfile,
        setSelectedProfile,
        activeProfileName,
        password,
        setPassword,
        pinStatus,
        authMethod,
        setAuthMethod,
        pin,
        setPin,
        feedbackMsg,
        feedbackType,
        setFeedback,
        isLoading,
        isLoggingIn,
        showHandoverUI,
        setShowHandoverUI,
        showPostHandoverWarning,
        handoverUserId,
        showSupersededUI,
        setShowSupersededUI,
        reclaimError,
        setReclaimError,
        supersededTargetEpoch,
        showCloneUI,
        setShowCloneUI,
        showForkUI,
        setShowForkUI,
        showDeleteConfirm,
        setShowDeleteConfirm,
        showDeletePasswordPrompt,
        setShowDeletePasswordPrompt,
        deletePassword,
        setDeletePassword,
        deleteUserId,
        isDeleting,
        isVerifyingDelete,
        deleteError,
        setDeleteError,
        showRenameModal,
        setShowRenameModal,
        renameValue,
        setRenameValue,
        renameError,
        setRenameError,
        isRenaming,
        activeSocialSession,
        passwordInputRef,
        pinInputRef,
        handlePinLogin,
        handleBiometricLogin,
        handleLogin,
        handleHandover,
        handleVerifyDeletePassword,
        handleDeleteProfile,
        handleOpenRename,
        handleRenameProfile,
    };
}
