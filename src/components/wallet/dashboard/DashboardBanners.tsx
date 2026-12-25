// src/components/wallet/dashboard/DashboardBanners.tsx
import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import {
    ArrowUpRight,
    ShieldAlert,
    Clock,
    AlertCircle,
    FileSignature,
    UserCheck,
    X,
    RefreshCw,
    Brain,
    ChevronDown,
    ChevronUp,
    ShieldCheck,
    RotateCcw,
} from 'lucide-react';
import { Button } from '../../ui/Button';
import { Card } from '../../ui/Card';
import { Advanced } from '../../ui/Advanced';
import { TrustBadge } from '../../ui/TrustBadge';
import { ToleranceConfirmationModal } from '../../transfer/receive/ToleranceConfirmationModal';
import { recoveryService } from '../../../services/recoveryService';
import { useOptionalSession } from '../../../context/SessionContext';
import { formatAmount, formatUtcCalendarDate } from '../../../utils/format';
import { VOUCHER_EXPIRING_SOON_DAYS } from '../../../utils/walletEvents';
import { evaluateWalletSyncAlert } from '../../../utils/walletSyncAlert';
import type { useNavigation } from '../../../context/NavigationContext';
import type {
    FrontendAutoBackupStatusDto,
    FrontendPendingNonContactPayment,
    FrontendPendingSignRequest,
    FrontendPendingTolerancePayment,
    FrontendPendingWotHandshake,
    FrontendUnsupportedPostItem,
    IntegrityReport,
    RecoveryProtectionStatusDto,
    WalletSyncAlert,
} from '../../../types';

type NavigateFn = ReturnType<typeof useNavigation>['navigate'];

interface DashboardBannersProps {
    incompleteCount?: number;
    firstIncompleteVoucherId?: string | null;
    quarantinedCount: number;
    expiringSoonCount: number;
    expiryWarningDays?: number;
    expiringSoonDismissed?: boolean;
    onDismissExpiringSoon?: () => void;
    pendingSignRequests: FrontendPendingSignRequest[];
    pendingWotHandshakes: FrontendPendingWotHandshake[];
    pendingTolerancePayments?: FrontendPendingTolerancePayment[];
    pendingNonContactPayments?: FrontendPendingNonContactPayment[];
    unsupportedMessages?: FrontendUnsupportedPostItem[];
    isOpeningSignRequest: string | null;
    integrityReport: IntegrityReport | null;
    protectionStatus: RecoveryProtectionStatusDto | null;
    hasProtectionRisk: boolean;
    hasAnyVouchers?: boolean;
    backupStatus?: FrontendAutoBackupStatusDto | null;
    isBackupOutdated: boolean;
    soleDeprecatingSunsetAt?: number | null;
    rehearsalSnoozed: boolean;
    resolveIdentity: (did?: string | null, providedName?: string | null) => string;
    onNavigate: NavigateFn;
    onOpenSignRequest: (req: FrontendPendingSignRequest) => void;
    onDismissSignRequest: (msgId: string) => void;
    onConfirmTolerancePayment?: (msgId: string) => Promise<boolean>;
    onRejectDelayedTolerancePayment?: (msgId: string) => Promise<boolean>;
    onDismissTolerancePayment?: (msgId: string) => void;
    onAcceptNonContactPayment?: (msgId: string, senderDid: string, saveAsContact: boolean) => Promise<boolean>;
    onDismissNonContactPayment?: (msgId: string, senderDid: string, muteSender: boolean) => Promise<boolean>;
    onReturnNonContactPayment?: (msgId: string, senderDid: string) => Promise<boolean>;
    onDismissUnsupportedPost?: (msgId: string) => void;
    onOpenIntegrityModal: () => void;
    onSnoozeRehearsal: () => void;
    onOpenRehearsalModal: () => void;
    walletSyncAlert?: WalletSyncAlert | null;
    isReconcilingSyncAlert?: boolean;
    onReconcileL2?: () => void;
    onDismissSyncAlert?: () => void;
}

