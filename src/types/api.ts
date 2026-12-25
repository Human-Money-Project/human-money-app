// src/types/api.ts

import { PendingReceiveCommit, ReceiveSuccessPayload, IntentDispatchObservation } from './transaction';
import { VoucherDetails } from './voucher';
import { FrontendPostDepositResult, FrontendSyncDescriptor, StoredPublicSync } from './market';
import type { HelpTopicId } from '../help/helpTopics';

export type PrivacyDefault = 'ask' | 'stealth' | 'public';

export type UiMode = 'simple' | 'expert';

export type SettingsSection =
    | 'sync'
    | 'backup'
    | 'reach'
    | 'network'
    | 'profile'
    | 'standards'
    | 'security'
    | 'access'
    | 'connection'
    | 'advanced';

export interface LockServerItemDto {
    writeUrl: string;
    readUrl: string;
    adminPub: string;
    lockPub: string;
    source: 'own' | 'circle' | 'public' | 'cache' | string;
    status: 'ok' | 'cached_offline' | 'unreachable' | 'no_lock' | 'unverified' | 'retention_too_short' | string;
    trusted: boolean;
    allowPowTickets: boolean;
    maxRetentionQuarter: number;
    probedAtSecs: number;
    error?: string | null;
    isStarterSync?: boolean;
}

export interface LockProtectionOverviewDto {
    status: 'ready' | 'degraded' | 'none' | 'syncing' | string;
    readyTrustedCount: number;
    servers: LockServerItemDto[];
    hasOfflineCachedAnchor: boolean;
    unresolvedIntentsCount: number;
    pendingRestoreReconciliation: boolean;
    expectedLockPub?: string | null;
    expectedSource: 'live' | 'cached' | 'none' | string;
}

export interface GuarantorServerTrustDto {
    writeUrl: string;
    adminPub: string;
    lockPub: string;
    trusted: boolean;
    delegationVerified: boolean;
    isBanned: boolean;
    isCreatorOwnServer: boolean;
}

export interface GuarantorAnchorCheckDto {
    required: boolean;
    passed: boolean;
    hasLayer2Anchor: boolean;
    retentionOk?: boolean | null;
    offenderCheckUnverified: boolean;
    server?: GuarantorServerTrustDto | null;
    issues: string[];
}

export interface AnchorLifecycleDto {
    anchorId: string;
    unhealthyServers: string[];
    revokedServers: string[];
    lastCheckedSecs: number;
    lastError?: string | null;
}

export interface L2LifecycleStatusDto {
    lastTickSecs: number;
    trackedAnchorsCount: number;
    guarantorRolesCount: number;
    serverOffendersCount: number;
    anchors: AnchorLifecycleDto[];
}

export interface ClaimBundleDto {
    bundleData: number[];
    bundleId: string;
    guarantorId: string;
    claimedAmount: string;
    postDeposit?: FrontendPostDepositResult | null;
    postDepositError?: string | null;
}

export interface UiPreferences {
    uiMode: UiMode;
    lastUsedDirectory?: string | null;
    balanceViewMode: 'spendable' | 'net';
    marketShowUnknown: boolean;
    maxStoredCards: number;
    marketSendCardOnPayment: boolean;
    marketSyncEnabled: boolean;
    shareMinLevel: number;
    marketPollWifiOnly: boolean;
    wotShareViaSync: boolean;
    postAcceptFromContacts: boolean;
    mediaAutoLoadMaxHops: number;
    postPaymentIntakePolicy?: 'standard' | 'strict' | string;
    mutedMarketDids?: string[];
    expiryWarningDays?: number;
    expiryWarningSnoozeDays?: number;
    expiryWarningSnoozedUntilUnix?: number | null;
}

export interface SecurityPolicy {
    sessionTimeoutSeconds: number;
    autoLogoutSeconds?: number;
    autoLogoutOnHide?: boolean;
    privacyDefault: PrivacyDefault;
    devModeUnlocked: boolean;
    autoBackupEnabled: boolean;
    syncBackupEnabled: boolean;
    backupSyncFolder?: string | null;
    backupProtectionMode?: string | null;
    lockTrustByAdminPub?: Record<string, boolean>;
    marketSelectedSyncs: FrontendSyncDescriptor[];
    publicSyncs: StoredPublicSync[];
    syncPriorityUrls?: string[];
    disabledSyncUrls?: string[];
}

export type WalletSyncAlertKind =
    | 'stale_local_backup'
    | 'fork_detected'
    | 'server_rollback'
    | 'unexpected_data_loss';

export interface WalletSyncAlert {
    kind: WalletSyncAlertKind | string;
    mirrorWriteUrl: string;
    remoteEpoch?: number | null;
    remoteTxNonce?: number | null;
    localEpoch: number;
    localTxNonce: number;
    detectedAt: string;
    hasSignedAckProof: boolean;
}

export interface FrontendLifecycleStateDto {
    pendingRestoreL2Reconciliation: boolean;
    backupDirty: boolean;
    lastBackupAt?: string | null;
    lastSyncBackupAt?: string | null;
    walletSyncAlert?: WalletSyncAlert | null;
}

export interface AppConfigDto {
    uiPreferences: UiPreferences;
    securityPolicy: SecurityPolicy;
    lifecycle: FrontendLifecycleStateDto;
}

