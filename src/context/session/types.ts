import type { SessionAccessMode } from '../../services/authService';
import type { IntegrityReport } from '../../types';

export type SecurityLockdownKind = 'handover' | 'clone' | 'fork' | null;
export type AutoLogoutReason = 'inactivity' | 'background' | null;

export interface SecurityLockdownDetails {
    targetEpoch?: number;
    isSeedRecovery?: boolean;
    folderName?: string;
}

export interface ProtectActionOptions {
    requireFullAccess?: boolean;
}

export interface SessionContextType {
    protectAction: <T>(
        action: (password: string | null) => Promise<T>,
        options?: ProtectActionOptions,
    ) => Promise<T | void>;
    requireFullAccess: <T>(action: (masterPassword: string) => Promise<T>) => Promise<T | void>;
    elevateSession: (masterPassword: string) => Promise<void>;
    accessMode: SessionAccessMode;
    baseAccessMode: SessionAccessMode;
    dailyAuthMethod?: import('../../services/authService').DailyAuthMethod;
    hasCachedSession: boolean;
    isAuthenticated: boolean;
    profileName: string;
    displayProfileName?: string;
    userAvatarUrl?: string | null;
    folderName?: string;
    setProfileName: (name: string) => void;
    setFolderName?: (folder: string) => void;
    notifyLogin: (name?: string, folder?: string) => void;
    notifyLogout: (options?: { reason?: AutoLogoutReason }) => void;
    isForkLocked: boolean;
    lockdownKind: SecurityLockdownKind;
    lockdownDetails: SecurityLockdownDetails | null;
    triggerSecurityLockdown: (kind: SecurityLockdownKind, details?: SecurityLockdownDetails) => void;
    isRecoveryRequired: boolean;
    integrityReport: IntegrityReport | null;
    checkIntegrity: () => Promise<void>;
    clearLocks: () => void;
    lockSession: (options?: { showLockScreen?: boolean }) => Promise<void>;
    isScreenLocked?: boolean;
    sessionTimeoutSeconds?: number | null;
    autoLogoutSeconds?: number | null;
    autoLogoutOnHide?: boolean;
    autoLogoutNotice?: AutoLogoutReason;
    dismissAutoLogoutNotice?: () => void;
    clockDriftDetected?: boolean;
    forwardClockDriftDetected?: boolean;
    refreshSessionStatus?: () => Promise<void>;
}

export interface PendingModalRequest {
    id: number;
    mode: 'session' | 'stepUp';
    credentialKind: 'password' | 'pin' | 'biometric';
    resolve: (value: unknown) => void;
    reject: (reason: unknown) => void;
    action: (password: string | null) => Promise<unknown>;
    retriedExpired?: boolean;
}