export function DashboardBanners({
    incompleteCount = 0,
    firstIncompleteVoucherId = null,
    quarantinedCount,
    expiringSoonCount,
    expiryWarningDays = VOUCHER_EXPIRING_SOON_DAYS,
    expiringSoonDismissed = false,
    onDismissExpiringSoon,
    pendingSignRequests,
    pendingWotHandshakes,
    pendingTolerancePayments = [],
    pendingNonContactPayments = [],
    unsupportedMessages = [],
    isOpeningSignRequest,
    integrityReport,
    protectionStatus,
    hasProtectionRisk,
    hasAnyVouchers = true,
    backupStatus = null,
    isBackupOutdated,
    soleDeprecatingSunsetAt = null,
    rehearsalSnoozed,
    resolveIdentity,
    onNavigate,
    onOpenSignRequest,
    onDismissSignRequest,
    onConfirmTolerancePayment,
    onRejectDelayedTolerancePayment,
    onDismissTolerancePayment,
    onAcceptNonContactPayment,
    onDismissNonContactPayment,
    onReturnNonContactPayment,
    onDismissUnsupportedPost,
    onOpenIntegrityModal,
    onSnoozeRehearsal,
    onOpenRehearsalModal,
    walletSyncAlert,
    isReconcilingSyncAlert = false,
    onReconcileL2,
    onDismissSyncAlert,
}: DashboardBannersProps) {
    const { t } = useTranslation();
    const session = useOptionalSession();
    const [activeToleranceItem, setActiveToleranceItem] =
        useState<FrontendPendingTolerancePayment | null>(null);
    const [toleranceConfirmText, setToleranceConfirmText] = useState('');
    const [isConfirmingTolerance, setIsConfirmingTolerance] = useState(false);
    const [showAllSignRequests, setShowAllSignRequests] = useState(false);
    const [busyNonContactId, setBusyNonContactId] = useState<string | null>(null);
    const [saveAsContactByMsg, setSaveAsContactByMsg] = useState<Record<string, boolean>>({});
    const [muteSenderByMsg, setMuteSenderByMsg] = useState<Record<string, boolean>>({});

    const getIntegrityDetails = (report: IntegrityReport) => {
        switch (report.type) {
            case 'integrityOutdated':
                return {
                    title: t('dashboard.warningOutdatedTitle', 'Veralteter Profil-Stand erkannt'),
                    desc: t(
                        'dashboard.warningOutdatedDesc',
                        'Dein lokaler Datenstand passt nicht mehr zum gesicherten Profil-Siegel. Ohne Reparatur können Zahlungen fehlschlagen.',
                    ),
                };
            case 'manipulatedItems':
            case 'missingItems':
                return {
                    title: t(
                        'dashboard.warningConflictTitle',
                        'Gutschein-Konflikt oder Datenabweichung erkannt',
                    ),
                    desc: t(
                        'dashboard.warningConflictDesc',
                        'Gutscheindaten weichen vom kryptographischen Nachweis ab. Repariere dein Profil jetzt, um Datenverlust zu vermeiden.',
                    ),
                };
            case 'invalidSignature':
                return {
                    title: t('dashboard.warningInvalidSigTitle', 'Ungültige Profil-Signatur erkannt'),
                    desc: t(
                        'dashboard.warningInvalidSigDesc',
                        'Die Signatur deines Profil-Zustands stimmt nicht überein. Zahlungen sind bis zur Reparatur gesperrt.',
                    ),
                };
            case 'unknownItems':
            case 'missingIntegrityRecord':
            default:
                return {
                    title: t('dashboard.warningSealTitle', 'Profil-Integrität muss aktualisiert werden'),
                    desc: t(
                        'dashboard.warningSealDesc',
                        'Für dein Profil liegt noch kein aktuelles Siegel vor. Aktualisiere es jetzt, um dein Profil zu schützen.',
                    ),
                };
        }
    };

    const syncAlertLocalState = walletSyncAlert
        ? `E${walletSyncAlert.localEpoch}/#${walletSyncAlert.localTxNonce}`
        : '';
    const syncAlertRemoteState =
        walletSyncAlert &&
        walletSyncAlert.remoteEpoch != null &&
        walletSyncAlert.remoteTxNonce != null
            ? `E${walletSyncAlert.remoteEpoch}/#${walletSyncAlert.remoteTxNonce}`
            : '—';
    const isCriticalSyncAlert =
        walletSyncAlert?.kind === 'stale_local_backup' ||
        walletSyncAlert?.kind === 'fork_detected';
    const syncAlertEval = evaluateWalletSyncAlert(
        walletSyncAlert ? { pendingRestoreL2Reconciliation: false, backupDirty: false, walletSyncAlert } : null,
        t,
    );

    return (
        <div className="space-y-3">
            {walletSyncAlert && (
                <div
                    data-testid="wallet-sync-alert-banner"
                    className={`rounded-2xl border p-4 shadow-sm ${
                        isCriticalSyncAlert
                            ? 'bg-rose-50 border-rose-200 text-rose-950'
                            : 'bg-amber-50 border-amber-200 text-amber-950'
                    }`}
                >
                    <div className="flex items-start gap-3">
                        <div
                            className={`mt-0.5 rounded-xl p-2 shrink-0 ${
                                isCriticalSyncAlert
                                    ? 'bg-rose-100 text-rose-700'
                                    : 'bg-amber-100 text-amber-700'
                            }`}
                        >
                            {isCriticalSyncAlert ? (
                                <ShieldAlert size={18} />
                            ) : (
                                <AlertCircle size={18} />
                            )}
                        </div>
                        <div className="min-w-0 flex-1 space-y-1.5">
                            <div className="flex items-start justify-between gap-2">
                                <h3 className="text-sm font-bold">
                                    {walletSyncAlert.kind === 'stale_local_backup'
                                        ? t(
                                              'dashboard.syncAlertStaleTitle',
                                              'Veralteter Profilstand erkannt',
                                          )
                                        : walletSyncAlert.kind === 'fork_detected'
                                          ? t(
                                                'dashboard.syncAlertForkTitle',
                                                'Abweichender Synchronisationsstand erkannt',
                                            )
                                          : walletSyncAlert.kind === 'server_rollback'
                                            ? t(
                                                  'dashboard.syncAlertRollbackTitle',
                                                  'Zurückgesetzter Online-Postfach erkannt',
                                              )
                                            : t(
                                                  'dashboard.syncAlertDataLossTitle',
                                                  'Unerwarteter Datenverlust auf dem Online-Postfach',
                                              )}
                                </h3>
                                {!isCriticalSyncAlert && onDismissSyncAlert && (
                                    <button
                                        type="button"
                                        onClick={onDismissSyncAlert}
                                        className="rounded-lg p-1 text-amber-700 hover:bg-amber-100 transition-colors"
                                        aria-label={t('dashboard.syncAlertDismiss', 'Bestätigen')}
                                    >
                                        <X size={16} />
                                    </button>
                                )}
                            </div>
                            <p className="text-xs leading-relaxed opacity-90">
                                {walletSyncAlert.kind === 'stale_local_backup'
                                    ? t('dashboard.syncAlertStaleDesc', {
                                          url: walletSyncAlert.mirrorWriteUrl,
                                      })
                                    : walletSyncAlert.kind === 'fork_detected'
                                      ? syncAlertEval.description
                                      : walletSyncAlert.kind === 'server_rollback'
                                        ? t('dashboard.syncAlertRollbackDesc', {
                                              url: walletSyncAlert.mirrorWriteUrl,
                                          })
                                        : t('dashboard.syncAlertDataLossDesc', {
                                              url: walletSyncAlert.mirrorWriteUrl,
                                          })}
                            </p>
                            <Advanced>
                                <p className="text-[11px] font-mono opacity-80">
                                    {t('dashboard.syncAlertTechnicalState', {
                                        localState: syncAlertLocalState,
                                        remoteState: syncAlertRemoteState,
                                        defaultValue: 'Lokal: {{localState}} · Remote: {{remoteState}}',
                                    })}
                                </p>
                            </Advanced>
                            {walletSyncAlert.hasSignedAckProof &&
                                (walletSyncAlert.kind === 'server_rollback' ||
                                    walletSyncAlert.kind === 'unexpected_data_loss') && (
                                    <p className="text-[11px] font-medium opacity-80">
                                        {t(
                                            'dashboard.syncAlertAckProof',
                                            'Signierte Empfangsbestätigung des Online-Postfachs liegt als Nachweis vor.',
                                        )}
                                    </p>
                                )}
                            <div className="flex flex-wrap items-center gap-2 pt-1">
                                {isCriticalSyncAlert ? (
                                    <>
                                        {onReconcileL2 && !syncAlertEval.isForkDetected && (
                                            <button
                                                type="button"
                                                onClick={onReconcileL2}
                                                disabled={isReconcilingSyncAlert}
                                                className="inline-flex items-center gap-1.5 rounded-xl bg-rose-700 px-3 py-1.5 text-xs font-semibold text-white hover:bg-rose-800 disabled:opacity-60 transition-colors"
                                            >
                                                <RefreshCw
                                                    size={13}
                                                    className={
                                                        isReconcilingSyncAlert ? 'animate-spin' : ''
                                                    }
                                                />
                                                {t(
                                                    'dashboard.syncAlertReconcileBtn',
                                                    'Gutscheine jetzt abgleichen',
                                                )}
                                            </button>
                                        )}
                                        <button
                                            type="button"
                                            onClick={() =>
                                                onNavigate({
                                                    view: 'settings',
                                                    initialSection: 'backup',
                                                })
                                            }
                                            className="inline-flex items-center gap-1.5 rounded-xl border border-rose-300 bg-white px-3 py-1.5 text-xs font-semibold text-rose-900 hover:bg-rose-100/70 transition-colors"
                                        >
                                            {t(
                                                'dashboard.syncAlertOpenBackup',
                                                'Sicherung öffnen',
                                            )}
                                            <ArrowUpRight size={13} />
                                        </button>
                                    </>
                                ) : (
                                    <>
                                        <button
                                            type="button"
                                            onClick={() =>
                                                onNavigate({
                                                    view: 'settings',
                                                    initialSection: 'sync',
                                                })
                                            }
                                            className="inline-flex items-center gap-1.5 rounded-xl bg-amber-700 px-3 py-1.5 text-xs font-semibold text-white hover:bg-amber-800 transition-colors"
                                        >
                                            {t(
                                                'dashboard.syncAlertOpenSync',
                                                'Online-Postfächer prüfen',
                                            )}
                                            <ArrowUpRight size={13} />
                                        </button>
                                        {onDismissSyncAlert && (
                                            <button
                                                type="button"
                                                onClick={onDismissSyncAlert}
                                                className="inline-flex items-center gap-1.5 rounded-xl border border-amber-300 bg-white px-3 py-1.5 text-xs font-semibold text-amber-900 hover:bg-amber-100/70 transition-colors"
                                            >
                                                {t(
                                                    'dashboard.syncAlertDismiss',
                                                    'Hinweis ausblenden',
                                                )}
                                            </button>
                                        )}
                                    </>
                                )}
                            </div>
                        </div>
                    </div>
                </div>
            )}
            {incompleteCount > 0 && (
                <Card
                    variant="accent"
                    className="py-3 px-4 flex flex-col sm:flex-row sm:items-center justify-between gap-3 border-l-4 border-l-theme-accent cursor-pointer"
                    hover
                    onClick={() =>
                        onNavigate(
                            incompleteCount === 1 && firstIncompleteVoucherId
                                ? {
                                      view: 'voucher_details',
                                      voucherId: firstIncompleteVoucherId,
                                      previousView: { view: 'logged_in' },
                                  }
                                : { view: 'wallet', initialStatusFilter: 'incomplete' },
                        )
                    }
                    data-testid="incomplete-drafts-resume-banner"
                >
                    <div className="flex items-center gap-3 min-w-0">
                        <div className="p-2 rounded-xl bg-theme-accent text-white shrink-0">
                            <Clock size={20} />
                        </div>
                        <div className="min-w-0">
                            <p className="font-black text-theme-secondary uppercase tracking-wider text-[10px]">
                                {t('auth.actionRequired')}
                            </p>
                            <p className="text-sm font-bold text-theme-primary truncate">
                                {incompleteCount === 1
                                    ? t('dashboard.needSignaturesSingle', { count: 1 })
                                    : t('dashboard.needSignatures', { count: incompleteCount })}
                            </p>
                        </div>
                    </div>
                    <Button variant="primary" size="xs" className="rounded-full px-4 shrink-0 self-end sm:self-center">
                        {t('common.resume')}
                    </Button>
                </Card>
            )}
            {pendingSignRequests.length > 1 && (
                <Card
                    variant="glass"
                    className="py-3 px-4 border-l-4 border-l-teal-500 bg-teal-50/40 space-y-2.5"
                    data-testid="pending-sign-requests-group-card"
                >
                    <div className="flex flex-col lg:flex-row lg:items-center justify-between gap-2">
                        <div className="flex items-center gap-3 min-w-0">
                            <div className="p-2 rounded-xl bg-teal-500 text-white shrink-0">
                                <FileSignature size={20} />
                            </div>
                            <div className="min-w-0">
                                <p className="font-bold text-sm text-theme-secondary">
                                    {t('dashboard.pendingSignRequestsGroupTitle', {
                                        count: pendingSignRequests.length,
                                        defaultValue: '{{count}} offene Bürgschafts-Anfragen',
                                    })}
                                </p>
                                <p className="text-xs text-theme-light leading-snug">
                                    {t('dashboard.pendingSignRequestDesc')}
                                </p>
                            </div>
                        </div>
                        <Button
                            type="button"
                            variant="outline"
                            size="xs"
                            onClick={() => setShowAllSignRequests((prev) => !prev)}
                            data-testid="toggle-sign-requests-group-button"
                            className="shrink-0 self-end lg:self-center gap-1"
                        >
                            {showAllSignRequests ? <ChevronUp size={14} /> : <ChevronDown size={14} />}
                            <span>
                                {showAllSignRequests
                                    ? t('common.showLess', 'Weniger anzeigen')
                                    : t('dashboard.showAllSignRequests', 'Anfragen ansehen')}
                            </span>
                        </Button>
                    </div>
                </Card>
            )}
            {(pendingSignRequests.length === 1 || showAllSignRequests) &&
                pendingSignRequests.map((req) => {
                    const senderName = resolveIdentity(req.senderDid, req.senderName);
                    const isOpening = isOpeningSignRequest === req.msgId;
                    return (
                        <Card
                            key={req.msgId}
                            variant="glass"
                            className="py-3 px-4 flex flex-col lg:flex-row lg:items-center justify-between gap-3 border-l-4 border-l-teal-500 bg-teal-50/40"
                            data-testid="pending-sign-request-card"
                        >
                            <div className="flex items-center gap-3 min-w-0">
                                <div className="p-2 rounded-xl bg-teal-500 text-white shrink-0">
                                    <FileSignature size={20} />
                                </div>
                                <div className="min-w-0">
                                    <p className="font-bold text-sm text-theme-secondary leading-snug">
                                        {t('dashboard.pendingSignRequestTitle', { name: senderName })}
                                    </p>
                                    <p className="text-xs text-theme-light leading-snug">
                                        {t('dashboard.pendingSignRequestDesc')}
                                    </p>
                                </div>
                            </div>
                            <div className="flex flex-wrap items-center justify-end gap-2 self-end lg:self-center">
                                <Button
                                    variant="outline"
                                    size="xs"
                                    disabled={isOpening}
                                    onClick={() => onDismissSignRequest(req.msgId)}
                                    data-testid="dismiss-sign-request-button"
                                    className="text-theme-light hover:text-rose-600 gap-1"
                                >
                                    <X size={12} />
                                    <span>{t('common.dismiss', 'Verwerfen')}</span>
                                </Button>
                                <Button
                                    variant="primary"
                                    size="xs"
                                    disabled={isOpening}
                                    onClick={() => onOpenSignRequest(req)}
                                    data-testid="open-sign-request-button"
                                    className="gap-1 bg-teal-600 hover:bg-teal-700 text-white"
                                >
                                    {isOpening ? (
                                        <RefreshCw size={12} className="animate-spin" />
                                    ) : (
                                        <FileSignature size={12} />
                                    )}
                                    <span>{t('dashboard.checkAndSign', 'Prüfen & Unterschreiben')}</span>
                                </Button>
                            </div>
                        </Card>
                    );
                })}

            {pendingNonContactPayments.length > 0 && (
                <Card
                    variant="glass"
                    className="py-3 px-4 border-l-4 border-l-slate-400 bg-slate-50/80 space-y-2"
                    data-testid="pending-non-contact-payments-banner"
                >
                    <div className="flex items-start gap-3">
                        <div className="p-2 rounded-xl bg-slate-600 text-white shrink-0">
                            <ShieldAlert size={20} />
                        </div>
                        <div className="min-w-0 flex-1 space-y-1.5">
                            <p className="font-bold text-sm text-theme-secondary">
                                {t('dashboard.nonContactReview.title', 'Eingangs-Prüfung')}
                            </p>
                            <p className="text-xs text-theme-light">
                                {t(
                                    'dashboard.nonContactReview.desc',
                                    'Neue Zahlungen von Personen außerhalb deines Adressbuchs warten ruhig auf deine Entscheidung.',
                                )}
                            </p>
                            <div className="pt-1 space-y-2.5">
                                {pendingNonContactPayments.map((item) => {
                                    const issuerLabel = resolveIdentity(
                                        item.issuerDid,
                                        item.issuerName,
                                    );
                                    const relationLabel =
                                        item.senderClass === 'network_peer'
                                            ? t(
                                                  'dashboard.nonContactReview.relationNetwork',
                                                  'Über dein Vertrauensnetz',
                                              )
                                            : t(
                                                  'dashboard.nonContactReview.relationStranger',
                                                  'Unbekannter Absender',
                                              );
                                    const itemKey = `${item.senderDid}:${item.msgId}`;
                                    const isOnlineGreen = item.l2Status === 'online_green';
                                    const isBusy = busyNonContactId === itemKey;
                                    const saveContact = Boolean(saveAsContactByMsg[itemKey]);
                                    const muteSender = Boolean(muteSenderByMsg[itemKey]);

                                    return (
                                        <div
                                            key={itemKey}
                                            data-testid={`non-contact-payment-card-${item.msgId}`}
                                            className="rounded-xl bg-white/95 border border-slate-200 px-3.5 py-3 text-xs space-y-2.5"
                                        >
                                            <div className="flex flex-wrap items-center justify-between gap-2">
                                                <div className="flex flex-wrap items-center gap-2">
                                                    <span className="font-extrabold text-sm text-theme-primary">
                                                        {formatAmount(item.amount)} {item.unit || item.standardName}
                                                    </span>
                                                    <span className="text-[11px] font-semibold px-2 py-0.5 rounded-full bg-slate-100 text-slate-700">
                                                        {relationLabel}
                                                    </span>
                                                </div>
                                                {isOnlineGreen ? (
                                                    <span
                                                        data-testid={`non-contact-l2-green-${item.msgId}`}
                                                        className="inline-flex items-center gap-1 text-[11px] font-bold px-2 py-0.5 rounded-full bg-emerald-50 text-emerald-700 border border-emerald-200"
                                                    >
                                                        <ShieldCheck size={12} />
                                                        {t(
                                                            'dashboard.nonContactReview.onlineGreen',
                                                            'Online-Schutz bestätigt',
                                                        )}
                                                    </span>
                                                ) : (
                                                    <span
                                                        data-testid={`non-contact-l2-yellow-${item.msgId}`}
                                                        className="inline-flex items-center gap-1 text-[11px] font-bold px-2 py-0.5 rounded-full bg-amber-50 text-amber-800 border border-amber-200"
                                                    >
                                                        <AlertCircle size={12} />
                                                        {t(
                                                            'dashboard.nonContactReview.offlineYellowShort',
                                                            'Online-Schutz nicht bestätigt',
                                                        )}
                                                    </span>
                                                )}
                                            </div>

                                            <div className="flex flex-wrap items-center gap-2 text-[11px] text-theme-secondary">
                                                <span>
                                                    {t('dashboard.nonContactReview.issuerLabel', 'Aussteller')}:{' '}
                                                    <strong>{issuerLabel}</strong>
                                                </span>
                                                <TrustBadge
                                                    trust={{
                                                        score: Math.max(0, Math.min(1, item.trustScore / 100)),
                                                        trustPercent: item.trustScore,
                                                        isOwnVoucher: false,
                                                        blockedByOffender: false,
                                                        additionalPathsCount: 0,
                                                        viaGuarantor: false,
                                                        bestPathNames: [],
                                                    }}
                                                    size="sm"
                                                />
                                            </div>

                                            {!isOnlineGreen && (
                                                <p className="text-[11px] text-amber-800 bg-amber-50/70 border border-amber-200/80 rounded-lg px-2.5 py-1.5 font-medium">
                                                    {t(
                                                        'dashboard.nonContactReview.offlineYellowWarning',
                                                        'Online-Schutz nicht bestätigt – nur annehmen, wenn du dem Absender persönlich vertraust.',
                                                    )}
                                                </p>
                                            )}

                                            <div className="flex flex-wrap items-center gap-4 text-[11px] text-theme-secondary">
                                                <label className="inline-flex items-center gap-1.5 cursor-pointer select-none">
                                                    <input
                                                        type="checkbox"
                                                        data-testid={`non-contact-save-contact-${item.msgId}`}
                                                        checked={saveContact}
                                                        disabled={isBusy}
                                                        onChange={(e) =>
                                                            setSaveAsContactByMsg((prev) => ({
                                                                ...prev,
                                                                [itemKey]: e.target.checked,
                                                            }))
                                                        }
                                                        className="rounded accent-theme-primary"
                                                    />
                                                    <span>
                                                        {t(
                                                            'dashboard.nonContactReview.saveAsContact',
                                                            'Als Kontakt speichern',
                                                        )}
                                                    </span>
                                                </label>
                                                <label className="inline-flex items-center gap-1.5 cursor-pointer select-none">
                                                    <input
                                                        type="checkbox"
                                                        data-testid={`non-contact-mute-sender-${item.msgId}`}
                                                        checked={muteSender}
                                                        disabled={isBusy}
                                                        onChange={(e) =>
                                                            setMuteSenderByMsg((prev) => ({
                                                                ...prev,
                                                                [itemKey]: e.target.checked,
                                                            }))
                                                        }
                                                        className="rounded accent-theme-primary"
                                                    />
                                                    <span>
                                                        {t(
                                                            'dashboard.nonContactReview.muteSender',
                                                            'Absender stummschalten',
                                                        )}
                                                    </span>
                                                </label>
                                            </div>

                                            <p className="text-[11px] text-theme-light">
                                                {t(
                                                    'dashboard.nonContactReview.dismissHonestNote',
                                                    'Beim Ausblenden werden die Gutscheine nicht angenommen; eine bereits gesendete Zahlung wird beim Absender dadurch nicht storniert.',
                                                )}
                                            </p>

                                            <div className="flex flex-wrap items-center gap-2 pt-0.5">
                                                {onAcceptNonContactPayment && (
                                                    <Button
                                                        variant="primary"
                                                        size="xs"
                                                        disabled={isBusy}
                                                        data-testid={`non-contact-accept-btn-${item.msgId}`}
                                                        onClick={async () => {
                                                            setBusyNonContactId(itemKey);
                                                            try {
                                                                await onAcceptNonContactPayment(
                                                                    item.msgId,
                                                                    item.senderDid,
                                                                    saveContact,
                                                                );
                                                            } finally {
                                                                setBusyNonContactId(null);
                                                            }
                                                        }}
                                                    >
                                                        {t(
                                                            'dashboard.nonContactReview.acceptBtn',
                                                            'Prüfen & Annehmen',
                                                        )}
                                                    </Button>
                                                )}
                                                {onDismissNonContactPayment && (
                                                    <Button
                                                        variant="outline"
                                                        size="xs"
                                                        disabled={isBusy}
                                                        data-testid={`non-contact-dismiss-btn-${item.msgId}`}
                                                        onClick={async () => {
                                                            setBusyNonContactId(itemKey);
                                                            try {
                                                                await onDismissNonContactPayment(
                                                                    item.msgId,
                                                                    item.senderDid,
                                                                    muteSender,
                                                                );
                                                            } finally {
                                                                setBusyNonContactId(null);
                                                            }
                                                        }}
                                                        className="gap-1"
                                                    >
                                                        <X size={12} />
                                                        <span>
                                                            {t(
                                                                'dashboard.nonContactReview.dismissBtn',
                                                                'Ausblenden',
                                                            )}
                                                        </span>
                                                    </Button>
                                                )}
                                                {item.canReturn &&
                                                    !item.isToCreator &&
                                                    onReturnNonContactPayment && (
                                                        <Button
                                                            variant="outline"
                                                            size="xs"
                                                            disabled={isBusy}
                                                            data-testid={`non-contact-return-btn-${item.msgId}`}
                                                            onClick={async () => {
                                                                setBusyNonContactId(itemKey);
                                                                try {
                                                                    await onReturnNonContactPayment(
                                                                        item.msgId,
                                                                        item.senderDid,
                                                                    );
                                                                } finally {
                                                                    setBusyNonContactId(null);
                                                                }
                                                            }}
                                                            className="gap-1 text-theme-secondary"
                                                        >
                                                            <RotateCcw size={12} />
                                                            <span>
                                                                {t(
                                                                    'dashboard.nonContactReview.returnBtn',
                                                                    'Annehmen & zurücksenden',
                                                                )}
                                                            </span>
                                                        </Button>
                                                    )}
                                            </div>
                                        </div>
                                    );
                                })}
                            </div>
                        </div>
                    </div>
                </Card>
            )}

            {pendingTolerancePayments.length > 0 && (
                <Card
                    variant="glass"
                    className="py-3 px-4 border-l-4 border-l-rose-500 bg-rose-50/60 space-y-2"
                    data-testid="pending-tolerance-payments-banner"
                >
                    <div className="flex items-start gap-3">
                        <div className="p-2 rounded-xl bg-rose-500 text-white shrink-0">
                            <ShieldAlert size={20} />
                        </div>
                        <div className="min-w-0 flex-1 space-y-1">
                            <p className="font-bold text-sm text-theme-secondary">
                                {t('dashboard.pendingToleranceTitle')}
                            </p>
                            <p className="text-xs text-theme-light">
                                {t('dashboard.pendingToleranceDesc')}
                            </p>
                            <div className="pt-1 space-y-1.5">
                                {pendingTolerancePayments.map((item) => {
                                    const senderLabel = resolveIdentity(item.senderDid, item.senderName);
                                    return (
                                        <div
                                            key={item.msgId}
                                            className="flex flex-wrap items-center justify-between gap-2 rounded-xl bg-white/85 border border-rose-200 px-3 py-2 text-xs"
                                        >
                                            <div className="min-w-0 flex-1 space-y-0.5">
                                                <div className="font-semibold text-theme-secondary truncate">
                                                    {senderLabel} ·{' '}
                                                    <span className="uppercase font-bold text-rose-600">
                                                        {item.zone === 'critical'
                                                            ? t('transfer.importFile.criticalConflict')
                                                            : item.zone === 'past_l2_retention'
                                                              ? t('transfer.importFile.pastL2Retention')
                                                              : item.zone === 'delayed_validity' ||
                                                                  item.zone ===
                                                                      'delayed_creator_redeem' ||
                                                                  item.zone ===
                                                                      'delayed_guarantor_claim'
                                                                ? t('transfer.importFile.delayedValidity')
                                                                : t('transfer.importFile.syncFromBackup')}
                                                    </span>
                                                </div>
                                                <p className="text-[11px] text-theme-light line-clamp-2">
                                                    {t('dashboard.pendingToleranceSimpleHint')}
                                                </p>
                                                <Advanced>
                                                    <p className="text-[11px] text-theme-light line-clamp-2 font-mono">
                                                        {item.errorMessage}
                                                    </p>
                                                </Advanced>
                                            </div>
                                            <div className="flex items-center gap-1.5 shrink-0">
                                                {onConfirmTolerancePayment && (
                                                    <Button
                                                        variant="primary"
                                                        size="xs"
                                                        onClick={() => {
                                                            setToleranceConfirmText('');
                                                            setActiveToleranceItem(item);
                                                        }}
                                                    >
                                                        {t('dashboard.pendingToleranceReviewBtn')}
                                                    </Button>
                                                )}
                                                {onDismissTolerancePayment && (
                                                    <Button
                                                        variant="outline"
                                                        size="xs"
                                                        onClick={() =>
                                                            onDismissTolerancePayment(item.msgId)
                                                        }
                                                        className="text-theme-light hover:text-rose-600 gap-1"
                                                    >
                                                        <X size={12} />
                                                        <span>
                                                            {t('dashboard.unsupportedPostDismiss')}
                                                        </span>
                                                    </Button>
                                                )}
                                            </div>
                                        </div>
                                    );
                                })}
                            </div>
                        </div>
                    </div>
                </Card>
            )}

            {activeToleranceItem && onConfirmTolerancePayment && (
                <ToleranceConfirmationModal
                    isOpen={true}
                    zone={activeToleranceItem.zone === 'critical' ? 'Critical' : 'Soft'}
                    message={activeToleranceItem.errorMessage}
                    hasConflict={activeToleranceItem.hasConflict}
                    isDelayedValidity={activeToleranceItem.zone === 'delayed_validity'}
                    confirmText={toleranceConfirmText}
                    onConfirmTextChange={setToleranceConfirmText}
                    isProcessing={isConfirmingTolerance}
                    onCancel={() => {
                        setActiveToleranceItem(null);
                        setToleranceConfirmText('');
                    }}
                    onRejectAndReturn={
                        activeToleranceItem.zone === 'delayed_validity' &&
                        onRejectDelayedTolerancePayment
                            ? async () => {
                                  const targetId = activeToleranceItem.msgId;
                                  setIsConfirmingTolerance(true);
                                  try {
                                      const ok = await onRejectDelayedTolerancePayment(targetId);
                                      if (ok) {
                                          setActiveToleranceItem(null);
                                          setToleranceConfirmText('');
                                      }
                                  } finally {
                                      setIsConfirmingTolerance(false);
                                  }
                              }
                            : undefined
                    }
                    onConfirm={async () => {
                        const targetId = activeToleranceItem.msgId;
                        setIsConfirmingTolerance(true);
                        try {
                            const ok = await onConfirmTolerancePayment(targetId);
                            if (ok) {
                                setActiveToleranceItem(null);
                                setToleranceConfirmText('');
                            }
                        } finally {
                            setIsConfirmingTolerance(false);
                        }
                    }}
                />
            )}

            {unsupportedMessages.length > 0 && (
                <Card
                    variant="glass"
                    className="py-3 px-4 border-l-4 border-l-amber-500 bg-amber-50/50 space-y-2"
                    data-testid="unsupported-post-messages-banner"
                >
                    <div className="flex items-start gap-3">
                        <div className="p-2 rounded-xl bg-amber-500 text-white shrink-0">
                            <AlertCircle size={20} />
                        </div>
                        <div className="min-w-0 flex-1 space-y-1">
                            <p className="font-bold text-sm text-theme-secondary">
                                {t('dashboard.unsupportedPostTitle')}
                            </p>
                            <p className="text-xs text-theme-light">
                                {t('dashboard.unsupportedPostDesc')}
                            </p>
                            <div className="pt-1 space-y-1.5">
                                {unsupportedMessages.map((item) => {
                                    const senderLabel = resolveIdentity(item.senderDid, item.senderName);
                                    return (
                                        <div
                                            key={item.msgId}
                                            className="flex flex-wrap items-center justify-between gap-2 rounded-xl bg-white/80 border border-amber-200 px-3 py-1.5 text-xs"
                                        >
                                            <span className="font-medium text-theme-secondary truncate">
                                                {senderLabel} ·{' '}
                                                {t('dashboard.unsupportedPostSimpleLabel', 'Unbekanntes Nachrichtenformat')}
                                                <Advanced>
                                                    {' '}({t('dashboard.unsupportedPostItemLabel', {
                                                        payloadType: item.payloadType,
                                                    })})
                                                </Advanced>
                                            </span>
                                            {onDismissUnsupportedPost && (
                                                <Button
                                                    variant="outline"
                                                    size="xs"
                                                    onClick={() =>
                                                        onDismissUnsupportedPost(item.msgId)
                                                    }
                                                    className="text-theme-light hover:text-rose-600 gap-1"
                                                >
                                                    <X size={12} />
                                                    <span>
                                                        {t('dashboard.unsupportedPostDismiss')}
                                                    </span>
                                                </Button>
                                            )}
                                        </div>
                                    );
                                })}
                            </div>
                        </div>
                    </div>
                </Card>
            )}

            {pendingWotHandshakes.length > 0 && (
                <Card
                    variant="glass"
                    className="py-2.5 px-4 flex items-center justify-between border-l-4 border-l-sky-500 cursor-pointer bg-sky-50/40"
                    hover
                    onClick={() => onNavigate({ view: 'address_book' })}
                    data-testid="pending-wot-handshake-dashboard-card"
                >
                    <div className="flex items-center gap-4">
                        <div className="p-2 rounded-xl bg-sky-500 text-white shrink-0">
                            <UserCheck size={20} />
                        </div>
                        <div>
                            <p className="font-bold text-sm text-theme-secondary">
                                {t('dashboard.pendingWotHandshakesCount', {
                                    count: pendingWotHandshakes.length,
                                })}
                            </p>
                            <p className="text-xs opacity-70">{t('dashboard.pendingWotHandshakesHint')}</p>
                        </div>
                    </div>
                    <ArrowUpRight size={18} className="opacity-30" />
                </Card>
            )}

            {integrityReport &&
                integrityReport.type !== 'valid' &&
                (() => {
                    const details = getIntegrityDetails(integrityReport);
                    return (
                        <Card
                            variant="glass"
                            className="py-3 px-4 flex flex-col sm:flex-row sm:items-center justify-between gap-3 border-l-4 border-l-amber-500 bg-amber-50/60"
                            data-testid="security-warning-card"
                        >
                            <div className="flex items-start gap-3 min-w-0">
                                <div className="p-2 rounded-xl shrink-0 mt-0.5 bg-amber-500 text-white">
                                    <ShieldAlert size={20} />
                                </div>
                                <div className="min-w-0 space-y-1">
                                    <p className="font-bold text-sm text-theme-secondary">{details.title}</p>
                                    <p className="text-xs text-theme-light">{details.desc}</p>
                                </div>
                            </div>
                            <Button
                                variant="primary"
                                size="xs"
                                onClick={onOpenIntegrityModal}
                                data-testid="fix-integrity-button"
                                className="shrink-0 self-end sm:self-center bg-amber-600 hover:bg-amber-700 text-white"
                            >
                                {t('dashboard.fixNow', 'Jetzt beheben')}
                            </Button>
                        </Card>
                    );
                })()}

            {quarantinedCount > 0 && (
                <Card
                    variant="glass"
                    className="p-0 border-l-4 border-l-rose-500 overflow-hidden"
                    hover
                >
                    <button
                        type="button"
                        data-testid="dashboard-quarantine-banner-btn"
                        onClick={() => onNavigate({ view: 'conflict_list' })}
                        className="w-full py-2.5 px-4 flex items-center justify-between gap-3 text-left cursor-pointer hover:bg-rose-50/40 transition-colors"
                    >
                        <div className="flex items-center gap-3 min-w-0">
                            <div className="p-2 rounded-xl bg-rose-500 text-white shrink-0">
                                <AlertCircle size={20} />
                            </div>
                            <div className="min-w-0">
                                <p className="font-bold text-sm text-theme-secondary">
                                    {quarantinedCount === 1
                                        ? t('dashboard.quarantineLockedSingle', { count: 1 })
                                        : t('dashboard.quarantineLocked', { count: quarantinedCount })}
                                </p>
                                <p className="text-xs opacity-70">{t('dashboard.quarantineDesc')}</p>
                            </div>
                        </div>
                        <span className="inline-flex items-center gap-1 text-xs font-bold text-rose-700 shrink-0">
                            <span>{t('statusChip.checkConflictsBtn', 'Konflikte prüfen')}</span>
                            <ArrowUpRight size={16} />
                        </span>
                    </button>
                </Card>
            )}

            {expiringSoonCount > 0 && expiryWarningDays > 0 && !expiringSoonDismissed && (
                <Card
                    variant="glass"
                    className="p-0 flex items-stretch border-l-4 border-l-amber-500 overflow-hidden"
                    hover
                >
                    <button
                        type="button"
                        data-testid="dashboard-expiring-soon-banner-btn"
                        onClick={() =>
                            onNavigate({
                                view: 'wallet',
                                initialStatusFilter: 'active',
                                initialFilter: 'expiringSoon',
                                initialExpiringDays: expiryWarningDays,
                            })
                        }
                        className="flex-1 min-w-0 py-2 px-4 flex items-center justify-between gap-3 text-left cursor-pointer hover:bg-amber-50/40 transition-colors"
                    >
                        <div className="flex items-center gap-4 min-w-0">
                            <div className="p-2 rounded-xl bg-amber-500 text-white shrink-0">
                                <Clock size={20} />
                            </div>
                            <div className="min-w-0">
                                <p className="font-bold text-sm text-theme-secondary">
                                    {t('dashboard.expiringSoonTitle', { count: expiringSoonCount })}
                                </p>
                                <p className="text-xs opacity-70">
                                    {t('dashboard.expiringSoonDesc', { days: expiryWarningDays })}
                                </p>
                            </div>
                        </div>
                        <ArrowUpRight size={18} className="opacity-30 shrink-0" />
                    </button>
                    {onDismissExpiringSoon && (
                        <button
                            type="button"
                            data-testid="dashboard-expiring-soon-dismiss-btn"
                            aria-label={t('dashboard.expiringSoonDismiss')}
                            title={t('dashboard.expiringSoonDismiss')}
                            onClick={onDismissExpiringSoon}
                            className="px-3 flex items-center justify-center border-l border-theme-subtle/40 text-theme-light hover:text-theme-secondary hover:bg-amber-50/60 transition-colors cursor-pointer shrink-0"
                        >
                            <X size={16} />
                        </button>
                    )}
                </Card>
            )}

            {hasProtectionRisk &&
                (() => {
                    const hasIdentity = Boolean(protectionStatus?.hasIdentityRecovery);
                    const hasFreshManualBackup =
                        backupStatus?.backupMode === 'manualOnly' &&
                        backupStatus.status === 'ok';
                    const isFreshManualOnly = hasIdentity && hasFreshManualBackup;
                    const hasEffectiveVoucherBackup =
                        Boolean(protectionStatus?.hasVoucherBackup) || hasFreshManualBackup;
                    const isMissingOrStaleBackup =
                        !hasEffectiveVoucherBackup;
                    const showWarning =
                        !hasIdentity || isMissingOrStaleBackup || isBackupOutdated;

                    if (isFreshManualOnly && !isBackupOutdated) {
                        return (
                            <Card
                                variant="glass"
                                className="py-3 px-4 flex flex-wrap gap-3 items-center justify-between border-l-4 border-l-sky-500 bg-sky-50/40"
                                hover
                                onClick={() =>
                                    onNavigate({
                                        view: 'settings',
                                        initialSection: 'sync',
                                    })
                                }
                                data-testid="manual-backup-postbox-tip-banner"
                            >
                                <div className="flex items-center gap-4 min-w-0">
                                    <div className="p-2 rounded-xl bg-sky-600 text-white shrink-0">
                                        <ShieldCheck size={20} />
                                    </div>
                                    <div className="min-w-0">
                                        <p className="font-bold text-sm text-theme-secondary truncate">
                                            {t(
                                                'dashboard.manualBackupTipTitle',
                                                'Nur manuelle Sicherung aktiv',
                                            )}
                                        </p>
                                        <p className="text-xs text-theme-light leading-relaxed">
                                            {t(
                                                'dashboard.manualBackupTipDesc',
                                                'Ein Online-Postfach sichert automatisch und schützt dich davor, mit einer veralteten Sicherung aus Versehen doppelt auszugeben.',
                                            )}
                                        </p>
                                    </div>
                                </div>
                                <Button
                                    variant="secondary"
                                    size="xs"
                                    className="shadow-none shrink-0"
                                >
                                    {t(
                                        'dashboard.setupPostboxButton',
                                        'Online-Postfach einrichten',
                                    )}
                                </Button>
                            </Card>
                        );
                    }

                    if (!showWarning) {
                        return null;
                    }

                    return (
                        <Card
                            variant="glass"
                            className="py-3 px-4 flex flex-wrap gap-3 items-center justify-between border-l-4 border-l-amber-500 bg-amber-50/40"
                            hover
                            onClick={() =>
                                onNavigate({
                                    view: 'settings',
                                    initialSection:
                                        !hasIdentity &&
                                        hasEffectiveVoucherBackup &&
                                        !isBackupOutdated
                                            ? 'security'
                                            : 'backup',
                                })
                            }
                            data-testid="protection-warning-banner"
                        >
                            <div className="flex items-center gap-4 min-w-0">
                                <div className="p-2 rounded-xl bg-amber-500 text-white shrink-0">
                                    <ShieldAlert size={20} />
                                </div>
                                <div className="min-w-0">
                                    <p className="font-bold text-sm text-theme-secondary truncate">
                                        {t('dashboard.protectionWarningTitle')}
                                    </p>
                                    <p className="text-xs text-theme-light leading-relaxed">
                                        {!hasIdentity && !hasEffectiveVoucherBackup
                                            ? t(
                                                  hasAnyVouchers
                                                      ? 'dashboard.protectionWarningBoth'
                                                      : 'dashboard.protectionWarningBothProfileOnly',
                                              )
                                            : hasIdentity && !hasEffectiveVoucherBackup
                                              ? t(
                                                    hasAnyVouchers
                                                        ? 'dashboard.protectionWarningSyncOnly'
                                                        : 'dashboard.protectionWarningSyncOnlyProfileOnly',
                                                )
                                              : !hasIdentity && hasEffectiveVoucherBackup
                                                ? t(
                                                      hasAnyVouchers
                                                          ? 'dashboard.protectionWarningIdentityOnly'
                                                          : 'dashboard.protectionWarningIdentityOnlyProfileOnly',
                                                  )
                                                : t('dashboard.backupReminderDesc')}
                                    </p>
                                </div>
                            </div>
                            <Button
                                variant="primary"
                                size="xs"
                                className="shadow-none shrink-0 bg-amber-500 hover:bg-amber-600 border-amber-600 text-white"
                            >
                                {t('dashboard.protectionWarningButton')}
                            </Button>
                        </Card>
                    );
                })()}

            {soleDeprecatingSunsetAt != null && soleDeprecatingSunsetAt > 0 && (
                <Card
                    variant="glass"
                    className="py-3 px-4 flex flex-wrap gap-3 items-center justify-between border-l-4 border-l-sky-500 bg-sky-50/40"
                    data-testid="dashboard-sole-deprecating-sync-banner"
                >
                    <div className="flex items-center gap-4 min-w-0">
                        <div className="p-2 rounded-xl bg-sky-600 text-white shrink-0">
                            <Clock size={20} />
                        </div>
                        <div className="min-w-0">
                            <p className="font-bold text-sm text-theme-secondary">
                                {t('dashboard.soleDeprecatingSyncTitle', 'Dein Online-Postfach läuft aus')}
                            </p>
                            <p className="text-xs text-theme-light">
                                {t('dashboard.soleDeprecatingSyncDesc', {
                                    date: formatUtcCalendarDate(soleDeprecatingSunsetAt),
                                    defaultValue:
                                        'Dein einziges Online-Postfach wird am {{date}} abgeschaltet. Verbinde rechtzeitig ein weiteres Online-Postfach.',
                                })}
                            </p>
                        </div>
                    </div>
                    <Button
                        type="button"
                        variant="secondary"
                        size="xs"
                        data-testid="dashboard-sole-deprecating-sync-btn"
                        onClick={() => onNavigate({ view: 'settings', initialSection: 'sync' })}
                        className="shrink-0"
                    >
                        {t('dashboard.syncAlertOpenSync', 'Online-Postfächer öffnen')}
                    </Button>
                </Card>
            )}

            {protectionStatus?.rehearsalDue &&
                protectionStatus?.questionIds &&
                !rehearsalSnoozed && (
                    <Card
                        variant="glass"
                        className="py-3 px-4 flex flex-wrap gap-3 items-center justify-between border-l-4 border-l-indigo-500 bg-indigo-50/40"
                        data-testid="rehearsal-reminder-banner"
                    >
                        <div className="flex items-center gap-4 min-w-0">
                            <div className="p-2 rounded-xl bg-indigo-600 text-white shrink-0">
                                <Brain size={20} />
                            </div>
                            <div className="min-w-0">
                                <p className="font-bold text-sm text-theme-secondary">
                                    {t('dashboard.rehearsalReminderTitle')}
                                </p>
                                <p className="text-xs text-theme-light">
                                    {t('dashboard.rehearsalReminderDesc')}
                                </p>
                            </div>
                        </div>
                        <div className="flex items-center gap-2 shrink-0">
                            <Button
                                type="button"
                                variant="secondary"
                                size="xs"
                                onClick={() => {
                                    const runSnooze = async () => {
                                        if (typeof recoveryService?.snoozeRecoveryRehearsal !== 'function') {
                                            onSnoozeRehearsal();
                                            return;
                                        }
                                        if (session?.protectAction) {
                                            let didPersist = false;
                                            await session.protectAction(async (pwd) => {
                                                await recoveryService.snoozeRecoveryRehearsal(
                                                    24,
                                                    pwd || undefined,
                                                );
                                                didPersist = true;
                                            });
                                            if (didPersist) {
                                                onSnoozeRehearsal();
                                            }
                                        } else {
                                            await recoveryService.snoozeRecoveryRehearsal(24);
                                            onSnoozeRehearsal();
                                        }
                                    };
                                    void runSnooze().catch(() => undefined);
                                }}
                                data-testid="rehearsal-snooze-btn"
                            >
                                {t('dashboard.rehearsalSnoozeButton')}
                            </Button>
                            <Button
                                type="button"
                                variant="primary"
                                size="xs"
                                onClick={onOpenRehearsalModal}
                                data-testid="rehearsal-start-btn"
                                className="bg-indigo-600 hover:bg-indigo-700 text-white"
                            >
                                {t('dashboard.rehearsalStartButton')}
                            </Button>
                        </div>
                    </Card>
                )}
        </div>
    );
}
