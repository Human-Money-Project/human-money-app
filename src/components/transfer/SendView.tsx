// src/components/transfer/SendView.tsx
import { useEffect, useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Shield, Edit3, AlertTriangle, RefreshCw, CreditCard } from 'lucide-react';
import { Button } from '../ui/Button';
import { Input } from '../ui/Input';
import { HelpIcon } from '../ui/HelpIcon';
import { PageLayout } from '../ui/PageLayout';
import { AlertBanner } from '../ui/AlertBanner';
import { Advanced } from '../ui/Advanced';
import { Disclosure } from '../ui/Disclosure';
import { TechId } from '../ui/TechId';
import { UserAvatar } from '../ui/UserAvatar';
import { RecipientSelector } from '../send/RecipientSelector';
import { PrivacyToggle } from '../send/PrivacyToggle';
import { AssetInventory } from '../send/AssetInventory';
import { useSendTransfer } from './useSendTransfer';
import { SendConfirmPanel } from './SendConfirmPanel';
import { extractHumocoDeepLink, parseHumocoInput } from '../../utils/humocoUri';
import { evaluateWalletSyncAlert } from '../../utils/walletSyncAlert';
import { formatAmount, getDecimalFractionLength, sumExactDecimalStrings } from '../../utils/format';

export interface SendViewProps {
    initialRecipientId?: string;
    initialVoucherId?: string;
    initialNote?: string;
    initialPaymentUri?: string;
    initialRecipientGeo?: string[];
    initialEphemeralWotList?: string;
    initialPaymentRequestMsgId?: string;
}

