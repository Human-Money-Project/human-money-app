import { invoke } from "@tauri-apps/api/core";
import { ProfileInfo } from "../types";
import { withBackgroundLogoutSuppressed } from "../utils/backgroundLogoutGuard";
import { isBackendError } from "../utils/errorHelper";

export type SessionAccessMode = 'full' | 'dailyPay';
export type PinScope = 'dailyPay';
export type DailyAuthMethod = 'none' | 'pin' | 'biometric';

export interface BiometricPromptStrings {
    promptTitle?: string;
    promptSubtitle?: string;
    promptNegative?: string;
}

export interface ConfirmedMnemonicWord {
    index: number;
    word: string;
}

export interface SessionStatusDto {
    isUnlocked: boolean;
    hasCachedSession: boolean;
    accessMode: SessionAccessMode | 'locked';
    baseAccessMode: SessionAccessMode | 'locked';
    oneShotGrant?: string | null;
    clockDriftDetected?: boolean;
    forwardClockDriftDetected?: boolean;
}

export interface ProfilePinStatusDto {
    enabled: boolean;
    method?: DailyAuthMethod;
    biometricAvailable?: boolean;
    scope: PinScope | null;
    failedAttempts: number;
    maxAttempts: number;
    remainingAttempts: number;
    passwordCheckDue?: boolean;
}

/**
 * Single source of truth for localized Android BiometricPrompt strings.
 */
export function buildBiometricPromptStrings(
    t: (key: string) => string,
): BiometricPromptStrings {
    return {
        promptTitle: t('auth.biometricPromptTitle'),
        promptSubtitle: t('auth.biometricPromptSubtitle'),
        promptNegative: t('common.cancel'),
    };
}

/**
 * Single source of truth for biometric errors that require switching back to
 * the profile password (system change, strike lockout, or hardware unavailable).
 */
export function isBiometricFatalFallbackError(err: unknown): boolean {
    if (!isBackendError(err)) return false;
    return (
        err.code === 'error.auth.biometricInvalidated' ||
        err.code === 'error.auth.biometricWipedLockout' ||
        err.code === 'error.auth.biometricUnavailable'
    );
}

export interface LoginArgs {
    folderName: string;
    password?: string;
    cleanupOnLogin?: boolean;
    localInstanceId?: string;
}

export interface PinLoginArgs {
    folderName: string;
    pin: string;
    cleanupOnLogin?: boolean;
    localInstanceId?: string;
}

export interface HandoverArgs {
    folderName: string;
    password?: string;
    targetInstanceId: string;
    allowFromLock?: boolean;
}

export interface ChangePasswordResultDto {
    sessionStatus: SessionStatusDto;
    pinWasReset: boolean;
}

