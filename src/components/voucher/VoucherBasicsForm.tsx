// src/components/voucher/VoucherBasicsForm.tsx

import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Coins, AlertCircle, AlertTriangle, FlaskConical, FileSignature, Clock, ShieldCheck, WifiOff, ChevronDown } from "lucide-react";
import { Card } from "../ui/Card";
import { Input } from "../ui/Input";
import { HelpIcon } from "../ui/HelpIcon";
import { Advanced } from "../ui/Advanced";
import { Disclosure } from "../ui/Disclosure";
import { VoucherStandardInfo, VoucherStandardDefinition, LockProtectionOverviewDto, LockServerItemDto } from "../../types";
import { getStandardShortSummary } from "../../hooks/useVoucherCreation";
import { parseStandardInfo } from "../../hooks/useParsedStandards";
import { translateSignatureRole } from "../../utils/signatureHints";
import { isSelectableLockServer } from "../../utils/voucherProtection";
import { formatIsoDuration } from "../../utils/standardI18n";
import {
    getUnitInputBounds,
    getValidityDurationBounds,
    validateValidityDuration,
} from "../../utils/validityDuration";

function extractServerHost(writeUrl: string): string {
    try {
        return new URL(writeUrl).host || writeUrl;
    } catch {
        return writeUrl;
    }
}

interface VoucherBasicsFormProps {
    standards: VoucherStandardInfo[];
    selectedStandardId: string;
    onStandardChange: (id: string) => void;
    amount: string;
    onAmountChange: (val: string) => void;
    validityValue: number;
    onValidityValueChange: (val: number) => void;
    validityUnit: "Y" | "M" | "D";
    onValidityUnitChange: (unit: "Y" | "M" | "D") => void;
    nonRedeemable: boolean;
    isTestOnlyLocked?: boolean;
    onNonRedeemableChange: (val: boolean) => void;
    allowOfflineOnly?: boolean;
    onAllowOfflineOnlyChange?: (val: boolean) => void;
    offlineOnlyConfirmRef?: React.RefObject<HTMLInputElement | null>;
    isLoading: boolean;
    errors: Record<string, boolean>;
    standardRef: React.RefObject<HTMLSelectElement | null>;
    amountRef: React.RefObject<HTMLInputElement | null>;
    validityRef?: React.RefObject<HTMLDivElement | null>;
    parsedStandard?: VoucherStandardDefinition | null;
    onManageStandards?: () => void;
    onSetupPostbox?: () => void;
    onRecheckLockServers?: () => void;
    isRecheckingLockServers?: boolean;
    lockOverview?: LockProtectionOverviewDto | null;
    isLoadingLockOverview?: boolean;
    requiredSignatures?: Record<string, number>;
    onRequiredSignaturesChange?: (val: Record<string, number>) => void;
    selectedLockPub?: string | null;
    onSelectedLockPubChange?: (pub: string | null) => void;
}