export function SendView({
    initialRecipientId,
    initialVoucherId,
    initialNote,
    initialPaymentUri,
    initialRecipientGeo,
    initialEphemeralWotList,
    initialPaymentRequestMsgId,
}: SendViewProps = {}) {
    const { t } = useTranslation();
    const flow = useSendTransfer({
        initialRecipientId,
        initialVoucherId,
        initialNote,
        initialPaymentUri,
        initialRecipientGeo,
        initialEphemeralWotList,
        initialPaymentRequestMsgId,
    });
    const { state, dispatch } = flow;
    const [moreOptionsOpen, setMoreOptionsOpen] = useState(false);

    const needsPrivacyAction =
        flow.detectedPrivacy === 'incompatible' ||
        state.privacyError ||
        (flow.detectedPrivacy === 'flexible' &&
            Boolean(flow.appConfig) &&
            (flow.appConfig?.securityPolicy.privacyDefault === 'ask' || state.privacyMode === null));

    useEffect(() => {
        if (!state.privacyError) return;
        const timer = setTimeout(() => {
            document.getElementById('privacyMode')?.scrollIntoView?.({ behavior: 'smooth', block: 'center' });
        }, 0);
        return () => clearTimeout(timer);
    }, [state.privacyError]);

    const showEmptyBalanceState =
        flow.isDataLoaded && flow.availableVouchers.length === 0 && !flow.courtesyRedeemMeta;
    const availableAmountsByKey = useMemo(() => {
        const grouped = new Map<string, { stdUuid: string; amounts: string[] }>();
        for (const v of flow.availableVouchers) {
            const statusKey =
                typeof v.status === 'string'
                    ? v.status.toLowerCase()
                    : (Object.keys(v.status || {})[0] || '').toLowerCase();
            if (statusKey !== 'active') continue;
            const key = `${v.voucherStandardUuid}:${v.isTestVoucher}`;
            const entry = grouped.get(key) ?? { stdUuid: v.voucherStandardUuid, amounts: [] };
            entry.amounts.push(v.currentAmount);
            grouped.set(key, entry);
        }
        const out: Record<string, string> = {};
        for (const [k, { stdUuid, amounts }] of grouped.entries()) {
            const sum = sumExactDecimalStrings(amounts);
            const stdScale = flow.uuidToPrecisionMap.get(stdUuid) ?? 4;
            const decimals = Math.min(
                18,
                Math.max(stdScale > 0 ? Math.min(stdScale, 2) : 0, getDecimalFractionLength(sum.exact, true)),
            );
            out[k] = formatAmount(sum.exact, decimals);
        }
        return out;
    }, [flow.availableVouchers, flow.uuidToPrecisionMap]);
    const activeSendClass = useMemo(() => {
        const selectedUuid = state.selectedStandardId
            ? flow.standardIdToUuidMap.get(state.selectedStandardId) || state.selectedStandardId
            : null;
        if (selectedUuid) {
            const matched = flow.activeAssetClasses.find(
                (c) =>
                    c.standardUuid === selectedUuid &&
                    (state.selectedIsTest === null || c.isTestVoucher === state.selectedIsTest),
            );
            if (matched) return matched;
        }
        return (
            flow.activeAssetClasses.find((c) => !c.isTestVoucher) ??
            flow.activeAssetClasses[0] ??
            null
        );
    }, [
        state.selectedStandardId,
        state.selectedIsTest,
        flow.standardIdToUuidMap,
        flow.activeAssetClasses,
    ]);
    const syncAlertSummary = evaluateWalletSyncAlert(flow.appConfig?.lifecycle, t);

    return (
        <PageLayout
            onBack={flow.goBack}
        >
            <div className="max-w-xl mx-auto space-y-5 pb-16">
                {!showEmptyBalanceState && flow.paymentRequestSuccessMsg && (
                    <AlertBanner variant="success">{flow.paymentRequestSuccessMsg}</AlertBanner>
                )}

                {state.feedbackMsg && (
                    <AlertBanner variant="error">{state.feedbackMsg}</AlertBanner>
                )}

                {syncAlertSummary.isSpendBlocked && (
                    <div className="p-4 rounded-2xl bg-amber-50 border border-amber-200 text-amber-900 text-xs space-y-2 mb-4">
                        <div className="flex items-center gap-2 font-bold text-amber-800">
                            <AlertTriangle size={16} className="shrink-0" />
                            <span>{syncAlertSummary.title}</span>
                        </div>
                        <p className="leading-relaxed">
                            {syncAlertSummary.description || t('transfer.pendingL2ReconciliationDesc')}
                        </p>
                        {syncAlertSummary.needsL2Reconcile && (
                            <Button
                                variant="secondary"
                                size="sm"
                                disabled={flow.isReconcilingL2}
                                onClick={flow.handleReconcileL2}
                                className="w-full mt-1"
                            >
                                <RefreshCw
                                    size={14}
                                    className={flow.isReconcilingL2 ? 'animate-spin mr-2' : 'mr-2'}
                                />
                                {flow.isReconcilingL2
                                    ? t('profile.backupRestoreReconcilingL2')
                                    : t('profile.backupRestoreReconcileL2Btn')}
                            </Button>
                        )}
                    </div>
                )}

                {showEmptyBalanceState ? (
                    <div
                        data-testid="send-empty-balance-card"
                        className="text-center py-10 px-6 bg-white border border-theme-subtle rounded-3xl shadow-sm space-y-4"
                    >
                        <div className="mx-auto w-14 h-14 rounded-2xl bg-slate-50 border border-theme-subtle/70 flex items-center justify-center text-slate-400">
                            <CreditCard size={28} />
                        </div>
                        <div className="space-y-1.5 max-w-md mx-auto">
                            <h2 className="text-sm font-black uppercase tracking-wider text-theme-secondary">
                                {t('transfer.inventoryDepleted')}
                            </h2>
                            <p className="text-xs text-theme-light leading-relaxed">
                                {flow.pendingReconciliationCount > 0
                                    ? t('error.validation.voucherPendingReconciliation')
                                    : t(
                                          'transfer.noVouchersEmptyDesc',
                                          'Du hast aktuell noch keine ausgabefähigen Gutscheine. Du kannst selbst einen Gutschein erstellen oder Gutscheine von anderen empfangen.',
                                      )}
                            </p>
                        </div>
                        <div className="flex flex-wrap items-center justify-center gap-2.5 pt-1">
                            <Button
                                type="button"
                                variant="primary"
                                size="sm"
                                onClick={() => flow.navigate({ view: 'create_voucher' })}
                            >
                                {t('voucher.create')}
                            </Button>
                            <Button
                                type="button"
                                variant="outline"
                                size="sm"
                                onClick={() => flow.navigate({ view: 'receive_bundle' })}
                            >
                                {t('transfer.receive')}
                            </Button>
                        </div>
                    </div>
                ) : (
                <div className="space-y-5">
                    <RecipientSelector
                        recipientId={state.recipientId}
                        onRecipientChange={(e) => {
                            const rawVal = e.target.value;
                            const parsed = parseHumocoInput(rawVal);
                            if (parsed || extractHumocoDeepLink(rawVal)?.toLowerCase().startsWith('humoco://pay')) {
                                void flow.handleApplyRawCode(rawVal);
                                return;
                            }
                            const val = rawVal.replace(/\s+/g, '');
                            e.target.value = val;
                            flow.setRecipient(val);
                        }}
                        onApplyRawCode={flow.handleApplyRawCode}
                        onSelectContact={(c) => flow.setRecipient(c.did)}
                        contacts={flow.contacts}
                        trustStatus={flow.trustStatus}
                        recipientError={state.recipientError}
                        onClearRecipient={flow.clearRecipient}
                    />

                    <AssetInventory
                        filteredVouchers={flow.filteredVouchers}
                        activeAssetClasses={flow.activeAssetClasses}
                        availableAmountsByKey={availableAmountsByKey}
                        selectedStandardId={state.selectedStandardId}
                        selectedIsTest={state.selectedIsTest}
                        onStandardSelect={flow.handleStandardSelect}
                        targetAmountStr={state.targetAmountStr}
                        onTargetAmountChange={flow.handleTargetAmountChange}
                        amountHint={flow.amountHint}
                        maxAvailableAmount={flow.maxAvailableAmount}
                        selection={flow.selectedMap}
                        selectionMode={flow.selectionMode}
                        onVoucherToggle={flow.handleVoucherToggle}
                        onAmountChange={flow.handleAmountChange}
                        uuidToPrecisionMap={flow.uuidToPrecisionMap}
                        standardIdToUuidMap={flow.standardIdToUuidMap}
                        currentPlan={flow.currentPlan}
                        recipientSelected={state.recipientId.trim().length >= 10}
                        recipientKey={state.recipientId.trim()}
                        isResolvingRecipient={flow.isResolvingCard}
                        isSortedByPlan={flow.isSortedByPlan}
                        hasOffenderVouchersInClass={flow.hasOffenderVouchersInClass}
                        hasSelectedOffenderVoucher={flow.hasSelectedOffenderVoucher}
                        roundUpAnchor={flow.roundUpAnchor}
                        activeRoundUpSummary={flow.activeRoundUpSummary}
                        suppressOfflineNotice={Boolean(flow.courtesyRedeemMeta)}
                        onSelectRoundUp={flow.handleSelectRoundUp}
                        onCreateVoucher={() => flow.navigate({ view: 'create_voucher' })}
                        onReceiveVoucher={() => flow.navigate({ view: 'receive_bundle' })}
                    />

                    <div className="bg-white border border-theme-subtle rounded-2xl px-4 py-3 shadow-xs space-y-1.5">
                        <label
                            htmlFor="transfer-note-input"
                            className="text-[10px] font-black text-theme-light uppercase tracking-widest block"
                        >
                            {t('transfer.transactionNote')}
                        </label>
                        <Input
                            id="transfer-note-input"
                            value={state.notes}
                            onChange={(e) => dispatch({ type: 'SET_NOTES', notes: e.target.value })}
                            placeholder={t('transfer.notePlaceholder')}
                            aria-label={t('transfer.transactionNote')}
                            className="rounded-xl text-sm"
                        />
                    </div>

                    {needsPrivacyAction && (
                        <PrivacyToggle
                            privacyMode={state.privacyMode}
                            onPrivacyChange={(mode) => dispatch({ type: 'SET_PRIVACY', mode })}
                            privacyRules={{
                                mode: flow.detectedPrivacy,
                                forced:
                                    flow.detectedPrivacy === 'stealth' ||
                                    flow.detectedPrivacy === 'public',
                            }}
                            privacyError={state.privacyError}
                        />
                    )}

                    <Disclosure
                        open={moreOptionsOpen}
                        onOpenChange={setMoreOptionsOpen}
                        title={t('transfer.moreOptionsTitle')}
                        indicatorDot={flow.sendCardOverride !== null || !state.sendProfileName}
                        toggleTestId="send-more-options-toggle"
                        className="border border-theme-subtle rounded-2xl overflow-hidden bg-white/50"
                        buttonClassName="w-full flex items-center justify-between gap-3 px-4 py-3 bg-slate-50/70 hover:bg-slate-100/70 transition-colors text-left cursor-pointer text-xs font-bold text-theme-secondary"
                        contentClassName="p-4 border-t border-theme-subtle bg-white"
                    >
                        <div className="space-y-4">
                            {!flow.isEditingSender ? (
                                <div className="flex items-center justify-between gap-3 bg-slate-50/80 border border-theme-subtle rounded-2xl px-4 py-3">
                                    <div className="flex items-center gap-3 min-w-0">
                                        <UserAvatar
                                            size={28}
                                            name={
                                                state.sendProfileName
                                                    ? state.customSenderName || flow.ownUserId || 'sender'
                                                    : 'anonymous'
                                            }
                                        />
                                        <div className="min-w-0 flex items-baseline gap-2 flex-wrap">
                                            <span className="text-[10px] font-black uppercase tracking-widest text-theme-light shrink-0">
                                                {t('transfer.senderNameLabel')}:
                                            </span>
                                            <span className="text-sm font-bold text-theme-secondary truncate">
                                                {state.sendProfileName
                                                    ? state.customSenderName.trim() ||
                                                      flow.profileName?.trim() ||
                                                      t('transfer.noSenderNameProvided')
                                                    : t('transfer.anonymous')}
                                            </span>
                                        </div>
                                    </div>
                                    <div className="flex items-center gap-1 shrink-0">
                                        <HelpIcon topic="senderName" size={14} />
                                        <button
                                            type="button"
                                            data-testid="edit-sender-name-btn"
                                            onClick={() => flow.setIsEditingSender(true)}
                                            aria-label={t('common.edit')}
                                            title={t('common.edit')}
                                            className="p-1.5 text-theme-light hover:text-theme-primary hover:bg-theme-primary/5 rounded-xl transition-colors cursor-pointer"
                                        >
                                            <Edit3 size={15} />
                                        </button>
                                    </div>
                                </div>
                            ) : (
                                <div className="bg-white border border-theme-primary/30 rounded-2xl p-4 space-y-3">
                                    <div className="flex items-center justify-between gap-2 flex-wrap">
                                        <div className="flex items-center gap-1.5">
                                            <span className="text-[10px] font-black uppercase tracking-widest text-theme-primary">
                                                {t('transfer.senderNameLabel')}
                                            </span>
                                            <HelpIcon topic="senderName" size={14} />
                                        </div>
                                        <div className="flex items-center gap-3">
                                            <label className="inline-flex items-center gap-1.5 text-[11px] font-semibold text-theme-light hover:text-theme-secondary cursor-pointer select-none">
                                                <input
                                                    type="checkbox"
                                                    checked={!state.sendProfileName}
                                                    onChange={(e) =>
                                                        dispatch({
                                                            type: 'TOGGLE_PROFILE_NAME',
                                                            value: !e.target.checked,
                                                        })
                                                    }
                                                    className="rounded border-slate-300 accent-theme-primary h-3.5 w-3.5 cursor-pointer"
                                                />
                                                <span>{t('transfer.sendAnonymously')}</span>
                                            </label>
                                            <Button
                                                type="button"
                                                size="xs"
                                                variant="secondary"
                                                onClick={() => flow.setIsEditingSender(false)}
                                                data-testid="save-sender-name-btn"
                                            >
                                                {t('common.done')}
                                            </Button>
                                        </div>
                                    </div>
                                    {state.sendProfileName ? (
                                        <div className="flex items-center gap-3">
                                            <UserAvatar
                                                size={30}
                                                name={state.customSenderName || flow.ownUserId || 'sender'}
                                            />
                                            <Input
                                                value={state.customSenderName}
                                                onChange={(e) =>
                                                    dispatch({ type: 'SET_SENDER_NAME', name: e.target.value })
                                                }
                                                placeholder={t('transfer.senderNamePlaceholder')}
                                                className="bg-white border-slate-200 text-sm font-bold rounded-xl py-2 px-3"
                                            />
                                        </div>
                                    ) : (
                                        <div className="flex items-center gap-2.5 py-1.5 px-3 bg-slate-50 border border-slate-200/60 rounded-xl text-xs text-slate-500">
                                            <Shield size={15} className="text-slate-400 shrink-0" />
                                            <span>{t('transfer.anonymousHint')}</span>
                                        </div>
                                    )}
                                    <Advanced>
                                        {flow.ownUserId && <TechId value={flow.ownUserId} kind="did" />}
                                    </Advanced>
                                </div>
                            )}

                            {flow.hasPublishedCard ? (
                                <div className="flex items-start gap-3 p-3.5 bg-white border border-theme-subtle rounded-2xl">
                                    <input
                                        type="checkbox"
                                        id="sendCardToggle"
                                        checked={
                                            flow.sendCardOverride !== null
                                                ? flow.sendCardOverride
                                                : (flow.appConfig?.uiPreferences.marketSendCardOnPayment ?? false)
                                        }
                                        onChange={(e) => flow.setSendCardOverride(e.target.checked)}
                                        className="mt-0.5 rounded border-theme-subtle text-theme-primary focus:ring-theme-primary"
                                    />
                                    <div className="flex-1">
                                        <label
                                            htmlFor="sendCardToggle"
                                            className="text-xs font-bold text-theme-secondary block cursor-pointer"
                                        >
                                            {t('transfer.sendCardTitle')}
                                        </label>
                                        <p className="text-[11px] text-theme-light mt-0.5">
                                            {t('transfer.sendCardDesc')}
                                        </p>
                                    </div>
                                </div>
                            ) : (
                                <div className="p-3 bg-slate-50 border border-theme-subtle/60 rounded-2xl text-[11px] text-theme-light flex flex-col sm:flex-row sm:items-center justify-between gap-2">
                                    <span>{t('transfer.sendCardNoCardNotice')}</span>
                                    <button
                                        type="button"
                                        onClick={() =>
                                            flow.navigate({
                                                view: 'marketplace',
                                                initialTab: 'mine',
                                                initialOpenEditor: true,
                                            })
                                        }
                                        className="text-xs text-theme-primary hover:underline shrink-0 self-start sm:self-auto p-0 h-auto font-medium"
                                    >
                                        {t('transfer.openMarketplace')}
                                    </button>
                                </div>
                            )}

                            {!needsPrivacyAction && (
                                <Advanced>
                                    <PrivacyToggle
                                        privacyMode={state.privacyMode}
                                        onPrivacyChange={(mode) => dispatch({ type: 'SET_PRIVACY', mode })}
                                        privacyRules={{
                                            mode: flow.detectedPrivacy,
                                            forced:
                                                flow.detectedPrivacy === 'stealth' ||
                                                flow.detectedPrivacy === 'public',
                                        }}
                                        privacyError={state.privacyError}
                                    />
                                </Advanced>
                            )}
                        </div>
                    </Disclosure>

                    {flow.hasMixedOnlineBackends && (
                        <AlertBanner
                            variant="warning"
                            data-testid="mixed-online-backends-banner"
                        >
                            {t(
                                'transfer.mixedOnlineBackendsBlocked',
                                'Gutscheine aus Online-Postfach und Notar-Zelle können nicht zusammen in einer Zahlung gemischt werden. Bitte sende sie in zwei getrennten Zahlungen.',
                            )}
                        </AlertBanner>
                    )}

                    {flow.courtesyRedeemMeta && (
                        <AlertBanner
                            variant="info"
                            data-testid="courtesy-redeem-banner"
                        >
                            {t('voucher.courtesyRedeemSendHint', {
                                days: flow.courtesyRedeemMeta.expiredDays,
                                defaultValue:
                                    'Kulanz-Rückgabe an den Ersteller: Dieser Gutschein ist seit {{days}} Tagen abgelaufen und kann nur noch vollständig direkt beim Ersteller eingelöst oder umgetauscht werden.',
                            })}
                        </AlertBanner>
                    )}

                    <SendConfirmPanel
                        recipientId={state.recipientId}
                        contacts={flow.contacts}
                        selectedMap={flow.selectedMap}
                        selectionStats={flow.selectionStats}
                        availableVouchers={flow.availableVouchers}
                        uuidToPrecisionMap={flow.uuidToPrecisionMap}
                        privacyMode={state.privacyMode}
                        isProcessing={state.isProcessing}
                        isPreviewPending={flow.isPreviewPending}
                        isDataLoaded={flow.isDataLoaded}
                        isSpendBlocked={flow.isSpendBlocked || flow.hasMixedOnlineBackends}
                        showConfirm={state.showConfirm}
                        confirmedSnapshot={flow.confirmedSnapshot}
                        defaultCurrency={
                            activeSendClass?.displayCurrency ??
                            flow.filteredVouchers[0]?.displayCurrency
                        }
                        defaultStandardUuid={
                            activeSendClass?.standardUuid ??
                            flow.filteredVouchers[0]?.voucherStandardUuid
                        }
                        defaultIsTestVoucher={
                            activeSendClass?.isTestVoucher ??
                            flow.filteredVouchers[0]?.isTestVoucher
                        }
                        defaultPrecision={
                            activeSendClass
                                ? (flow.uuidToPrecisionMap.get(activeSendClass.standardUuid) ?? 2)
                                : flow.filteredVouchers[0]
                                  ? (flow.uuidToPrecisionMap.get(flow.filteredVouchers[0].voucherStandardUuid) ?? 2)
                                  : 2
                        }
                        courtesyRedeemMeta={flow.courtesyRedeemMeta}
                        onPrepareTransfer={flow.handlePrepareTransfer}
                        onConfirmExecute={flow.executeTransfer}
                        onCancelConfirm={flow.closeConfirm}
                    />
                </div>
                )}
            </div>
        </PageLayout>
    );
}