export const authService = {
    listProfiles: async () => {
        return await invoke<ProfileInfo[]>("list_profiles");
    },

    login: async (args: LoginArgs) => {
        return await invoke<void>("login", {
            folderName: args.folderName,
            password: args.password,
            cleanupOnLogin: args.cleanupOnLogin,
            localInstanceId: args.localInstanceId
        });
    },

    getLocalInstanceId: async () => {
        return await invoke<string>("get_local_instance_id");
    },

    handoverToThisDevice: async (args: HandoverArgs) => {
        return await invoke<void>("handover_to_this_device", {
            folderName: args.folderName,
            password: args.password,
            localInstanceId: args.targetInstanceId,
            allowFromLock: args.allowFromLock ?? false
        });
    },

    verifyProfilePassword: async (args: { folderName: string; password?: string }) => {
        return await invoke<string>("verify_profile_password", {
            folderName: args.folderName,
            password: args.password
        });
    },

    deleteProfile: async (args: { folderName: string; password: string }) => {
        return await invoke<void>("delete_profile", {
            folderName: args.folderName,
            password: args.password
        });
    },

    renameProfile: async (args: { folderName: string; newName: string }): Promise<ProfileInfo> => {
        return await invoke<ProfileInfo>("rename_profile", {
            folderName: args.folderName,
            newName: args.newName
        });
    },

    refreshSessionActivity: async (): Promise<boolean> => {
        return await invoke<boolean>("refresh_session_activity");
    },

    getSessionStatus: async (): Promise<SessionStatusDto> => {
        return await invoke<SessionStatusDto>("get_session_status");
    },

    unlockSession: async (password: string): Promise<SessionStatusDto> => {
        return await invoke<SessionStatusDto>("unlock_session", { password });
    },

    unlockSessionWithPin: async (
        pin: string,
        folderName?: string
    ): Promise<SessionStatusDto> => {
        return await invoke<SessionStatusDto>("unlock_session_with_pin", {
            pin,
            folderName: folderName ?? null,
        });
    },

    lockSession: async () => {
        return await invoke<void>("lock_session");
    },

    getProfilePinStatus: async (folderName?: string): Promise<ProfilePinStatusDto> => {
        return await invoke<ProfilePinStatusDto>("get_profile_pin_status", {
            folderName: folderName || undefined,
        });
    },

    enableProfilePin: async (
        masterPassword: string,
        pin: string,
        scope: PinScope,
        folderName?: string
    ): Promise<ProfilePinStatusDto> => {
        return await invoke<ProfilePinStatusDto>("enable_profile_pin", {
            masterPassword,
            pin,
            scope,
            folderName: folderName ?? null,
        });
    },

    disableProfilePin: async (masterPassword: string, folderName?: string): Promise<void> => {
        return await invoke<void>("disable_profile_pin", {
            masterPassword,
            folderName: folderName ?? null,
        });
    },

    loginWithPin: async (args: PinLoginArgs): Promise<SessionAccessMode> => {
        return await invoke<SessionAccessMode>("login_with_pin", {
            folderName: args.folderName,
            pin: args.pin,
            cleanupOnLogin: args.cleanupOnLogin ?? true,
            localInstanceId: args.localInstanceId,
        });
    },

    enableProfileBiometric: async (
        masterPassword: string,
        folderName?: string,
        prompt?: BiometricPromptStrings
    ): Promise<ProfilePinStatusDto> => {
        return await withBackgroundLogoutSuppressed(() =>
            invoke<ProfilePinStatusDto>("enable_profile_biometric", {
                masterPassword,
                folderName: folderName ?? null,
                promptTitle: prompt?.promptTitle ?? null,
                promptSubtitle: prompt?.promptSubtitle ?? null,
                promptNegative: prompt?.promptNegative ?? null,
            })
        );
    },

    disableProfileBiometric: async (
        masterPassword: string,
        folderName?: string
    ): Promise<SessionStatusDto> => {
        return await invoke<SessionStatusDto>("disable_profile_biometric", {
            masterPassword,
            folderName: folderName ?? null,
        });
    },

    loginWithBiometric: async (
        args: {
            folderName: string;
            cleanupOnLogin?: boolean;
            localInstanceId?: string;
        } & BiometricPromptStrings
    ): Promise<SessionAccessMode> => {
        return await withBackgroundLogoutSuppressed(() =>
            invoke<SessionAccessMode>("login_with_biometric", {
                folderName: args.folderName,
                cleanupOnLogin: args.cleanupOnLogin ?? true,
                localInstanceId: args.localInstanceId,
                promptTitle: args.promptTitle ?? null,
                promptSubtitle: args.promptSubtitle ?? null,
                promptNegative: args.promptNegative ?? null,
            })
        );
    },

    unlockSessionWithBiometric: async (
        folderName?: string,
        prompt?: BiometricPromptStrings
    ): Promise<SessionStatusDto> => {
        return await withBackgroundLogoutSuppressed(() =>
            invoke<SessionStatusDto>("unlock_session_with_biometric", {
                folderName: folderName ?? null,
                promptTitle: prompt?.promptTitle ?? null,
                promptSubtitle: prompt?.promptSubtitle ?? null,
                promptNegative: prompt?.promptNegative ?? null,
            })
        );
    },

    purgeRetainedMnemonic: async (
        masterPassword: string,
        confirmedWords: ConfirmedMnemonicWord[]
    ): Promise<boolean> => {
        return await invoke<boolean>("purge_retained_mnemonic", {
            masterPassword,
            confirmedWords,
        });
    },

    elevateSessionWithPassword: async (masterPassword: string): Promise<SessionStatusDto> => {
        return await invoke<SessionStatusDto>("elevate_session_with_password", {
            masterPassword,
        });
    },

    confirmForwardClockAdvance: async (password?: string): Promise<SessionStatusDto> => {
        return await invoke<SessionStatusDto>("confirm_forward_clock_advance", {
            password: password ?? null,
        });
    },

    changeProfilePassword: async (
        oldPassword: string,
        newPassword: string,
        folderName?: string
    ): Promise<ChangePasswordResultDto> => {
        return await invoke<ChangePasswordResultDto>("change_profile_password", {
            oldPassword,
            newPassword,
            folderName: folderName ?? null,
        });
    },
};