export function VoucherBasicsForm({
    standards,
    selectedStandardId,
    onStandardChange,
    amount,
    onAmountChange,
    validityValue,
    onValidityValueChange,
    validityUnit,
    onValidityUnitChange,
    nonRedeemable,
    isTestOnlyLocked = false,
    onNonRedeemableChange,
    allowOfflineOnly = false,
    onAllowOfflineOnlyChange,
    offlineOnlyConfirmRef,
    isLoading,
    errors,
    standardRef,
    amountRef,
    validityRef,
    parsedStandard,
    onManageStandards,
    onSetupPostbox,
    onRecheckLockServers,
    isRecheckingLockServers = false,
    lockOverview = null,
    isLoadingLockOverview = false,
    requiredSignatures = {},
    onRequiredSignaturesChange,
    selectedLockPub = null,
    onSelectedLockPubChange,
}: VoucherBasicsFormProps) {
    const { t, i18n } = useTranslation();
    const [isLockPickerOpen, setIsLockPickerOpen] = useState(false);
    const [isValidityOpen, setIsValidityOpen] = useState(false);
    const [hasRevealedValidity, setHasRevealedValidity] = useState(false);

    useEffect(() => {
        setHasRevealedValidity(false);
    }, [selectedStandardId]);

    useEffect(() => {
        if (errors.validity) {
            setIsValidityOpen(true);
            setHasRevealedValidity(true);
        }
    }, [errors.validity]);

    const additionalSignaturesRange = parsedStandard?.immutable?.issuance?.additionalSignaturesRange;
    const minGuarantors = additionalSignaturesRange && additionalSignaturesRange[0] !== undefined ? additionalSignaturesRange[0] : 0;
    const maxGuarantors = additionalSignaturesRange && additionalSignaturesRange[1] !== undefined ? additionalSignaturesRange[1] : 0;
    const allowedSignatureRoles = parsedStandard?.immutable?.issuance?.allowedSignatureRoles ?? [];
    const customRules = parsedStandard?.immutable?.customRules || {};
    const hasGenderMale = Object.values(customRules).some(r => r.expression?.includes("gender == '1'"));
    const hasGenderFemale = Object.values(customRules).some(r => r.expression?.includes("gender == '2'"));
    const shortSummary = getStandardShortSummary(
        parsedStandard,
        i18n.language || "de",
        amount,
        (name, unit) => t("voucher.basics.standardFallbackSummary", { name, unit })
    );
    const validityUnitLabel =
        validityValue === 1
            ? validityUnit === "Y"
                ? t("voucher.basics.year", "Jahr")
                : validityUnit === "M"
                  ? t("voucher.basics.month", "Monat")
                  : t("voucher.basics.day", "Tag")
            : validityUnit === "Y"
              ? t("voucher.basics.years")
              : validityUnit === "M"
                ? t("voucher.basics.months")
                : t("voucher.basics.days");

    const validityBounds = getValidityDurationBounds(parsedStandard);
    const validityCheck = validateValidityDuration(validityValue, validityUnit, validityBounds);
    const unitInputBounds = getUnitInputBounds(validityUnit, validityBounds);
    const formattedMinValidity = validityBounds.min
        ? formatIsoDuration(validityBounds.min.raw, t)
        : null;
    const formattedMaxValidity = validityBounds.max
        ? formatIsoDuration(validityBounds.max.raw, t)
        : null;
    const hasValidityError = Boolean(errors.validity || !validityCheck.valid);

    const validityRangeHint =
        formattedMinValidity && formattedMaxValidity
            ? t('voucher.basics.validityRangeHint', {
                  min: formattedMinValidity,
                  max: formattedMaxValidity,
              })
            : formattedMinValidity
              ? t('voucher.basics.validityMinHint', { min: formattedMinValidity })
              : formattedMaxValidity
                ? t('voucher.basics.validityMaxHint', { max: formattedMaxValidity })
                : null;

    const validityErrorMessage = !validityCheck.valid
        ? validityValue < 1 || !Number.isInteger(validityValue)
            ? t('voucher.basics.validityPositiveError')
            : validityCheck.reason === 'too_short' && formattedMinValidity
              ? t('voucher.basics.validityTooShortError', { min: formattedMinValidity })
              : validityCheck.reason === 'too_long' && formattedMaxValidity
                ? t('voucher.basics.validityTooLongError', { max: formattedMaxValidity })
                : t('error.voucher.validityTooLong')
        : null;

    const validitySection = (
        <Disclosure
            ref={validityRef}
            open={isValidityOpen}
            onOpenChange={setIsValidityOpen}
            indicatorDot={hasValidityError}
            title={
                <span className="text-xs font-bold text-theme-secondary">
                    {t('voucher.basics.validityDuration')}
                </span>
            }
            subtitle={validityValue > 0 ? `${validityValue} ${validityUnitLabel}` : '—'}
            icon={<Clock size={14} className="text-theme-primary" />}
            toggleTestId="voucher-validity-toggle"
            contentTestId="voucher-validity-content"
            className={`border rounded-2xl overflow-hidden bg-white/50 transition-all ${
                hasValidityError
                    ? 'border-rose-500 ring-2 ring-rose-500/20'
                    : 'border-theme-subtle'
            }`}
            buttonClassName="w-full flex items-center justify-between gap-3 p-3.5 bg-slate-50/70 hover:bg-slate-100/70 transition-colors text-left cursor-pointer"
            contentClassName="p-3.5 border-t border-theme-subtle bg-white space-y-2"
        >
            <div className="flex gap-2">
                <Input
                    type="number"
                    data-testid="voucher-validity-input"
                    min={unitInputBounds.min}
                    max={unitInputBounds.max}
                    value={validityValue === 0 ? '' : validityValue}
                    onChange={(e) => {
                        const raw = e.target.value.trim();
                        if (!raw) {
                            onValidityValueChange(0);
                            return;
                        }
                        const parsed = Number.parseInt(raw, 10);
                        onValidityValueChange(Number.isNaN(parsed) ? 0 : parsed);
                    }}
                    className={`w-1/2 font-bold text-sm ${hasValidityError ? 'border-rose-500' : ''}`}
                />
                <select
                    data-testid="voucher-validity-unit-select"
                    value={validityUnit}
                    onChange={(e) => onValidityUnitChange(e.target.value as "Y" | "M" | "D")}
                    className="w-1/2 bg-white border border-theme-subtle rounded-xl px-4 py-3 text-sm font-bold text-theme-secondary focus:ring-2 focus:ring-theme-primary/10 outline-none shadow-inner-soft appearance-none transition-all"
                >
                    <option value="Y">{validityValue === 1 ? t('voucher.basics.year', 'Jahr') : t('voucher.basics.years')}</option>
                    <option value="M">{validityValue === 1 ? t('voucher.basics.month', 'Monat') : t('voucher.basics.months')}</option>
                    <option value="D">{validityValue === 1 ? t('voucher.basics.day', 'Tag') : t('voucher.basics.days')}</option>
                </select>
            </div>
            {validityRangeHint && (
                <p
                    data-testid="voucher-validity-range-hint"
                    className="text-[11px] text-theme-light leading-snug"
                >
                    {validityRangeHint}
                </p>
            )}
            {validityErrorMessage && (
                <p
                    data-testid="voucher-validity-error"
                    role="alert"
                    className="text-[11px] font-semibold text-rose-700 leading-snug"
                >
                    {validityErrorMessage}
                </p>
            )}
        </Disclosure>
    );

    const hasLiveOnline = (lockOverview?.readyTrustedCount ?? 0) > 0;
    const hasOfflineCached = Boolean(lockOverview?.hasOfflineCachedAnchor);
    const hasConfiguredTrustedPostbox = (lockOverview?.servers ?? []).some((s) => s.trusted);
    const hasRetentionTooShortTrustedPostbox =
        !hasLiveOnline &&
        (lockOverview?.servers ?? []).some((s) => s.trusted && s.status === 'retention_too_short');
    const hasUnverifiedTrustedPostbox =
        !hasLiveOnline &&
        (lockOverview?.servers ?? []).some((s) => s.trusted && s.status === 'unverified');
    const hasNoLockTrustedPostbox =
        !hasLiveOnline &&
        (lockOverview?.servers ?? []).some((s) => s.trusted && s.status === 'no_lock');
    const readyTrustedServers: LockServerItemDto[] = (lockOverview?.servers ?? []).filter(
        isSelectableLockServer,
    );
    const hasOnlineSelectable =
        hasLiveOnline || hasOfflineCached || readyTrustedServers.length > 0;
    const activeTargetPub =
        selectedLockPub?.trim() ||
        lockOverview?.expectedLockPub?.trim() ||
        readyTrustedServers[0]?.lockPub?.trim() ||
        null;
    const effectiveSelectedServer: LockServerItemDto | null =
        !allowOfflineOnly && activeTargetPub
            ? (readyTrustedServers.find(
                  (s) => s.lockPub.toLowerCase() === activeTargetPub.toLowerCase()
              ) ?? null)
            : null;
    const isSelectedCachedOffline = effectiveSelectedServer?.status === 'cached_offline';
    const requiresCosignatures =
        minGuarantors > 0 || Object.values(requiredSignatures).some((count) => count > 0);
    const onlyOwnServersSelectedForCosigned =
        requiresCosignatures &&
        !allowOfflineOnly &&
        effectiveSelectedServer !== null &&
        effectiveSelectedServer.source === 'own';
    const selectedHost = effectiveSelectedServer
        ? extractServerHost(effectiveSelectedServer.writeUrl)
        : null;

    const anchorSelectorSection = (
        hasOnlineSelectable ? (
            <div className="space-y-2 p-4 rounded-3xl border border-theme-subtle bg-white/70">
                <div
                    data-testid="voucher-auto-lock-notice"
                    className={`rounded-xl p-2.5 border flex items-center justify-between gap-2 text-[11px] font-medium ${
                        allowOfflineOnly || isSelectedCachedOffline || !hasLiveOnline
                            ? 'text-amber-900 bg-amber-50 border-amber-200'
                            : 'text-emerald-900 bg-emerald-50 border-emerald-200'
                    }`}
                >
                    <div className="flex items-center gap-2 min-w-0">
                        {allowOfflineOnly || isSelectedCachedOffline || !hasLiveOnline ? (
                            <WifiOff size={14} className="shrink-0 text-amber-600" />
                        ) : (
                            <ShieldCheck size={14} className="shrink-0 text-emerald-600" />
                        )}
                        <span className="truncate font-semibold">
                            {allowOfflineOnly
                                ? t(
                                      'voucher.basics.l2SelectedOfflineOnly',
                                      'Online protection: None (offline-only)'
                                  )
                                : selectedHost
                                  ? isSelectedCachedOffline
                                      ? t('voucher.basics.l2SelectedSingleLineCached', {
                                            service: selectedHost,
                                            defaultValue:
                                                'Online protection: {{service}} (saved offline)',
                                        })
                                      : t('voucher.basics.l2SelectedSingleLine', {
                                            service: selectedHost,
                                            defaultValue: 'Online protection: {{service}}',
                                        })
                                  : hasLiveOnline
                                    ? t(
                                          'voucher.basics.l2AutoProtectedLive',
                                          'Online protection: Active automatically'
                                      )
                                    : t(
                                          'voucher.basics.l2AutoProtectedCached',
                                          'Online protection: Offline-cached protection set'
                                      )}
                        </span>
                    </div>
                    <div className="flex items-center gap-1.5 shrink-0">
                        {(readyTrustedServers.length > 0 || onAllowOfflineOnlyChange) && (
                            <button
                                type="button"
                                data-testid="voucher-lock-server-picker-toggle"
                                disabled={isLoading}
                                onClick={() => setIsLockPickerOpen((v) => !v)}
                                className="px-2 py-1 rounded-lg bg-white/80 hover:bg-white border border-current/20 text-[10px] font-bold cursor-pointer transition-colors"
                            >
                                {isLockPickerOpen
                                    ? t('common.done', 'Done')
                                    : t('common.change', 'Change')}
                            </button>
                        )}
                        <HelpIcon topic="l2Protection" size={14} />
                    </div>
                </div>
                {allowOfflineOnly ? (
                    <p
                        data-testid="voucher-l2-manual-offline-hint"
                        className="text-[11px] text-amber-900 leading-snug px-1 font-medium"
                    >
                        {t('voucher.basics.l2ManualOfflineHint')}
                    </p>
                ) : isSelectedCachedOffline || !hasLiveOnline ? (
                    <p
                        data-testid="voucher-l2-cached-offline-hint"
                        className="text-[11px] text-amber-900 leading-snug px-1 font-medium"
                    >
                        {t('voucher.basics.l2CachedOfflineHint')}
                    </p>
                ) : (
                    <p
                        data-testid="voucher-l2-simple-hint"
                        className="text-[11px] text-theme-secondary leading-snug px-1"
                    >
                        {t(
                            'voucher.basics.l2SimpleExplanation',
                            'Helps prevent accidental double spending. The service cannot see balances or names, cannot freeze accounts, and vouchers remain usable offline even if a free service is unavailable or shuts down.'
                        )}
                    </p>
                )}
                {allowOfflineOnly && requiresCosignatures && (
                    <p
                        data-testid="voucher-l2-offline-cosigner-hint"
                        className="text-[11px] text-amber-900 leading-snug px-1 font-medium"
                    >
                        {t('voucher.basics.l2OfflineCosignerHint')}
                    </p>
                )}
                {!allowOfflineOnly && Boolean(effectiveSelectedServer?.isStarterSync) && (
                    <p
                        data-testid="voucher-l2-starter-sync-notice"
                        className="text-[11px] text-theme-secondary leading-snug px-1"
                    >
                        {t(
                            'voucher.basics.l2StarterSyncNotice',
                            'Starter service note: For long-term vouchers, switching later to a permanent club or personal service is recommended. If the starter service closes, your voucher remains usable offline.'
                        )}
                    </p>
                )}
                {onlyOwnServersSelectedForCosigned && (
                    <p
                        data-testid="cosigner-own-server-only-warning"
                        className="text-[11px] text-amber-950 bg-amber-50 border border-amber-300 rounded-xl p-2.5 flex items-start gap-2 font-medium"
                    >
                        <AlertTriangle size={14} className="shrink-0 mt-0.5 text-amber-600" />
                        <span>
                            {t(
                                'voucher.basics.cosignerOwnServerOnlyWarning',
                                'You selected your own private protection service. For guaranteed vouchers, a neutral regional or club service is recommended so guarantors can trust it independently.'
                            )}
                        </span>
                    </p>
                )}
                {isLockPickerOpen && (readyTrustedServers.length > 0 || onAllowOfflineOnlyChange) && (
                    <div
                        data-testid="voucher-lock-server-picker-content"
                        className="p-2.5 border border-theme-subtle/80 rounded-2xl bg-white space-y-2"
                    >
                        <p className="text-[10px] text-theme-secondary leading-snug">
                            {t(
                                'voucher.basics.l2SelectServersHint',
                                'Choose a single fixed protection service for this voucher (preferably a neutral regional or club service) or issue it offline-only.'
                            )}
                        </p>
                        <div className="max-h-40 overflow-y-auto space-y-1 pr-1">
                            {readyTrustedServers.map((server) => {
                                const isChecked =
                                    !allowOfflineOnly &&
                                    effectiveSelectedServer?.lockPub.toLowerCase() ===
                                        server.lockPub.toLowerCase();
                                return (
                                    <label
                                        key={server.lockPub}
                                        className={`flex items-center justify-between gap-2 rounded-lg px-2 py-1.5 text-[11px] border bg-slate-50/60 ${
                                            isLoading
                                                ? 'opacity-60 cursor-not-allowed'
                                                : 'cursor-pointer hover:bg-white'
                                        } border-theme-subtle/70`}
                                    >
                                        <span className="flex items-center gap-2 min-w-0">
                                            <input
                                                type="radio"
                                                name="voucher-lock-server-choice"
                                                data-testid={`lock-server-option-${server.lockPub}`}
                                                checked={isChecked}
                                                disabled={isLoading}
                                                onChange={() => {
                                                    onAllowOfflineOnlyChange?.(false);
                                                    onSelectedLockPubChange?.(server.lockPub);
                                                }}
                                                className="border-theme-subtle text-theme-primary focus:ring-theme-primary"
                                            />
                                            <span className="font-semibold text-theme-primary truncate">
                                                {extractServerHost(server.writeUrl)}
                                            </span>
                                            {server.status === 'cached_offline' && (
                                                <span className="shrink-0 text-[9px] font-bold px-1.5 py-0.5 rounded bg-amber-100 text-amber-800">
                                                    {t('voucher.basics.l2SourceOfflineBadge', 'Offline')}
                                                </span>
                                            )}
                                        </span>
                                        <span className="shrink-0 text-[10px] font-bold px-1.5 py-0.5 rounded bg-slate-200/70 text-slate-700">
                                            {server.source === 'own'
                                                ? t('voucher.basics.l2SourceOwn', 'Own')
                                                : server.source === 'circle'
                                                  ? t('voucher.basics.l2SourceCircle', 'Circle')
                                                  : t('voucher.basics.l2SourcePublic', 'Trusted')}
                                        </span>
                                    </label>
                                );
                            })}
                            {onAllowOfflineOnlyChange && (
                                <label
                                    className={`flex items-center justify-between gap-2 rounded-lg px-2 py-1.5 text-[11px] border bg-slate-50/60 ${
                                        isLoading
                                            ? 'opacity-60 cursor-not-allowed'
                                            : 'cursor-pointer hover:bg-white'
                                    } border-theme-subtle/70`}
                                >
                                    <span className="flex items-center gap-2 min-w-0">
                                        <input
                                            type="radio"
                                            name="voucher-lock-server-choice"
                                            data-testid="lock-server-option-offline-only"
                                            checked={allowOfflineOnly}
                                            disabled={isLoading}
                                            onChange={() => {
                                                onAllowOfflineOnlyChange(true);
                                                onSelectedLockPubChange?.(null);
                                            }}
                                            className="border-theme-subtle text-theme-primary focus:ring-theme-primary"
                                        />
                                        <span className="font-semibold text-theme-secondary truncate">
                                            {t(
                                                'voucher.basics.l2OptionOfflineOnly',
                                                'Without online protection (offline-only)'
                                            )}
                                        </span>
                                    </span>
                                </label>
                            )}
                        </div>
                        {(selectedLockPub || allowOfflineOnly) && onSelectedLockPubChange && (
                            <button
                                type="button"
                                data-testid="voucher-lock-servers-reset"
                                disabled={isLoading}
                                onClick={() => {
                                    onAllowOfflineOnlyChange?.(false);
                                    onSelectedLockPubChange(null);
                                }}
                                className="text-[10px] font-bold text-theme-primary hover:underline cursor-pointer"
                            >
                                {t('voucher.basics.l2ResetSelection', 'Use automatic recommendation')}
                            </button>
                        )}
                    </div>
                )}
            </div>
        ) : (
            <div className="space-y-2 p-4 rounded-3xl border border-theme-subtle bg-white/70">
                <div className="flex items-center justify-between gap-2">
                    <span className="text-[10px] font-black text-theme-light uppercase tracking-widest">
                        {t('voucher.basics.l2AnchorLabel', 'Protection')}
                    </span>
                    <HelpIcon topic="l2Protection" size={14} />
                </div>
                {isLoadingLockOverview && lockOverview === null ? (
                    <div
                        data-testid="voucher-lock-overview-loading"
                        className="rounded-xl p-2.5 border border-theme-subtle/70 bg-slate-50/70 text-[11px] font-medium text-theme-secondary flex items-center gap-2"
                    >
                        <Clock size={14} className="animate-spin text-theme-light shrink-0" />
                        <span>{t('voucher.basics.l2CheckingProtection')}</span>
                    </div>
                ) : (
                    <div
                        data-testid="voucher-offline-only-notice"
                        className={`text-[11px] rounded-xl p-3 space-y-2.5 border transition-all ${
                            errors.offlineOnlyConfirm
                                ? 'text-rose-900 bg-rose-50 border-rose-500 ring-2 ring-rose-500/20'
                                : 'text-amber-900 bg-amber-50 border-amber-200'
                        }`}
                    >
                        <div className="flex items-start gap-2">
                            <WifiOff
                                size={15}
                                className={`shrink-0 mt-0.5 ${
                                    errors.offlineOnlyConfirm ? 'text-rose-600' : 'text-amber-600'
                                }`}
                            />
                            <div className="space-y-1 min-w-0">
                                <p className="font-bold leading-snug">
                                    {hasRetentionTooShortTrustedPostbox
                                        ? t('voucher.basics.l2AnchorRetentionTooShortTitle')
                                        : hasUnverifiedTrustedPostbox
                                            ? t('voucher.basics.l2AnchorUnverifiedTitle')
                                            : hasNoLockTrustedPostbox
                                                ? t('voucher.basics.l2AnchorNoLockTitle')
                                                : hasConfiguredTrustedPostbox
                                                    ? t('voucher.basics.l2AnchorUnreachableTitle')
                                                    : t('voucher.basics.l2AnchorOfflineOnlyTitle')}
                                </p>
                                <Advanced
                                    fallback={
                                        <p className="font-medium leading-relaxed">
                                            {hasRetentionTooShortTrustedPostbox
                                                ? t('voucher.basics.l2AnchorRetentionTooShortSimple')
                                                : hasUnverifiedTrustedPostbox
                                                    ? t('voucher.basics.l2AnchorUnverifiedSimple')
                                                    : hasNoLockTrustedPostbox
                                                        ? t('voucher.basics.l2AnchorNoLockSimple')
                                                        : hasConfiguredTrustedPostbox
                                                            ? t('voucher.basics.l2AnchorUnreachableSimple')
                                                            : t('voucher.basics.l2AnchorOfflineOnlySimple')}
                                        </p>
                                    }
                                >
                                    <p className="font-medium leading-relaxed">
                                        {hasRetentionTooShortTrustedPostbox
                                            ? t('voucher.basics.l2AnchorRetentionTooShortSimple')
                                            : hasUnverifiedTrustedPostbox
                                                ? t('voucher.basics.l2AnchorUnverifiedSimple')
                                                : hasNoLockTrustedPostbox
                                                    ? t('voucher.basics.l2AnchorNoLockSimple')
                                                    : hasConfiguredTrustedPostbox
                                                        ? t('voucher.basics.l2AnchorUnreachableSimple')
                                                        : t('voucher.basics.l2AnchorOfflineOnlyWarning')}
                                    </p>
                                </Advanced>
                                {requiresCosignatures && (
                                    <p
                                        data-testid="voucher-l2-offline-cosigner-hint"
                                        className="font-semibold leading-snug pt-0.5"
                                    >
                                        {t('voucher.basics.l2OfflineCosignerHint')}
                                    </p>
                                )}
                                {(onSetupPostbox || (hasConfiguredTrustedPostbox && !hasOnlineSelectable && onRecheckLockServers)) && (
                                    <div className="pt-1 flex flex-wrap items-center gap-2">
                                        {hasConfiguredTrustedPostbox && !hasOnlineSelectable && onRecheckLockServers && (
                                            <button
                                                type="button"
                                                data-testid="voucher-recheck-postbox-btn"
                                                disabled={isLoading || isRecheckingLockServers}
                                                onClick={onRecheckLockServers}
                                                className="px-2.5 py-1 rounded-lg bg-white hover:bg-amber-100/60 border border-amber-300 text-[11px] font-bold text-amber-950 transition-colors cursor-pointer disabled:opacity-50"
                                            >
                                                {t('settings.syncProbeNow', 'Jetzt prüfen')}
                                            </button>
                                        )}
                                        {onSetupPostbox && (
                                            <button
                                                type="button"
                                                data-testid="voucher-setup-postbox-btn"
                                                disabled={isLoading}
                                                onClick={onSetupPostbox}
                                                className="px-2.5 py-1 rounded-lg bg-white hover:bg-amber-100/60 border border-amber-300 text-[11px] font-bold text-amber-950 transition-colors cursor-pointer disabled:opacity-50"
                                            >
                                                {hasConfiguredTrustedPostbox
                                                    ? t('voucher.basics.checkPostboxBtn')
                                                    : t('voucher.basics.setupPostboxBtn')}
                                            </button>
                                        )}
                                    </div>
                                )}
                            </div>
                        </div>
                        {onAllowOfflineOnlyChange && (
                            <label className="flex items-start gap-2 pt-2 border-t border-amber-200/70 cursor-pointer select-none">
                                <input
                                    ref={offlineOnlyConfirmRef}
                                    type="checkbox"
                                    data-testid="voucher-confirm-offline-only"
                                    checked={allowOfflineOnly}
                                    disabled={isLoading}
                                    onChange={(e) => onAllowOfflineOnlyChange(e.target.checked)}
                                    className="mt-0.5 rounded border-amber-400 text-theme-primary focus:ring-theme-primary"
                                />
                                <Advanced
                                    fallback={
                                        <span className="font-semibold leading-snug">
                                            {t('voucher.basics.l2ConfirmOfflineOnlySimple')}
                                        </span>
                                    }
                                >
                                    <span className="font-semibold leading-snug">
                                        {t('voucher.basics.l2ConfirmOfflineOnly')}
                                    </span>
                                </Advanced>
                            </label>
                        )}
                    </div>
                )}
            </div>
        )
    );

    return (
        <Card header={
            <div className="flex items-center gap-2">
                <Coins size={18} className="text-theme-primary" />
                <span className="font-black text-xs uppercase tracking-widest text-theme-primary">{t('voucher.detailsHeader')}</span>
            </div>
        }>
            <div className="grid grid-cols-1 lg:grid-cols-3 gap-8">
                <div className="lg:col-span-2 space-y-6">
                    <div className="space-y-3">
                        <div className="space-y-2">
                            <div className="flex items-center justify-between gap-2">
                                <label htmlFor="voucher-type" className="text-[10px] font-black text-theme-light uppercase tracking-widest">{t('voucher.create.voucherType')}</label>
                                {onManageStandards && (
                                    <Advanced>
                                        <button
                                            type="button"
                                            onClick={onManageStandards}
                                            data-testid="manage-standards-button"
                                            className="text-[11px] font-bold text-theme-primary hover:underline cursor-pointer"
                                        >
                                            {t('voucher.basics.manageStandards', 'Standards verwalten')}
                                        </button>
                                    </Advanced>
                                )}
                            </div>
                            <div className="relative">
                                <select 
                                    id="voucher-type"
                                    ref={standardRef}
                                    value={selectedStandardId} 
                                    onChange={(e) => onStandardChange(e.target.value)} 
                                    disabled={isLoading || standards.length === 0} 
                                    className={`w-full bg-white border rounded-2xl px-4 pr-10 py-3.5 text-sm font-bold text-theme-secondary focus:ring-2 focus:ring-theme-primary/10 outline-none shadow-inner-soft appearance-none transition-all ${errors.standard ? 'border-rose-500' : 'border-theme-subtle'}`}
                                >
                                    <option value="">{t('voucher.basics.selectType')}</option>
                                    {(() => {
                                        const isTestStd = (s: VoucherStandardInfo) => parseStandardInfo(s).testOnly;
                                        const realStds = standards.filter(s => !isTestStd(s));
                                        const testStds = standards.filter(s => isTestStd(s));
                                        if (realStds.length > 0 && testStds.length > 0) {
                                            return (
                                                <>
                                                    <optgroup label={t('voucher.filter.modeReal', 'Echt')}>
                                                        {realStds.map(s => (
                                                            <option key={s.id} value={s.id}>{s.displayName}</option>
                                                        ))}
                                                    </optgroup>
                                                    <optgroup label={t('voucher.filter.modeTest', 'Test')}>
                                                        {testStds.map(s => (
                                                            <option key={s.id} value={s.id}>{`${s.displayName} (${t('voucher.filter.modeTest', 'Test')})`}</option>
                                                        ))}
                                                    </optgroup>
                                                </>
                                            );
                                        }
                                        return standards.map(s => (
                                            <option key={s.id} value={s.id}>
                                                {isTestStd(s) ? `${s.displayName} (${t('voucher.filter.modeTest', 'Test')})` : s.displayName}
                                            </option>
                                        ));
                                    })()}
                                </select>
                                <ChevronDown size={16} className="pointer-events-none absolute right-3.5 top-1/2 -translate-y-1/2 text-theme-light" />
                            </div>
                            {shortSummary && (
                                <p
                                    className="text-xs text-theme-secondary leading-relaxed px-1"
                                    data-testid="standard-short-description"
                                >
                                    {shortSummary}
                                </p>
                            )}
                        </div>

                        {maxGuarantors > 0 && allowedSignatureRoles.length > 0 && (() => {
                            const isFixedSingleRole =
                                minGuarantors === maxGuarantors && allowedSignatureRoles.length === 1;
                            const isSingleRole = allowedSignatureRoles.length === 1;
                            const totalSelected = allowedSignatureRoles.reduce((acc, role) => {
                                const fallback = isSingleRole ? minGuarantors : 0;
                                return acc + (requiredSignatures[role] ?? fallback);
                            }, 0);
                            if (isFixedSingleRole) {
                                return (
                                    <div
                                        data-testid="required-signatures-readonly"
                                        className="p-3.5 bg-amber-500/[0.08] border border-amber-500/20 rounded-2xl flex items-start gap-3 text-amber-900 animate-in fade-in duration-300"
                                    >
                                        <FileSignature size={18} className="text-amber-600 shrink-0 mt-0.5" />
                                        <div className="flex-1 text-xs leading-relaxed">
                                            <p className="font-bold text-amber-950">
                                                {t('voucher.basics.guarantorRequiredTitle')}
                                            </p>
                                            <p className="text-amber-800/90 text-[11px] mt-0.5">
                                                {hasGenderMale && hasGenderFemale && minGuarantors === 2
                                                    ? t('voucher.basics.guarantorRequirementMinuto')
                                                    : t('voucher.basics.guarantorRequirementGeneric', { count: minGuarantors })}
                                            </p>
                                            <p
                                                data-testid="create-request-after-creation-hint"
                                                className="text-amber-900 font-semibold text-[11px] mt-1.5"
                                            >
                                                {t('voucher.basics.requestAfterCreationHint')}
                                            </p>
                                        </div>
                                    </div>
                                );
                            }

                            const stepperContent = (
                                <div className="space-y-3">
                                    <p className="text-amber-800/90 text-[11px] leading-relaxed">
                                        {t('voucher.basics.requiredSignaturesRangeHint', {
                                            min: minGuarantors,
                                            max: maxGuarantors,
                                            defaultValue:
                                                'Standard allows {{min}}–{{max}} additional signatures. The voucher becomes active only once these requirements are met.',
                                        })}
                                    </p>
                                    {totalSelected > 0 && (
                                        <p
                                            data-testid="create-request-after-creation-hint"
                                            className="text-amber-900 font-semibold text-[11px] leading-relaxed"
                                        >
                                            {t('voucher.basics.requestAfterCreationHint')}
                                        </p>
                                    )}
                                    <div className="space-y-2">
                                        {allowedSignatureRoles.map((role) => {
                                            const roleMin = isSingleRole ? minGuarantors : 0;
                                            const currentVal = requiredSignatures[role] ?? roleMin;
                                            const otherSum = totalSelected - currentVal;
                                            const roleMax = Math.max(roleMin, maxGuarantors - otherSum);
                                            const updateCount = (next: number) => {
                                                const clamped = Math.max(roleMin, Math.min(roleMax, next));
                                                onRequiredSignaturesChange?.({
                                                    ...requiredSignatures,
                                                    [role]: clamped,
                                                });
                                            };
                                            return (
                                                <div
                                                    key={role}
                                                    className="flex items-center justify-between gap-3 bg-white/80 border border-amber-200/70 rounded-xl px-3 py-2"
                                                >
                                                    <span className="text-xs font-bold text-amber-950">
                                                        {translateSignatureRole(role, t)}
                                                    </span>
                                                    <div className="flex items-center gap-2">
                                                        <button
                                                            type="button"
                                                            data-testid={`required-sig-dec-${role}`}
                                                            disabled={isLoading || currentVal <= roleMin}
                                                            onClick={() => updateCount(currentVal - 1)}
                                                            className="w-7 h-7 rounded-lg border border-amber-300 bg-white text-amber-900 font-bold text-sm disabled:opacity-40 cursor-pointer"
                                                        >
                                                            -
                                                        </button>
                                                        <span
                                                            data-testid={`required-sig-count-${role}`}
                                                            className="w-8 text-center text-sm font-black text-amber-950"
                                                        >
                                                            {currentVal}
                                                        </span>
                                                        <button
                                                            type="button"
                                                            data-testid={`required-sig-inc-${role}`}
                                                            disabled={isLoading || currentVal >= roleMax}
                                                            onClick={() => updateCount(currentVal + 1)}
                                                            className="w-7 h-7 rounded-lg border border-amber-300 bg-white text-amber-900 font-bold text-sm disabled:opacity-40 cursor-pointer"
                                                        >
                                                            +
                                                        </button>
                                                    </div>
                                                </div>
                                            );
                                        })}
                                    </div>
                                    {errors.requiredSignatures && (
                                        <p className="text-[11px] font-bold text-rose-600">
                                            {t('voucher.basics.requiredSignaturesOverflowError', {
                                                max: maxGuarantors,
                                                defaultValue: 'Total required signatures cannot exceed {{max}}.',
                                            })}
                                        </p>
                                    )}
                                </div>
                            );

                            const cardNode = (
                                <div
                                    data-testid="required-signatures-card"
                                    className="p-3.5 bg-amber-500/[0.08] border border-amber-500/20 rounded-2xl flex items-start gap-3 text-amber-900 animate-in fade-in duration-300"
                                >
                                    <FileSignature size={18} className="text-amber-600 shrink-0 mt-0.5" />
                                    <div className="flex-1 text-xs leading-relaxed space-y-2">
                                        <p className="font-bold text-amber-950">
                                            {minGuarantors > 0
                                                ? t('voucher.basics.guarantorRequiredTitle')
                                                : t('voucher.basics.optionalSignaturesTitle', 'Require additional signatures')}
                                        </p>
                                        {stepperContent}
                                    </div>
                                </div>
                            );
                            return cardNode;
                        })()}
                    </div>

                    <div className="space-y-4">
                        <div className="space-y-2">
                            <label htmlFor="voucher-amount" className="text-[10px] font-black text-theme-light uppercase tracking-widest">{t('voucher.basics.amountLabel')}</label>
                            <Input 
                                id="voucher-amount"
                                ref={amountRef}
                                type="number"
                                min="0"
                                step="any"
                                value={amount} 
                                onChange={(e) => onAmountChange(e.target.value.replace(',', '.'))} 
                                placeholder="0.00"
                                className={`font-bold text-sm ${errors.amount ? 'border-rose-500' : ''}`}
                            />
                        </div>
                        {errors.validity || hasRevealedValidity ? (
                            validitySection
                        ) : (
                            <Advanced>{validitySection}</Advanced>
                        )}
                    </div>
                </div>
                
                <div className="flex flex-col justify-center space-y-3">
                    <div className="flex items-center gap-1.5 pl-1">
                        <span className="text-[10px] font-black text-theme-light uppercase tracking-widest">{t('voucher.basics.modeHeader')}</span>
                        <HelpIcon topic="voucherMode" size={13} />
                    </div>
                    
                    <div className="bg-theme-secondary/[0.04] border border-theme-subtle/50 p-1.5 rounded-[24px] flex gap-1 shadow-inner-soft">
                        <button
                            type="button"
                            disabled={isLoading}
                            onClick={() => onNonRedeemableChange(true)}
                            data-testid="voucher-mode-test"
                            className={`flex-1 flex items-center justify-center gap-2 py-3 px-4 rounded-[18px] text-xs font-black tracking-wider uppercase transition-all duration-300 tap-bounce cursor-pointer ${
                                nonRedeemable
                                    ? 'bg-white text-emerald-600 shadow-premium border border-emerald-100/50 scale-[1.02]'
                                    : 'text-theme-light hover:text-theme-secondary hover:bg-white/40'
                            }`}
                        >
                            <FlaskConical size={14} />
                            <span>{t('voucher.mode.test')}</span>
                        </button>
                        
                        <button
                            type="button"
                            disabled={isLoading || isTestOnlyLocked}
                            onClick={() => onNonRedeemableChange(false)}
                            data-testid="voucher-mode-real"
                            className={`flex-1 flex items-center justify-center gap-2 py-3 px-4 rounded-[18px] text-xs font-black tracking-wider uppercase transition-all duration-300 ${
                                isTestOnlyLocked
                                    ? 'opacity-40 cursor-not-allowed text-theme-light'
                                    : 'tap-bounce cursor-pointer ' +
                                      (!nonRedeemable
                                          ? 'bg-white text-rose-600 shadow-premium border border-rose-100/50 scale-[1.02]'
                                          : 'text-theme-light hover:text-theme-secondary hover:bg-white/40')
                            }`}
                        >
                            <AlertCircle size={14} />
                            <span>{t('voucher.mode.real')}</span>
                        </button>
                    </div>

                    <div className={`p-4 rounded-3xl border text-xs font-medium leading-relaxed transition-all duration-300 shadow-sm ${
                        nonRedeemable 
                            ? 'bg-emerald-500/[0.03] border-emerald-500/20 text-emerald-800' 
                            : 'bg-rose-500/[0.03] border-rose-500/20 text-rose-800'
                    }`}>
                        {nonRedeemable ? (
                            <div
                                className="space-y-1 animate-in fade-in duration-350"
                                data-testid={isTestOnlyLocked ? 'voucher-test-only-lock-hint' : undefined}
                            >
                                <p className="font-bold flex items-center gap-1.5 text-emerald-900">
                                    <FlaskConical size={12} className="text-emerald-600" /> {t('voucher.mode.testTitle')}
                                </p>
                                <p className="text-emerald-700/80 leading-normal text-[11px]">
                                    {isTestOnlyLocked
                                        ? t('voucher.mode.testOnlyStandardLocked')
                                        : t('voucher.mode.testDescription')}
                                </p>
                            </div>
                        ) : (
                            <div className="space-y-1 animate-in fade-in duration-350">
                                <p className="font-bold flex items-center gap-1.5 text-rose-900">
                                    <AlertCircle size={12} className="text-rose-600" /> {t('voucher.mode.realTitle')}
                                </p>
                                <p className="text-rose-700/80 leading-normal text-[11px]">
                                    {t('voucher.mode.realDescription')}
                                </p>
                            </div>
                        )}
                    </div>

                    {anchorSelectorSection}
                </div>
            </div>
        </Card>
    );
}
