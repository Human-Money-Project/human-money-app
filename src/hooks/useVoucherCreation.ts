// src/hooks/useVoucherCreation.ts
import { useState, useEffect, useCallback, useRef } from "react";
import { standardsService } from "../services/standardsService";
import { profileService } from "../services/profileService";
import { marketService } from "../services/marketService";
import { settingsService } from "../services/settingsService";
import { logger } from "../utils/log";
import { stringifyError } from "../utils/errorHelper";
import { 
    VoucherStandardInfo, 
    VoucherStandardDefinition, 
    CreatorData, 
    CollateralData, 
    NewVoucherData,
    LockProtectionOverviewDto,
} from "../types";
import { normalizeGeoList } from "../utils/geoUtils";
import {
    buildCleanAddress,
    clearOptionalCreatorFields,
    createEmptyIdentity,
    fillAllFromProfile,
    prefillCreatorFromProfile,
} from "../utils/profileDisclosure";
import { APP_EVENTS, useAppEvent } from "../utils/appEvents";
import { parseStandardInfo } from "./useParsedStandards";
import { SYNC_STATUS_UPDATED_EVENT } from "../utils/syncEvents";
import { isSelectableLockServer } from "../utils/voucherProtection";
import { resolveStandardLocale } from "../utils/standardI18n";
import {
    getValidityDurationBounds,
    resolveDefaultValidityForStandard,
    validateValidityDuration,
} from "../utils/validityDuration";

/**
 * Checks whether a parsed standard enforces non-redeemable test vouchers only.
 */
export function isTestOnlyStandard(
    parsedStandard?: VoucherStandardDefinition | null
): boolean {
    if (!parsedStandard) return false;
    if (parsedStandard.immutable?.features?.testOnly) return true;
    const rawName = parsedStandard.immutable?.identity?.name ?? "";
    return rawName.trimStart().toUpperCase().startsWith("TEST");
}

/**
 * Checks whether a voucher standard's immutable custom CEL rules require the creator's own gender.
 * Guarantor-only rules (`s.role != 'creator'`) are handled at countersignature time and return false.
 */
