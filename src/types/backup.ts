// src/types/backup.ts

export type { MnemonicLanguage } from './profile';

export interface BackupProbeDto {
    sourceKind: 'file' | 'folder';
    protectionMode: string;
    supportsPasswordRestore: boolean;
    supportsMnemonicRestore: boolean;
    blobCount: number;
    customStandardCount: number;
}

export interface LocalProfileCollisionDto {
    folderName: string;
    profileName: string;
    userId: string;
    localEpoch: number | null;
    localTxNonce: number | null;
    isLockedOrConflicted: boolean;
}

export interface ResolvedSyncTargetDto {
    writeUrl: string;
    readUrl: string;
    dropPub: string;
    registerUrl: string | null;
}

export interface MnemonicIdentityPreviewDto {
    userId: string;
    localCollision: LocalProfileCollisionDto | null;
}

export interface BackupInspectionDto {
    profileName: string;
    userId: string;
    epoch: number;
    txNonce: number;
    sealTimestamp: string;
    blobCount: number;
    customStandardCount: number;
    protectionMode: string;
    localCollision: LocalProfileCollisionDto | null;
}

export interface BackupSummaryDto {
    totalBlobs: number;
    changedBlobs: number;
    deletedBlobs: number;
    uploadBytes: number;
    timestamp: string;
    destinationPath: string;
    customStandardCount: number;
}

export interface ExportedBackupFileDto {
    containerJson: string;
    summary: BackupSummaryDto;
    exportedSealHash?: string | null;
}

export interface RestoreOutcomeDto {
    folderName: string;
    profileName: string;
    activeVoucherQueriesCount: number;
    restoredActiveVouchersCount?: number;
    restoredPendingConfirmationCount?: number;
    reconciledSpentCount: number;
    restoredStandardsCount: number;
    l2ReconciliationStatus:
        | 'no_servers'
        | 'no_anchored_vouchers'
        | 'offline'
        | 'reconciled'
        | string;
    seedOnly?: boolean;
}

export interface FrontendBackupSyncResult {
    uploadedTo: number;
    authorizedTargets: number;
    paddedBytes: number;
    timestamp?: string | null;
    errors: string[];
    retryAfterSecs?: number | null;
    skippedWifiOnly?: boolean;
}

export interface RemoteSealProbeDto {
    epoch: number;
    txNonce: number;
    requiresTakeoverConfirmation: boolean;
}

export interface SyncBackupProbeResultDto {
    status: 'found' | 'not_found' | 'unreachable';
    stagedPath: string | null;
    matchedKeyKind: 'stealth' | 'public' | 'grace' | 'slot_id' | 'own' | string | null;
    sourceUrl: string | null;
    inspection: BackupInspectionDto | null;
    userId: string;
    localCollision: LocalProfileCollisionDto | null;
    resolvedSyncTargets: ResolvedSyncTargetDto[];
    error: string | null;
    activeRemoteSeal?: boolean;
    remoteSealInfo?: RemoteSealProbeDto | null;
}

export interface RestoreProbeProgressDto {
    stage: 'connecting' | 'downloading_backup' | 'downloading_delta' | 'inspecting' | string;
    serverIndex: number;
    serverTotal: number;
    serverUrl: string;
    bytesDownloaded: number;
    totalBytes: number | null;
    resumed: boolean;
}

export interface FrontendRestoreReconcileResultDto {
    activeVoucherQueriesCount: number;
    reconciledSpentCount: number;
    l2ReconciliationStatus: 'no_servers' | 'no_anchored_vouchers' | 'offline' | 'reconciled' | string;
    pendingRestoreL2Reconciliation: boolean;
}