export interface UiPreferencesPatch {
    uiMode?: UiMode;
    lastUsedDirectory?: string | null;
    balanceViewMode?: 'spendable' | 'net';
    marketShowUnknown?: boolean;
    maxStoredCards?: number;
    marketSendCardOnPayment?: boolean;
    marketSyncEnabled?: boolean;
    shareMinLevel?: number;
    marketPollWifiOnly?: boolean;
    wotShareViaSync?: boolean;
    postAcceptFromContacts?: boolean;
    mediaAutoLoadMaxHops?: number;
    postPaymentIntakePolicy?: 'standard' | 'strict' | string;
    mutedMarketDids?: string[];
    expiryWarningDays?: number;
    expiryWarningSnoozeDays?: number;
    expiryWarningSnoozedUntilUnix?: number | null;
}

export interface SecurityPolicyPatch {
    sessionTimeoutSeconds?: number;
    autoLogoutSeconds?: number;
    autoLogoutOnHide?: boolean;
    privacyDefault?: PrivacyDefault;
    devModeUnlocked?: boolean;
    autoBackupEnabled?: boolean;
    syncBackupEnabled?: boolean;
    backupSyncFolder?: string | null;
    backupProtectionMode?: string | null;
}

export type ReachPresetId = 'near' | 'medium' | 'far';

export interface ReachPresetDto {
    ownListMaxHops: number;
    cardMaxHops: number;
    cardPublished?: boolean;
    shareMinLevel: number;
    mediaAutoLoadMaxHops: number;
    wotShareViaSync: boolean;
}

export interface StorageUsageDto {
    sealedBytes: number;
    sealedFileCount: number;
    deviceStateBytes: number;
    cacheBytes: number;
    cacheFileCount: number;
}

export type AutoBackupStatus =
    | 'ok'
    | 'pending'
    | 'error'
    | 'warning'
    | 'disconnected'
    | 'notConfigured'
    | 'synced'
    | 'folderDisconnected'
    | 'outdated'
    | 'manualOnly'
    | 'locked';

export type BackupMode = 'onlinePostbox' | 'localFolder' | 'manualOnly' | 'none';

export interface FrontendAutoBackupStatusDto {
    status: AutoBackupStatus;
    backupMode?: BackupMode;
    hasUnsavedChanges?: boolean;
    lastBackupAt?: string | null;
    backupDirty: boolean;
    criticalBackupPending?: boolean;
    syncFolder?: string | null;
    changedBlobs?: number | null;
    syncBackupEnabled: boolean;
    lastSyncBackupAt?: string | null;
    hasAuthorizedSyncBackupTarget: boolean;
    lastSyncErrorCode?: string | null;
}

export type IntegrityReport =
    | { type: "valid" }
    | { type: "missingItems", items: string[] }
    | { type: "manipulatedItems", items: string[] }
    | { type: "unknownItems", items: string[] }
    | { type: "integrityOutdated" }
    | { type: "invalidSignature" }
    | { type: "missingIntegrityRecord" };

export type AppState =
    | { view: "loading" }
    | { view: "needs_profile" }
    | { view: "needs_login"; notice?: string }
    | { view: "logged_in" }
    | {
          view: "restore_backup";
          previousView?: AppState;
          initialPayload?: string;
          initialBackupPath?: string;
          initialMethod?: 'social' | 'words_or_sheet' | 'file_or_folder';
      }
    | { view: "needs_recovery"; initialPayload?: string }
    | { view: "settings"; initialSection?: SettingsSection }
    | { view: "support" }
    | { view: "bug_report" }
    | { view: "create_voucher"; previousView?: AppState }
    | { view: "voucher_details"; voucherId: string; previousView?: AppState }
    | {
          view: "send_vouchers";
          initialRecipientId?: string;
          initialVoucherId?: string;
          initialNote?: string;
          initialPaymentUri?: string;
          initialRecipientGeo?: string[];
          initialEphemeralWotList?: string;
          initialPaymentRequestMsgId?: string;
      }
    | { view: "receive_bundle"; droppedFile?: { name: string; bytes: number[]; launchItem?: string } }
    | { view: "transaction_history"; initialExpandedId?: string; initialTab?: 'payments' | 'events' }
    | { view: "transfer_success"; bundleData: number[]; recipientId: string; summary: string; l2Dispatch?: IntentDispatchObservation[]; sourceCount?: number; skippedL2PastRetention?: boolean; bundleId?: string; depositedTo?: number; recipientDepositedTo?: number; depositError?: string; deliveryStatus?: string }
    | { view: "receive_success"; payload: ReceiveSuccessPayload; pendingCommit?: PendingReceiveCommit; launchItem?: string }
    | { view: "address_book"; initialSearchQuery?: string; initialOpenAddModal?: boolean; initialContactPayload?: string; initialViewContactDid?: string; previousView?: AppState }
    | { view: "sign_request"; voucherData: VoucherDetails; requestMsgId?: string; senderDid?: string; anchorManifestJson?: string; anchorDelegationsJson?: string }
    | { view: "conflict_details"; proofId: string; previousView?: AppState }
    | { view: "conflict_list" }
    | { view: "wallet"; initialStatusFilter?: string; initialStandardFilter?: string; initialFilter?: 'all' | 'received' | 'own' | 'expiringSoon'; initialExpiringDays?: number }
    | { view: "marketplace"; selectedDid?: string; initialTab?: 'board' | 'people' | 'mine'; initialOpenEditor?: boolean }
    | { view: "network_atlas"; initialTargetKey?: string; previousView?: AppState }
    | { view: "messages"; initialThreadId?: string; initialFilterAdId?: string }
    | { view: "help_center"; topic?: HelpTopicId; previousView?: AppState };