export function standardRequiresCreatorGender(
    parsedStandard?: VoucherStandardDefinition | null
): boolean {
    const customRules = parsedStandard?.immutable?.customRules;
    if (!customRules) return false;
    return Object.values(customRules).some((rule) => {
        const expr = rule.expression;
        if (!expr || !expr.includes("gender")) return false;
        if (expr.includes("creator.gender")) return true;
        return !/role\s*!=\s*['"]creator['"]/.test(expr);
    });
}

/**
 * Formats a concise localized one-sentence summary for a selected voucher standard.
 */
export function getStandardShortSummary(
    parsedStandard: VoucherStandardDefinition | null | undefined,
    language: string,
    amount: string,
    fallback: (name: string, unit: string) => string
): string | null {
    if (!parsedStandard) return null;
    const rawTemplate = resolveStandardLocale(parsedStandard, language)?.description;
    if (rawTemplate && rawTemplate.trim().length > 0) {
        return rawTemplate
            .replace(/\{\{amount\}\}/g, amount.trim() || "1")
            .replace(/\b1 Minuten\b/g, "1 Minute");
    }
    return fallback(
        parsedStandard.immutable.identity.name,
        parsedStandard.immutable.blueprint.unit
    );
}

export function useVoucherCreation() {
    const [standards, setStandards] = useState<VoucherStandardInfo[]>([]);
    const [selectedStandardId, setSelectedStandardId] = useState<string>("");
    const [parsedStandard, setParsedStandard] = useState<VoucherStandardDefinition | null>(null);
    const [amount, setAmount] = useState("");
    const [validityValue, setValidityValue] = useState<number>(3);
    const [validityUnit, setValidityUnit] = useState<"Y" | "M" | "D">("Y");
    const [nonRedeemable, setNonRedeemable] = useState(true);
    const [allowOfflineOnly, setAllowOfflineOnly] = useState(false);
    const [requiredSignatures, setRequiredSignatures] = useState<Record<string, number>>({});
    const [selectedLockPub, setSelectedLockPub] = useState<string | null>(null);

    const [identity, setIdentity] = useState<CreatorData>(() => createEmptyIdentity());

    const [collateral, setCollateral] = useState<CollateralData>({
        amount: "",
        unit: "",
        abbreviation: "",
    });

    const [isLoading, setIsLoading] = useState(true);
    const [isParsingStandard, setIsParsingStandard] = useState(false);
    const [isLoadingLockOverview, setIsLoadingLockOverview] = useState(true);
    const [isRecheckingLockServers, setIsRecheckingLockServers] = useState(false);
    const [errors, setErrors] = useState<Record<string, boolean>>({});
    const [lockOverview, setLockOverview] = useState<LockProtectionOverviewDto | null>(null);
    const isMountedRef = useRef(true);
    const standardParseSeqRef = useRef(0);
    const overviewSeqRef = useRef(0);
    const hasAutoSelectedStandardRef = useRef(false);
    const hasTriggeredAutoRefreshRef = useRef(false);
    const latestOverviewParamsRef = useRef<{ standardToml?: string | null; validityDuration?: string | null }>({});
    const validityValueRef = useRef(validityValue);
    validityValueRef.current = validityValue;
    const validityUnitRef = useRef(validityUnit);
    validityUnitRef.current = validityUnit;

    useEffect(() => {
        isMountedRef.current = true;
        return () => {
            isMountedRef.current = false;
        };
    }, []);

    const refreshLockOverview = useCallback(async (options?: {
        standardToml?: string | null;
        validityDuration?: string | null;
    }) => {
        if (typeof settingsService?.getLockProtectionOverview !== 'function') {
            if (isMountedRef.current) setIsLoadingLockOverview(false);
            return null;
        }
        const seq = ++overviewSeqRef.current;
        if (isMountedRef.current) setIsLoadingLockOverview(true);
        try {
            const res = await (options
                ? settingsService.getLockProtectionOverview(options)
                : settingsService.getLockProtectionOverview());
            if (!isMountedRef.current || seq !== overviewSeqRef.current) return null;
            if (res) {
                setLockOverview(res);
                setSelectedLockPub((prev) => {
                    const trimmed = prev?.trim();
                    if (!trimmed) return prev;
                    const stillEligible = (res.servers ?? []).some(
                        (s) =>
                            isSelectableLockServer(s) &&
                            s.lockPub?.trim().toLowerCase() === trimmed.toLowerCase(),
                    );
                    return stillEligible ? prev : null;
                });
                return res;
            }
            return null;
        } catch {
            // Keep offline-only default if unavailable
            return null;
        } finally {
            if (isMountedRef.current && seq === overviewSeqRef.current) {
                setIsLoadingLockOverview(false);
            }
        }
    }, []);

    useEffect(() => {
        if (isParsingStandard) return;
        const selectedStd = standards.find((s) => s.id === selectedStandardId);
        if (!selectedStd) {
            latestOverviewParamsRef.current = {};
            void refreshLockOverview();
            return;
        }
        const bounds = getValidityDurationBounds(parsedStandard);
        const validityDuration = validateValidityDuration(validityValue, validityUnit, bounds).valid
            ? `P${validityValue}${validityUnit}`
            : null;
        const opts = {
            standardToml: selectedStd.content,
            validityDuration,
        };
        latestOverviewParamsRef.current = opts;
        void refreshLockOverview(opts);
    }, [isParsingStandard, selectedStandardId, standards, parsedStandard, validityValue, validityUnit, refreshLockOverview]);

    useEffect(() => {
        if (typeof window === 'undefined') return;
        const handler = () => {
            const opts = latestOverviewParamsRef.current;
            void refreshLockOverview(
                opts.standardToml || opts.validityDuration ? opts : undefined,
            );
        };
        window.addEventListener(SYNC_STATUS_UPDATED_EVENT, handler);
        return () => window.removeEventListener(SYNC_STATUS_UPDATED_EVENT, handler);
    }, [refreshLockOverview]);

    useEffect(() => {
        if (
            !lockOverview ||
            hasTriggeredAutoRefreshRef.current ||
            (lockOverview.readyTrustedCount ?? 0) > 0 ||
            !(lockOverview.servers ?? []).some((s) => s.trusted && s.status !== 'ok') ||
            typeof settingsService?.refreshLockServers !== 'function'
        ) {
            return;
        }
        hasTriggeredAutoRefreshRef.current = true;
        void Promise.resolve(settingsService.refreshLockServers())
            .then(() => {
                if (!isMountedRef.current) return;
                const nextOpts = latestOverviewParamsRef.current;
                void refreshLockOverview(
                    nextOpts.standardToml || nextOpts.validityDuration ? nextOpts : undefined,
                );
            })
            .catch(() => undefined);
    }, [lockOverview, refreshLockOverview]);

    const recheckLockServers = useCallback(async () => {
        if (typeof settingsService?.refreshLockServers !== 'function') {
            return;
        }
        if (isMountedRef.current) setIsRecheckingLockServers(true);
        try {
            await Promise.resolve(settingsService.refreshLockServers()).catch(() => null);
            if (!isMountedRef.current) return;
            const nextOpts = latestOverviewParamsRef.current;
            await refreshLockOverview(
                nextOpts.standardToml || nextOpts.validityDuration ? nextOpts : undefined,
            );
        } finally {
            if (isMountedRef.current) setIsRecheckingLockServers(false);
        }
    }, [refreshLockOverview]);

    const refreshStandards = useCallback(async () => {
        try {
            const fetchedStandards = await standardsService.getStandards();
            if (!isMountedRef.current) return;
            setStandards(fetchedStandards);
        } catch (e) {
            if (!isMountedRef.current) return;
            logger.error(`Failed to fetch standards: ${stringifyError(e)}`);
        } finally {
            if (isMountedRef.current) setIsLoading(false);
        }
    }, []);

    useEffect(() => {
        void refreshStandards();
    }, [refreshStandards]);

    useAppEvent(APP_EVENTS.STANDARDS_UPDATED, () => {
        void refreshStandards();
    });

    const handleStandardChange = useCallback(async (newId: string) => {
        const seq = ++standardParseSeqRef.current;
        setSelectedStandardId(newId);
        setParsedStandard(null);
        setRequiredSignatures({});
        setErrors(prev => ({ ...prev, standard: false, validity: false, requiredSignatures: false }));

        const selectedStd = standards.find(s => s.id === newId);
        if (selectedStd) {
            setIsParsingStandard(true);
            try {
                const parsed = await standardsService.parseStandard(selectedStd.content);
                if (!isMountedRef.current || standardParseSeqRef.current !== seq) return;
                setParsedStandard(parsed);
                if (isTestOnlyStandard(parsed)) {
                    setNonRedeemable(true);
                }

                const resolved = resolveDefaultValidityForStandard(
                    parsed,
                    validityValueRef.current,
                    validityUnitRef.current,
                );
                setValidityValue(resolved.value);
                setValidityUnit(resolved.unit);
            } catch (e) {
                if (!isMountedRef.current || standardParseSeqRef.current !== seq) return;
                logger.error(`Failed to parse standard: ${stringifyError(e)}`);
                setParsedStandard(null);
            } finally {
                if (isMountedRef.current && standardParseSeqRef.current === seq) {
                    setIsParsingStandard(false);
                }
            }
        } else {
            setIsParsingStandard(false);
            setParsedStandard(null);
        }
    }, [standards]);

    useEffect(() => {
        if (!hasAutoSelectedStandardRef.current && standards.length > 0 && !selectedStandardId) {
            hasAutoSelectedStandardRef.current = true;
            const preferred =
                standards.find((s) => !parseStandardInfo(s).testOnly) ??
                standards[0];
            void handleStandardChange(preferred.id);
        }
    }, [standards, selectedStandardId, handleStandardChange]);

    const syncProfileIdentity = useCallback(async (isActive: () => boolean, mode: 'prefill' | 'full') => {
        try {
            const [profile, myMarket] = await Promise.all([
                profileService.getProfile(),
                typeof marketService?.getMyMarketProfile === 'function'
                    ? marketService.getMyMarketProfile().catch(() => null)
                    : Promise.resolve(null),
            ]);
            if (!isActive()) return;

            const next =
                mode === 'full'
                    ? fillAllFromProfile(profile, myMarket)
                    : prefillCreatorFromProfile(profile, myMarket);
            setIdentity(next);
            logger.info(`CreateVoucher: Profile data synchronized (${mode}).`);
        } catch (e) {
            if (!isActive()) return;
            logger.error(`Failed to load profile: ${stringifyError(e)}`);
        }
    }, []);

    const handleLoadProfile = useCallback(async () => {
        await syncProfileIdentity(() => isMountedRef.current, 'full');
    }, [syncProfileIdentity]);

    const handleClearOptionalFields = useCallback(() => {
        setIdentity((prev) =>
            clearOptionalCreatorFields(prev, standardRequiresCreatorGender(parsedStandard)),
        );
    }, [parsedStandard]);

    useEffect(() => {
        let active = true;
        void syncProfileIdentity(() => active, 'prefill');
        return () => { active = false; };
    }, [syncProfileIdentity]);

    useEffect(() => {
        const parsed = Number(amount.trim().replace(',', '.'));
        if (amount.trim() && Number.isFinite(parsed) && parsed > 0) {
            setErrors(prev => prev.amount ? { ...prev, amount: false } : prev);
        }
    }, [amount]);

    useEffect(() => {
        const bounds = getValidityDurationBounds(parsedStandard);
        if (validateValidityDuration(validityValue, validityUnit, bounds).valid) {
            setErrors(prev => prev.validity ? { ...prev, validity: false } : prev);
        }
    }, [parsedStandard, validityValue, validityUnit]);

    useEffect(() => {
        if (identity.firstName) {
            setErrors(prev => prev.firstName ? { ...prev, firstName: false } : prev);
        }
    }, [identity.firstName]);

    useEffect(() => {
        if (identity.lastName) {
            setErrors(prev => prev.lastName ? { ...prev, lastName: false } : prev);
        }
    }, [identity.lastName]);

    useEffect(() => {
        if (!standardRequiresCreatorGender(parsedStandard) || identity.gender === "1" || identity.gender === "2") {
            setErrors(prev => prev.gender ? { ...prev, gender: false } : prev);
        }
    }, [parsedStandard, identity.gender]);

    const forcedTestOnly = isTestOnlyStandard(parsedStandard);
    const effectiveNonRedeemable = forcedTestOnly ? true : nonRedeemable;

    useEffect(() => {
        if (forcedTestOnly && !nonRedeemable) {
            setNonRedeemable(true);
        }
    }, [forcedTestOnly, nonRedeemable]);

    const hasOnlineProtection =
        (lockOverview?.readyTrustedCount ?? 0) > 0 ||
        Boolean(lockOverview?.hasOfflineCachedAnchor) ||
        (lockOverview?.servers ?? []).some(isSelectableLockServer);
    const requiresOfflineOnlyConfirm = !hasOnlineProtection;

    useEffect(() => {
        if (!requiresOfflineOnlyConfirm) {
            setErrors(prev => prev.offlineOnlyConfirm ? { ...prev, offlineOnlyConfirm: false } : prev);
        }
    }, [requiresOfflineOnlyConfirm]);

    useEffect(() => {
        if (allowOfflineOnly) {
            setErrors(prev => prev.offlineOnlyConfirm ? { ...prev, offlineOnlyConfirm: false } : prev);
        }
    }, [allowOfflineOnly]);

    const validate = useCallback(() => {
        const newErrors: Record<string, boolean> = {};
        if (!selectedStandardId) newErrors.standard = true;
        const parsedAmount = Number(amount.trim().replace(',', '.'));
        if (!amount.trim() || !Number.isFinite(parsedAmount) || parsedAmount <= 0) {
            newErrors.amount = true;
        }
        const validityBounds = getValidityDurationBounds(parsedStandard);
        if (!validateValidityDuration(validityValue, validityUnit, validityBounds).valid) {
            newErrors.validity = true;
        }
        if (!identity.firstName) newErrors.firstName = true;
        if (!identity.lastName) newErrors.lastName = true;
        if (standardRequiresCreatorGender(parsedStandard) && identity.gender !== "1" && identity.gender !== "2") {
            newErrors.gender = true;
        }
        if (requiresOfflineOnlyConfirm && !allowOfflineOnly) {
            newErrors.offlineOnlyConfirm = true;
        }
        const sigRange = parsedStandard?.immutable?.issuance?.additionalSignaturesRange;
        const maxSigs = sigRange?.[1] ?? 0;
        const allowedRoles = parsedStandard?.immutable?.issuance?.allowedSignatureRoles ?? [];
        const sigEntries = Object.entries(requiredSignatures).filter(([, v]) => v !== undefined);
        const hasInvalidSigEntry = sigEntries.some(
            ([role, count]) =>
                !allowedRoles.includes(role) || !Number.isInteger(count) || count < 0,
        );
        const totalReqSigs = sigEntries.reduce((acc, [, count]) => acc + (count > 0 ? count : 0), 0);
        if (hasInvalidSigEntry || (totalReqSigs > 0 && totalReqSigs > maxSigs)) {
            newErrors.requiredSignatures = true;
        }

        setErrors(newErrors);
        return newErrors;
    }, [selectedStandardId, amount, validityValue, validityUnit, identity, parsedStandard, requiresOfflineOnlyConfirm, allowOfflineOnly, requiredSignatures]);

    const prepareVoucherData = useCallback((
        allowOfflineOnlyOverride?: boolean,
        options?: {
            forceReprobe?: boolean;
            explicitOfflineOnly?: boolean;
        }
    ): NewVoucherData => {
        const validityDuration = validityValue > 0 ? `P${validityValue}${validityUnit}` : null;
        const cleanAddress = buildCleanAddress(identity.address);
        const creatorGender = standardRequiresCreatorGender(parsedStandard) ? identity.gender : "0";
        const trimOrUndef = (v?: string) => {
            const t = v?.trim();
            return t ? t : undefined;
        };
        const normalizedAmount = amount.trim().replace(',', '.');
        const normalizedCollateral = collateral.amount.trim().replace(',', '.');
        const effectiveOfflineOnly = allowOfflineOnlyOverride ?? allowOfflineOnly;
        const sigRange = parsedStandard?.immutable?.issuance?.additionalSignaturesRange;
        const minSigs = sigRange?.[0] ?? 0;
        const allowedRoles = parsedStandard?.immutable?.issuance?.allowedSignatureRoles ?? [];
        const cleanedRequiredSignatures: Record<string, number> = {};
        for (const [role, count] of Object.entries(requiredSignatures)) {
            if (allowedRoles.includes(role) && Number.isInteger(count) && count > 0) {
                cleanedRequiredSignatures[role] = count;
            }
        }
        const cleanedEntries = Object.entries(cleanedRequiredSignatures);
        const shouldSendRequiredSignatures =
            cleanedEntries.length > 0 &&
            !(
                allowedRoles.length === 1 &&
                cleanedEntries.length === 1 &&
                cleanedEntries[0][1] <= minSigs
            );
        const normalizedSelectedLockPub = selectedLockPub?.trim() || null;
        const resolvedLockPub = !effectiveOfflineOnly ? normalizedSelectedLockPub : null;

        return {
            validityDuration,
            nonRedeemableTestVoucher: effectiveNonRedeemable,
            nominalValue: { amount: normalizedAmount, unit: parsedStandard?.immutable.blueprint.unit || "Units" },
            collateral: { ...collateral, amount: normalizedCollateral },
            creator: {
                firstName: identity.firstName.trim(),
                lastName: identity.lastName.trim(),
                organization: trimOrUndef(identity.organization),
                community: trimOrUndef(identity.community),
                email: trimOrUndef(identity.email),
                phone: trimOrUndef(identity.phone),
                url: trimOrUndef(identity.url),
                serviceOffer: trimOrUndef(identity.serviceOffer),
                needs: trimOrUndef(identity.needs),
                pictureUrl: trimOrUndef(identity.pictureUrl),
                geo: normalizeGeoList(identity.geo),
                gender: creatorGender,
                address: cleanAddress,
            },
            layer2Anchor: null,
            allowOfflineOnly: effectiveOfflineOnly,
            forceReprobe: Boolean(options?.forceReprobe),
            explicitOfflineOnly: Boolean(options?.explicitOfflineOnly ?? effectiveOfflineOnly),
            ...(shouldSendRequiredSignatures
                ? { requiredSignatures: cleanedRequiredSignatures }
                : {}),
            ...(resolvedLockPub ? { selectedLockPub: resolvedLockPub } : {}),
        };
    }, [identity, collateral, amount, effectiveNonRedeemable, parsedStandard, validityValue, validityUnit, allowOfflineOnly, requiredSignatures, selectedLockPub]);

    return {
        standards,
        selectedStandardId,
        parsedStandard,
        isParsingStandard,
        isTestOnlyLocked: forcedTestOnly,
        amount,
        validityValue,
        validityUnit,
        nonRedeemable: effectiveNonRedeemable,
        allowOfflineOnly,
        requiresOfflineOnlyConfirm,
        requiredSignatures,
        selectedLockPub,
        identity,
        collateral,
        isLoading,
        isLoadingLockOverview,
        isRecheckingLockServers,
        errors,
        lockOverview,
        refreshLockOverview,
        recheckLockServers,
        setAmount,
        setValidityValue,
        setValidityUnit,
        setNonRedeemable,
        setAllowOfflineOnly,
        setRequiredSignatures,
        setSelectedLockPub,
        setIdentity,
        setCollateral,
        setErrors,
        handleStandardChange,
        handleLoadProfile,
        handleClearOptionalFields,
        validate,
        prepareVoucherData,
        setIsLoading
    };
}
