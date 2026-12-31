// src/components/wallet/VoucherDetailsView.tsx
import { Fragment, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import {
    Shield,
    ShieldCheck,
    History,
    FileSignature,
    AlertCircle,
    Info,
    CheckCircle2,
    Clock,
    ShieldAlert,
    Store,
    Trash2,
    WifiOff,
} from 'lucide-react';
import type { VoucherStatus } from '../../types';
import { useNavigation } from '../../context/NavigationContext';
import { openTrustTargetInAtlas } from '../../utils/trustPresentation';
import { marketService } from '../../services/marketService';
import { postService } from '../../services/postService';
import { formatSentAge } from '../voucher/SignatureRequestBanner';
import { APP_EVENTS, useAppEvent } from '../../utils/appEvents';
import { getMissingProfileHint, getRequiredSignatureProgress } from '../../utils/signatureHints';
import { findContactByDid, isExactSameUserId, isSameIdentity } from '../../utils/userIdHelper';
import { resolveStandardLocale } from '../../utils/standardI18n';
import { resolveVoucherProtectionKind } from '../../utils/voucherProtection';
import { formatUtcCalendarDate } from '../../utils/format';
import { Card } from '../ui/Card';
import { HelpIcon } from '../ui/HelpIcon';
import { PageLayout } from '../ui/PageLayout';
import { PageLoadingState, PageErrorState } from '../ui/PageState';
import { AlertBanner } from '../ui/AlertBanner';
import { InfoRow } from '../ui/InfoRow';
import { Advanced } from '../ui/Advanced';
import { TechId } from '../ui/TechId';
import { CreatorSection } from '../voucher/CreatorSection';
import { PolicySection } from '../voucher/PolicySection';
import { TimelineSection } from '../voucher/TimelineSection';
import { GuarantorClaimPanel } from './GuarantorClaimPanel';
import {
    VoucherActionsPanel,
    VoucherHeaderActions,
    type VoucherStatusInfo,
} from './VoucherActionsPanel';
import { useVoucherDetails } from './useVoucherDetails';
import { VoucherDetailsModals } from './VoucherDetailsModals';

function getStatusInfo(status: VoucherStatus, t: (key: string) => string): VoucherStatusInfo {
    const statusKey = typeof status === 'string' ? status : Object.keys(status)[0] || 'unknown';
    switch (statusKey) {
        case 'active':
            return { id: 'active', label: t('voucher.statusActive'), color: 'text-emerald-600', bgColor: 'bg-emerald-50', icon: CheckCircle2 };
        case 'archived':
            return { id: 'archived', label: t('voucher.statusArchived'), color: 'text-gray-600', bgColor: 'bg-gray-50', icon: History };
        case 'incomplete':
            return { id: 'incomplete', label: t('voucher.statusIncomplete'), color: 'text-amber-600', bgColor: 'bg-amber-50', icon: Clock };
        case 'quarantined':
            return { id: 'quarantined', label: t('voucher.statusQuarantined'), color: 'text-rose-600', bgColor: 'bg-rose-50', icon: ShieldAlert };
        case 'endorsed':
            return { id: 'endorsed', label: t('voucher.statusEndorsed'), color: 'text-indigo-600', bgColor: 'bg-indigo-50', icon: FileSignature };
        case 'expired':
            return { id: 'expired', label: t('voucher.statusExpired'), color: 'text-orange-600', bgColor: 'bg-orange-50', icon: Clock };
        case 'pending_reconciliation':
            return { id: 'pending_reconciliation', label: t('voucher.statusPendingReconciliation'), color: 'text-amber-700', bgColor: 'bg-amber-50', icon: Clock };
        default:
            return { id: 'unknown', label: t('voucher.statusUnknown'), color: 'text-gray-600', bgColor: 'bg-gray-50', icon: Info };
    }
}

export function VoucherDetailsView() {
    const { t } = useTranslation();
    const { appState, navigate } = useNavigation();
    const voucherId = appState.view === 'voucher_details' ? appState.voucherId : '';
    const state = useVoucherDetails(voucherId);
    const [creatorMarketPerson, setCreatorMarketPerson] = useState<{
        did: string;
        activeAdsCount: number;
    } | null>(null);

    const creatorIdForMarket = state.details?.voucher?.creator?.id;
    const ownIdForMarket = state.ownUserId;
    const trustIsOwnVoucher = Boolean(state.details?.trust?.isOwnVoucher);
    useEffect(() => {
        let active = true;
        if (
            !creatorIdForMarket ||
            trustIsOwnVoucher ||
            isSameIdentity(creatorIdForMarket, ownIdForMarket) ||
            typeof marketService?.getMarketView !== 'function'
        ) {
            setCreatorMarketPerson(null);
            return () => {
                active = false;
            };
        }
        marketService
            .getMarketView()
            .then((snapshot) => {
                if (!active) return;
                const match = (snapshot?.people || []).find((p) =>
                    isExactSameUserId(p.did, creatorIdForMarket),
                );
                if (match) {
                    setCreatorMarketPerson({
                        did: match.did,
                        activeAdsCount: match.activeAds?.length ?? 0,
                    });
                } else {
                    setCreatorMarketPerson(null);
                }
            })
            .catch(() => {
                if (active) setCreatorMarketPerson(null);
            });
        return () => {
            active = false;
        };
    }, [creatorIdForMarket, ownIdForMarket, trustIsOwnVoucher]);

    const [sentSignRequests, setSentSignRequests] = useState<Array<{ recipientDid: string; sentAt: number; channel: 'postbox' | 'file' }>>([]);
    const trackingVoucherId = state.details?.voucher?.voucherId || '';
    const isIncompleteVoucher =
        typeof state.details?.status === 'string'
            ? state.details.status === 'incomplete'
            : Object.keys(state.details?.status || {})[0] === 'incomplete';

    const sentReqSeqRef = useRef(0);
    const sentReqMountedRef = useRef(true);
    const lastSentReqVoucherIdRef = useRef('');

    useEffect(() => {
        sentReqMountedRef.current = true;
        return () => {
            sentReqMountedRef.current = false;
            sentReqSeqRef.current += 1;
        };
    }, []);

    const loadSentSignRequests = useCallback(() => {
        const seq = ++sentReqSeqRef.current;
        if (!isIncompleteVoucher || !trackingVoucherId || typeof postService?.getSentSignRequests !== 'function') {
            lastSentReqVoucherIdRef.current = '';
            setSentSignRequests([]);
            return;
        }
        if (lastSentReqVoucherIdRef.current !== trackingVoucherId) {
            lastSentReqVoucherIdRef.current = trackingVoucherId;
            setSentSignRequests([]);
        }
        Promise.resolve(postService.getSentSignRequests(trackingVoucherId))
            .then((rows) => {
                if (sentReqMountedRef.current && sentReqSeqRef.current === seq && Array.isArray(rows)) {
                    setSentSignRequests(rows);
                }
            })
            .catch(() => {});
    }, [isIncompleteVoucher, trackingVoucherId]);

    useEffect(() => {
        loadSentSignRequests();
    }, [loadSentSignRequests, state.showExportModal]);

    useAppEvent(APP_EVENTS.POST_INBOX_UPDATED, loadSentSignRequests, isIncompleteVoucher && Boolean(trackingVoucherId));

    const rawSignatures = state.details?.voucher?.signatures;
    const guarantorSignatures = useMemo(
        () =>
            (rawSignatures || []).filter(
                (s) => s.role === 'guarantor' && s.signerId && !isSameIdentity(s.signerId, state.ownUserId),
            ),
        [rawSignatures, state.ownUserId],
    );

    const pendingRequestsText = useMemo(() => {
        if (!isIncompleteVoucher || sentSignRequests.length === 0) return null;
        const signedDids = (rawSignatures || [])
            .map((s) => s.signerId)
            .filter((id): id is string => Boolean(id));
        const open = sentSignRequests.filter(
            (r) => !signedDids.some((s) => isSameIdentity(s, r.recipientDid)),
        );
        if (open.length === 0) return null;
        const parts = open.map((r) => {
            const matched = findContactByDid(state.contacts, r.recipientDid);
            const name =
                [matched?.profile?.firstName, matched?.profile?.lastName]
                    .filter((s): s is string => typeof s === 'string' && s.trim().length > 0)
                    .join(' ')
                    .trim() ||
                matched?.profile?.organization?.trim() ||
                `…${r.recipientDid.slice(-6)}`;
            const channelLabel =
                r.channel === 'postbox'
                    ? t('voucher.signRequest.channelPostbox', 'Postfach')
                    : t('voucher.signRequest.channelFile', 'Datei');
            return `${name} (${channelLabel}, ${formatSentAge(r.sentAt, t)})`;
        });
        return t('voucher.signRequest.waitingForList', {
            list: parts.join(', '),
            defaultValue: `Warte auf: ${parts.join(', ')}`,
        });
    }, [isIncompleteVoucher, sentSignRequests, rawSignatures, state.contacts, t]);

    if (state.isLoading) {
        return (
            <PageLayout onBack={state.goBack}>
                <PageLoadingState message={t('common.loading')} />
            </PageLayout>
        );
    }

    if (state.errorMsg || !state.details || !state.details.voucher) {
        return (
            <PageLayout onBack={state.goBack}>
                <PageErrorState message={state.errorMsg || t('voucher.notFound')} />
            </PageLayout>
        );
    }

    const { details } = state;
    const voucher = details.voucher;
    const statusInfo = getStatusInfo(details.status, t);
    const targetUuid = voucher.voucherStandard.uuid;
    const matchedStandard =
        state.parsedStandards[targetUuid] ||
        Object.values(state.parsedStandards).find((s) => s.immutable.identity.uuid === targetUuid);

    const localizedStandard = resolveStandardLocale(matchedStandard, state.i18n.language);
    const rawDescription = localizedStandard?.description || '';
    const standardDescription = rawDescription
        .replace(/\{\{amount\}\}/g, voucher.nominalValue.amount || '1')
        .replace(/\b1 Minuten\b/g, '1 Minute');
    const standardFootnote = localizedStandard?.footnote || '';
    const allowPartialTransfers = matchedStandard?.immutable?.features?.allowPartialTransfers ?? false;

    const signatureHint =
        statusInfo.id === 'incomplete' && state.userProfile && matchedStandard
            ? getMissingProfileHint(matchedStandard, state.userProfile, t)
            : null;

    const signatureProgress = getRequiredSignatureProgress(voucher, matchedStandard, t);
    const guarantorProgress = statusInfo.id === 'incomplete' ? signatureProgress.summary : null;

    const isOwnVoucher =
        Boolean(details.trust?.isOwnVoucher) ||
        isSameIdentity(voucher.creator.id, state.ownUserId);
    const isEndorsed = statusInfo.id === 'endorsed';
    const isExpired = statusInfo.id === 'expired' || Boolean(details.isExpired);
    const canCourtesyRedeem = Boolean(details.canCourtesyRedeem);
    const hasTerminalTx = voucher.transactions.some(
        (tx) => tx.tType === 'redeem' || tx.tType === 'claim',
    );
    const hasRemainingBalance = Number.parseFloat(details.currentAmount || '0') > 0;
    const showExpiredGraceEndedBanner =
        isExpired &&
        !isOwnVoucher &&
        !isEndorsed &&
        !canCourtesyRedeem &&
        (statusInfo.id === 'active' || statusInfo.id === 'expired') &&
        !hasTerminalTx &&
        hasRemainingBalance;
    const canRedeemAtIssuer =
        statusInfo.id !== 'pending_reconciliation' &&
        ((statusInfo.id === 'active' && !isExpired) || (isExpired && canCourtesyRedeem)) &&
        !isOwnVoucher &&
        !isEndorsed &&
        Boolean(voucher.creator.id);
    const canClaimAtGuarantor =
        statusInfo.id === 'active' && !details.isExpired && !isOwnVoucher && guarantorSignatures.length > 0;
    const hasSingleInitTx =
        voucher.transactions.length === 1 && voucher.transactions[0]?.tType === 'init';
    const hasExternalSignatures = (voucher.signatures || []).some((s) => {
        const role = (s.role || '').toLowerCase();
        return role !== 'creator' && role !== 'issuer';
    });
    const canDeleteUnusedVoucher =
        isOwnVoucher &&
        hasSingleInitTx &&
        (statusInfo.id === 'incomplete' ||
            statusInfo.id === 'active' ||
            statusInfo.id === 'expired');
    const deleteVoucherTitle =
        statusInfo.id === 'incomplete'
            ? t('voucher.deleteDraftTitle')
            : t('voucher.deleteUnusedTitle');
    const deleteVoucherDescription = (() => {
        if (statusInfo.id === 'incomplete') {
            if (hasExternalSignatures && sentSignRequests.length > 0) {
                return t('voucher.deleteDraftConfirmWithSignedAndRequests');
            }
            if (hasExternalSignatures) {
                return t('voucher.deleteDraftConfirmWithSigned');
            }
            if (sentSignRequests.length > 0) {
                return t('voucher.deleteDraftConfirmWithRequests');
            }
            return t('voucher.deleteDraftConfirm');
        }
        return hasExternalSignatures
            ? t('voucher.deleteUnusedConfirmWithGuarantors')
            : t('voucher.deleteUnusedConfirm');
    })();
    const formatDateTime = (iso?: string) => (iso ? new Date(iso).toLocaleString() : t('common.na'));

    return (
        <PageLayout
            title={details.displayStandardName}
            onBack={state.goBack}
            actions={
                <VoucherHeaderActions
                    statusId={statusInfo.id}
                    hasLayer2Anchor={Boolean(voucher.layer2Anchor)}
                    canRedeemAtIssuer={canRedeemAtIssuer}
                    canClaimAtGuarantor={canClaimAtGuarantor}
                    isCheckingL2={state.isCheckingL2}
                    showJson={state.showJson}
                    onRedeemAtIssuer={() =>
                        state.navigate({
                            view: 'send_vouchers',
                            initialRecipientId: voucher.creator.id,
                            initialVoucherId: details.localInstanceId,
                            initialNote: t('voucher.redeemNoteDefault', {
                                voucherId: voucher.voucherId.slice(0, 8),
                            }),
                        })
                    }
                    onToggleClaimPanel={() => {
                        state.setClaimFeedback(null);
                        state.setClaimPanelOpen((prev) => !prev);
                    }}
                    onCheckL2Status={state.handleCheckL2Status}
                    onToggleJson={() => state.setShowJson((prev) => !prev)}
                />
            }
        >
            <div className="max-w-5xl mx-auto space-y-6">
                <VoucherActionsPanel
                    details={details}
                    statusInfo={statusInfo}
                    isQuarantined={state.isQuarantined}
                    proofId={state.proofId}
                    signatureImportFeedback={state.signatureImportFeedback}
                    onDismissSignatureFeedback={() => state.setSignatureImportFeedback(null)}
                    savedAskFilePath={state.savedAskFilePath}
                    onDismissSavedAskPath={() => state.setSavedAskFilePath(null)}
                    l2Status={state.l2Status}
                    l2Error={state.l2Error}
                    signatureHint={signatureHint}
                    guarantorProgress={guarantorProgress}
                    pendingRequestsText={pendingRequestsText}
                    hasSentRequests={sentSignRequests.length > 0}
                    showJson={state.showJson}
                    onViewProof={(id) =>
                        state.navigate({ view: 'conflict_details', proofId: id, previousView: appState })
                    }
                    onOpenExportModal={() => state.setShowExportModal(true)}
                    onImportSignatureFile={state.handleImportSignatureFile}
                />

                {statusInfo.id === 'pending_reconciliation' && (
                    <AlertBanner
                        variant="warning"
                        data-testid="voucher-pending-reconciliation-banner"
                        icon={<Clock size={18} className="text-amber-600" />}
                        title={t('voucher.pendingReconciliationTitle')}
                    >
                        <div className="space-y-3 text-xs leading-relaxed">
                            <p>{t('voucher.pendingReconciliationDesc')}</p>
                            {state.confirmUnspentError && (
                                <p className="text-rose-700 font-semibold">{state.confirmUnspentError}</p>
                            )}
                            <div>
                                <button
                                    type="button"
                                    data-testid="confirm-restored-unspent-btn"
                                    disabled={state.isConfirmingUnspent}
                                    onClick={state.handleConfirmRestoredUnspent}
                                    className="px-3 py-1.5 rounded-xl bg-amber-600 text-white font-bold hover:bg-amber-700 disabled:opacity-60 transition-colors cursor-pointer"
                                >
                                    {t('voucher.confirmUnspentBtn')}
                                </button>
                            </div>
                        </div>
                    </AlertBanner>
                )}

                {details.blockingParentIntentLocalId && (
                    <AlertBanner
                        variant="warning"
                        data-testid="voucher-blocking-l2-intent-banner"
                        icon={<AlertCircle size={18} className="text-amber-600" />}
                        title={t('voucher.blockingL2IntentTitle')}
                    >
                        <div className="space-y-3 text-xs leading-relaxed">
                            <p>{t('voucher.blockingL2IntentDesc')}</p>
                            {state.abandonIntentError && (
                                <p className="text-rose-700 font-semibold">{state.abandonIntentError}</p>
                            )}
                            <div>
                                <button
                                    type="button"
                                    data-testid="abandon-dead-quorum-intent-btn"
                                    disabled={state.isAbandoningIntent}
                                    onClick={state.handleAbandonDeadQuorumIntent}
                                    className="px-3 py-1.5 rounded-xl bg-amber-600 text-white font-bold hover:bg-amber-700 disabled:opacity-60 transition-colors cursor-pointer"
                                >
                                    {t('voucher.abandonDeadQuorumBtn')}
                                </button>
                            </div>
                        </div>
                    </AlertBanner>
                )}

                {isEndorsed && (
                    <AlertBanner
                        variant="info"
                        data-testid="voucher-endorsed-record-banner"
                        icon={<CheckCircle2 size={18} className="text-sky-600" />}
                        title={t('voucher.statusEndorsed')}
                    >
                        <p className="text-xs leading-relaxed">
                            {t('voucher.endorsedRecordBanner')}
                        </p>
                    </AlertBanner>
                )}

                {isExpired && !isOwnVoucher && !isEndorsed && canCourtesyRedeem && (
                    <AlertBanner
                        variant="info"
                        data-testid="voucher-expired-courtesy-banner"
                        icon={<Clock size={18} className="text-sky-600" />}
                        title={t('voucher.expiredCourtesyTitle', 'Gültigkeitsdatum überschritten')}
                    >
                        <div className="space-y-1 text-xs leading-relaxed">
                            <p>
                                {t('voucher.expiredCourtesyDesc', {
                                    days: details.expiredDays ?? 0,
                                    defaultValue:
                                        'Dieser Gutschein ist seit {{days}} Tagen abgelaufen. Eine Weitergabe an Dritte oder Inanspruchnahme von Bürgen ist nicht mehr möglich, er kann jedoch weiterhin aus Kulanz vollständig beim Ersteller eingelöst oder umgetauscht werden.',
                                })}
                            </p>
                            {details.pastL2Retention && (
                                <p className="text-amber-800 font-medium">
                                    {t(
                                        'voucher.expiredCourtesyPastRetention',
                                        'Hinweis: Das Online-Prüffenster ist bereits abgelaufen.',
                                    )}
                                </p>
                            )}
                        </div>
                    </AlertBanner>
                )}

                {showExpiredGraceEndedBanner && (
                    <AlertBanner
                        variant="warning"
                        data-testid="voucher-expired-grace-ended-banner"
                        icon={<Clock size={18} className="text-amber-600" />}
                        title={t('voucher.expiredCourtesyTitle', 'Gültigkeitsdatum überschritten')}
                    >
                        <p className="text-xs leading-relaxed">
                            {t('voucher.expiredCourtesyEndedDesc', {
                                days: details.expiredDays ?? 0,
                                defaultValue:
                                    'Dieser Gutschein ist seit {{days}} Tagen abgelaufen. Die 180-tägige Kulanzfrist ist abgelaufen, sodass er nicht mehr eingelöst werden kann.',
                            })}
                        </p>
                    </AlertBanner>
                )}

                {creatorMarketPerson && (
                    <div
                        data-testid="voucher-creator-market-banner"
                        className="p-3.5 rounded-2xl bg-emerald-50/70 border border-emerald-200 flex flex-wrap items-center justify-between gap-3"
                    >
                        <div className="flex items-center gap-2 text-xs text-emerald-900 font-medium">
                            <Store size={15} className="text-emerald-600 shrink-0" />
                            <span>
                                {creatorMarketPerson.activeAdsCount > 0
                                    ? t('voucher.creatorHasMarketOffers', {
                                          count: creatorMarketPerson.activeAdsCount,
                                          defaultValue:
                                              'Der Ersteller hat aktuell {{count}} aktive Angebote im Marktplatz.',
                                      })
                                    : t(
                                          'voucher.creatorHasMarketCard',
                                          'Visitenkarte des Erstellers im Marktplatz verfügbar.',
                                      )}
                            </span>
                        </div>
                        <button
                            type="button"
                            data-testid="voucher-creator-market-link"
                            onClick={() =>
                                state.navigate({
                                    view: 'marketplace',
                                    selectedDid: creatorMarketPerson.did,
                                })
                            }
                            className="px-3 py-1 rounded-xl bg-white border border-emerald-300 text-xs font-bold text-emerald-800 hover:bg-emerald-100/60 transition-colors cursor-pointer"
                        >
                            {t('voucher.viewCreatorOffersBtn', 'Angebote ansehen')}
                        </button>
                    </div>
                )}

                {state.claimFeedback && (
                    <AlertBanner
                        variant={state.claimFeedback.type}
                        onDismiss={() => state.setClaimFeedback(null)}
                    >
                        {state.claimFeedback.msg}
                    </AlertBanner>
                )}

                {state.claimPanelOpen && canClaimAtGuarantor && (
                    <GuarantorClaimPanel
                        details={details}
                        guarantorSignatures={guarantorSignatures}
                        allowPartialTransfers={allowPartialTransfers}
                        config={state.config}
                        protectAction={state.protectAction}
                        findMatchingStandardToml={state.findMatchingStandardToml}
                        onClose={() => state.setClaimPanelOpen(false)}
                        onFeedback={state.setClaimFeedback}
                        onRefreshDetails={state.refreshDetails}
                    />
                )}

                <div className="grid grid-cols-1 lg:grid-cols-3 gap-6">
                    <div className="lg:col-span-2 space-y-6">
                        <CreatorSection
                            creator={voucher.creator}
                            trustStatus={state.trustStatus}
                            isOwnVoucher={isOwnVoucher}
                            isContact={state.contacts.some((c) =>
                                isExactSameUserId(c.did, voucher.creator.id),
                            )}
                            onManageContact={() => {
                                state.setPendingContactDID(voucher.creator.id);
                                state.setExistingContact(
                                    findContactByDid(state.contacts, voucher.creator.id) || null,
                                );
                                state.setShowContactDialog(true);
                            }}
                        />
                        <PolicySection description={standardDescription} footnote={standardFootnote} />
                        <TimelineSection
                            signatures={voucher.signatures}
                            transactions={voucher.transactions}
                            displayCurrency={details.displayCurrency}
                            onRemoveSignature={state.setShowRemoveSignatureModal}
                            voucherStatus={details.status}
                            isOwnVoucher={isOwnVoucher}
                        />
                    </div>

                    <div className="space-y-6">
                        {!isOwnVoucher && !details.trust?.blockedByOffender && (
                            <Card
                                className="border-none shadow-premium"
                                header={
                                    <div className="flex items-center justify-between w-full">
                                        <div className="flex items-center gap-2">
                                            <Shield size={16} className="text-theme-primary" />
                                            <span className="font-black text-xs uppercase tracking-widest">
                                                {t('voucher.trustCardTitle')}
                                            </span>
                                        </div>
                                        <HelpIcon topic="voucherTrust" size={13} />
                                    </div>
                                }
                            >
                                <div className="text-xs">
                                    {details.trust &&
                                    details.trust.shortestHops != null &&
                                    details.trust.trustPercent > 0 ? (() => {
                                        const pathContent = (
                                            <>
                                                <p className="text-[10px] font-black uppercase text-theme-light mb-1.5">
                                                    {t('voucher.trustPathLabel')}
                                                </p>
                                                <p className="font-medium text-theme-secondary flex items-center flex-wrap gap-1 leading-relaxed">
                                                    {[
                                                        t('voucher.trustPathYou'),
                                                        ...(details.trust.bestPathNames || []),
                                                        `${voucher.creator.firstName || ''} ${voucher.creator.lastName || ''}`.trim() ||
                                                            t('voucher.trustPathIssuer'),
                                                    ].map((entry, idx) => (
                                                        <Fragment key={`${idx}-${entry}`}>
                                                            {idx > 0 ? ' → ' : null}
                                                            {entry.startsWith('did:') || entry.includes('@did:') ? (
                                                                <Advanced
                                                                    fallback={t('contacts.unknownPerson', 'Unbekannte Person')}
                                                                >
                                                                    {entry}
                                                                </Advanced>
                                                            ) : (
                                                                entry
                                                            )}
                                                        </Fragment>
                                                    ))}
                                                </p>
                                            </>
                                        );
                                        return details.trust.targetNodeKey ? (
                                            <button
                                                type="button"
                                                data-testid="voucher-trust-atlas-link"
                                                onClick={() => openTrustTargetInAtlas({ navigate }, details.trust)}
                                                title={t('wotAtlas.openInAtlas', 'Im Netzwerk-Atlas anzeigen')}
                                                aria-label={`${t('voucher.trustPathLabel')} – ${t('wotAtlas.openInAtlas', 'Im Netzwerk-Atlas anzeigen')}`}
                                                className="w-full text-left rounded-lg -mx-1.5 px-1.5 py-1 hover:bg-theme-subtle/20 transition-colors cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-theme-primary/40"
                                            >
                                                {pathContent}
                                            </button>
                                        ) : (
                                            <div>{pathContent}</div>
                                        );
                                    })() : details.trust?.isDirectVerifiedHuman ? (
                                        <p
                                            data-testid="voucher-trust-verified-human-hint"
                                            className="text-theme-secondary text-xs leading-relaxed"
                                        >
                                            {t('voucher.trustBadgeVerifiedHumanNote')}
                                        </p>
                                    ) : (
                                        <p className="text-theme-light italic text-xs leading-relaxed">
                                            {t('voucher.trustNoPathHint')}
                                        </p>
                                    )}
                                </div>
                            </Card>
                        )}

                        <Card
                            className="border-none shadow-premium"
                            header={
                                <div className="flex items-center gap-2">
                                    <Info size={16} className="text-theme-primary" />
                                    <span className="font-black text-xs uppercase tracking-widest">
                                        {t('voucher.detailsHeader')}
                                    </span>
                                </div>
                            }
                        >
                            <div className="space-y-6">
                                <Advanced>
                                    <InfoRow label={t('voucher.idLabel')} icon={Shield}>
                                        <TechId value={voucher.voucherId} kind="voucher" />
                                    </InfoRow>
                                </Advanced>
                                <InfoRow label={t('voucher.issueDateLabel')} icon={Clock}>
                                    {formatDateTime(voucher.creationDate)}
                                </InfoRow>
                                <InfoRow label={t('voucher.validUntilLabel')} icon={AlertCircle}>
                                    {formatDateTime(voucher.validUntil || undefined)}
                                </InfoRow>
                                {(() => {
                                    const protectionKind = resolveVoucherProtectionKind({
                                        isTestVoucher: details.isTestVoucher,
                                        hasLayer2Anchor: Boolean(voucher.layer2Anchor),
                                        l2BackendKind: details.l2BackendKind,
                                        pastL2Retention: Boolean(details.pastL2Retention),
                                    });
                                    if (!protectionKind) return null;
                                    const ProtectionIcon =
                                        protectionKind === 'offline_only'
                                            ? WifiOff
                                            : protectionKind === 'protection_expired'
                                              ? Clock
                                              : ShieldCheck;
                                    return (
                                        <div data-testid="voucher-details-protection-row">
                                            <InfoRow
                                                label={
                                                    <span className="inline-flex items-center gap-1.5">
                                                        <span>{t('voucher.details.protectionLabel')}</span>
                                                        <HelpIcon topic="l2Protection" size={13} />
                                                    </span>
                                                }
                                                icon={ProtectionIcon}
                                            >
                                                <div className="space-y-0.5">
                                                    {protectionKind === 'online_postbox' && (
                                                        <>
                                                            <p
                                                                className={`font-bold ${
                                                                    statusInfo.id === 'archived'
                                                                        ? 'text-theme-secondary'
                                                                        : 'text-emerald-700'
                                                                }`}
                                                            >
                                                                {statusInfo.id === 'archived'
                                                                    ? t('voucher.details.protectionOnlineArchived')
                                                                    : t('voucher.details.protectionOnlineActive')}
                                                            </p>
                                                            {details.protectionServiceHost && (
                                                                <p
                                                                    data-testid="voucher-details-protection-host"
                                                                    className="text-[11px] text-theme-light font-medium break-all"
                                                                >
                                                                    {t('voucher.details.protectionViaPostbox', {
                                                                        service: details.protectionServiceHost,
                                                                    })}
                                                                </p>
                                                            )}
                                                        </>
                                                    )}
                                                    {protectionKind === 'notary_cell' && (
                                                        <p
                                                            className={`font-bold ${
                                                                statusInfo.id === 'archived'
                                                                    ? 'text-theme-secondary'
                                                                    : 'text-indigo-700'
                                                            }`}
                                                        >
                                                            {statusInfo.id === 'archived'
                                                                ? t('voucher.details.protectionNotaryArchived')
                                                                : t('voucher.details.protectionNotaryActive')}
                                                        </p>
                                                    )}
                                                    {protectionKind === 'protection_expired' && (
                                                        <>
                                                            <p className="font-bold text-amber-800">
                                                                {t('voucher.details.protectionExpired')}
                                                            </p>
                                                            <p className="text-[11px] text-theme-light font-medium leading-snug">
                                                                {t('voucher.details.protectionExpiredDesc')}
                                                            </p>
                                                        </>
                                                    )}
                                                    {protectionKind === 'offline_only' && (
                                                        <>
                                                            <p className="font-bold text-slate-700">
                                                                {t('voucher.details.protectionOfflineOnly')}
                                                            </p>
                                                            <p className="text-[11px] text-theme-light font-medium leading-snug">
                                                                {t('voucher.details.protectionOfflineOnlyDesc')}
                                                            </p>
                                                        </>
                                                    )}
                                                </div>
                                            </InfoRow>
                                        </div>
                                    );
                                })()}
                                {voucher.requiredSignatures &&
                                    Object.keys(voucher.requiredSignatures).length > 0 &&
                                    signatureProgress.summary && (
                                        <InfoRow
                                            label={t(
                                                'voucher.details.requiredSignaturesLabel',
                                                'Required signatures',
                                            )}
                                            icon={FileSignature}
                                        >
                                            <span data-testid="voucher-details-required-signatures">
                                                {signatureProgress.summary}
                                            </span>
                                        </InfoRow>
                                    )}
                                <div className="pt-4 border-t border-theme-subtle/30 grid grid-cols-2 gap-4">
                                    <div className="text-center p-3 bg-theme-subtle/10 rounded-2xl">
                                        <p className="text-[9px] font-black uppercase text-theme-light mb-1">
                                            {t('voucher.divisibleLabel')}
                                        </p>
                                        <p className="text-xs font-bold">
                                            {allowPartialTransfers
                                                ? t('voucher.divisibleYes')
                                                : t('voucher.divisibleNo')}
                                        </p>
                                    </div>
                                    <div className="text-center p-3 bg-theme-subtle/10 rounded-2xl">
                                        <p className="text-[9px] font-black uppercase text-theme-light mb-1">
                                            {t('voucher.collateralLabel')}
                                        </p>
                                        <p className="text-xs font-bold" data-testid="voucher-collateral-value">
                                            {(() => {
                                                const assetAmount = voucher.collateral?.amount?.trim();
                                                if (assetAmount) {
                                                    return `${assetAmount} ${voucher.collateral?.abbreviation || voucher.collateral?.unit || ''}`.trim();
                                                }
                                                const allGuarantorCount = (voucher.signatures || []).filter(
                                                    (s) => s.role?.toLowerCase() === 'guarantor',
                                                ).length;
                                                if (allGuarantorCount > 0) {
                                                    return t('voucher.collateralPersonalGuaranteeCount', {
                                                        count: allGuarantorCount,
                                                    });
                                                }
                                                const collateralType =
                                                    voucher.collateral?.collateralType ||
                                                    matchedStandard?.immutable?.blueprint?.collateralType;
                                                if (collateralType === 'personal_guarantee') {
                                                    return t('voucher.collateralPersonalGuaranteePending');
                                                }
                                                return t('voucher.noCollateral');
                                            })()}
                                        </p>
                                    </div>
                                </div>
                            </div>
                        </Card>

                        {details.onlineProtectionSunsetAt != null && details.onlineProtectionSunsetAt > 0 && (
                            <p
                                data-testid="voucher-l2-sunset-notice"
                                className="px-3.5 py-2.5 rounded-2xl bg-sky-50/80 border border-sky-200 text-xs text-sky-900 leading-relaxed"
                            >
                                {t('voucher.l2SunsetNotice', {
                                    date: formatUtcCalendarDate(details.onlineProtectionSunsetAt),
                                    defaultValue:
                                        'Online-Schutz aktiv bis {{date}} (danach weiterhin offline nutzbar — bei Bedarf vorher einlösen oder umtauschen).',
                                })}
                            </p>
                        )}

                        {Boolean(voucher.layer2Anchor) &&
                            (state.l2Status?.status === 'offline' ||
                                state.l2Status?.status === 'no_servers' ||
                                state.l2Status?.status === 'inconclusive') && (
                                <AlertBanner
                                    variant="warning"
                                    data-testid="voucher-l2-unreachable-banner"
                                    icon={<AlertCircle size={18} className="text-amber-600" />}
                                    title={t(
                                        'voucher.l2UnreachableTitle',
                                        'Online-Absicherung derzeit nicht erreichbar'
                                    )}
                                >
                                    <div className="space-y-2.5 text-xs leading-relaxed">
                                        <p>{t('voucher.l2UnreachableDesc')}</p>
                                        <ul className="list-disc pl-4 space-y-1">
                                            <li>{t('voucher.l2UnreachableStepRetry')}</li>
                                            <li>{t('voucher.l2UnreachableStepOffline')}</li>
                                            <li>{t('voucher.l2UnreachableStepExchange')}</li>
                                        </ul>
                                        <div className="flex flex-wrap gap-2 pt-1">
                                            <button
                                                type="button"
                                                data-testid="voucher-l2-recheck-btn"
                                                disabled={state.isCheckingL2}
                                                onClick={state.handleCheckL2Status}
                                                className="px-3 py-1.5 rounded-xl text-xs font-bold bg-white/90 hover:bg-white text-amber-900 border border-amber-300 transition-colors disabled:opacity-50 cursor-pointer"
                                            >
                                                {state.isCheckingL2
                                                    ? t('voucher.checkingL2Status')
                                                    : t('voucher.l2UnreachableRecheckBtn')}
                                            </button>
                                            {canRedeemAtIssuer && (
                                                <button
                                                    type="button"
                                                    data-testid="voucher-l2-return-issuer-btn"
                                                    onClick={() =>
                                                        state.navigate({
                                                            view: 'send_vouchers',
                                                            initialRecipientId: voucher.creator.id,
                                                            initialVoucherId: details.localInstanceId,
                                                            initialNote: t('voucher.l2UnreachableReturnNote', {
                                                                voucherId: voucher.voucherId.slice(0, 8),
                                                            }),
                                                        })
                                                    }
                                                    className="px-3 py-1.5 rounded-xl text-xs font-bold bg-amber-600 hover:bg-amber-700 text-white transition-colors cursor-pointer"
                                                >
                                                    {t('voucher.l2UnreachableReturnIssuerBtn')}
                                                </button>
                                            )}
                                        </div>
                                    </div>
                                </AlertBanner>
                            )}

                        {canDeleteUnusedVoucher && (
                            <div className="pt-2 flex justify-end">
                                <button
                                    type="button"
                                    data-testid="delete-unused-voucher-btn"
                                    disabled={state.isDeletingVoucher}
                                    onClick={() => state.setShowDeleteVoucherModal(true)}
                                    className="inline-flex items-center gap-1.5 px-3 py-1.5 rounded-xl text-xs font-bold text-rose-600 hover:text-rose-700 hover:bg-rose-50 border border-rose-200/80 transition-colors cursor-pointer disabled:opacity-50"
                                >
                                    <Trash2 size={14} />
                                    <span>
                                        {statusInfo.id === 'incomplete'
                                            ? t('voucher.deleteDraftBtn')
                                            : t('voucher.deleteUnusedBtn')}
                                    </span>
                                </button>
                            </div>
                        )}
                    </div>
                </div>
            </div>

            <VoucherDetailsModals
                voucherId={voucherId}
                voucher={voucher}
                config={state.config}
                contacts={state.contacts}
                protectAction={state.protectAction}
                showExportModal={state.showExportModal}
                missingSignaturesSummary={guarantorProgress}
                onCloseExportModal={() => state.setShowExportModal(false)}
                onConfigRefresh={state.setConfig}
                onAskSaved={(res) => {
                    if (res.path) {
                        state.setSavedAskFilePath(res.path);
                    } else if (res.shared) {
                        state.setSignatureImportFeedback({
                            type: 'success',
                            msg: t('voucher.askSharedSuccessDesc'),
                        });
                    } else if (res.downloaded) {
                        state.setSignatureImportFeedback({
                            type: 'success',
                            msg: t('voucher.askSavedSuccessTitle'),
                        });
                    }
                }}
                pendingSigImport={state.pendingSigImport}
                sigContainerPassword={state.sigContainerPassword}
                sigPasswordError={state.sigPasswordError}
                onSigContainerPasswordChange={state.setSigContainerPassword}
                onSigPasswordError={state.setSigPasswordError}
                onExecuteSigAttachment={state.executeSignatureAttachment}
                onCancelSigImport={() => {
                    state.setPendingSigImport(null);
                    state.setSigContainerPassword('');
                    state.setSigPasswordError('');
                }}
                showContactDialog={state.showContactDialog}
                pendingContactDID={state.pendingContactDID}
                existingContact={state.existingContact}
                onCloseContactDialog={() => {
                    state.setShowContactDialog(false);
                    state.setPendingContactDID(null);
                    state.setExistingContact(null);
                }}
                onContactsUpdated={state.setContacts}
                onRefreshDetails={state.refreshDetails}
                showRemoveSignatureModal={state.showRemoveSignatureModal}
                isRemovingSignature={state.isRemovingSignature}
                onConfirmRemoveSignature={state.handleRemoveSignature}
                onCancelRemoveSignature={() => state.setShowRemoveSignatureModal(null)}
                showDeleteVoucherModal={state.showDeleteVoucherModal}
                isDeletingVoucher={state.isDeletingVoucher}
                deleteVoucherTitle={deleteVoucherTitle}
                deleteVoucherDescription={deleteVoucherDescription}
                onConfirmDeleteVoucher={() => { void state.handleDeleteVoucher(); }}
                onCancelDeleteVoucher={() => state.setShowDeleteVoucherModal(false)}
            />
        </PageLayout>
    );
}
